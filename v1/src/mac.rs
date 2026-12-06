use crate::{
	apple::{portable, type_name},
	*,
};
use objc2::{
	rc::{autoreleasepool, Retained},
	runtime::ProtocolObject,
};
use objc2_app_kit::{NSPasteboard, NSPasteboardItem};
use objc2_foundation::{NSArray, NSData, NSString};
use std::{collections::HashMap, sync::mpsc, time::Duration};

struct PublishedUrls {
	revision: u64,
	items: HashMap<usize, Vec<u8>>,
}

// AppKit shares a mutable type cache between sessions and their monitors.
// The system may withhold file URLs (e.g. a not-yet-created path) from a
// different process. Preserve the publishing process's own representation
// for precisely the generation returned by clearContents.
static BOARD: parking_lot::Mutex<Option<PublishedUrls>> = parking_lot::Mutex::new(None);

fn access(r: &Request<'_>) -> Result<parking_lot::MutexGuard<'static, Option<PublishedUrls>>> {
	loop {
		r.check()?;
		let wait = r
			.deadline
			.saturating_duration_since(Instant::now())
			.min(Duration::from_millis(50));
		if let Some(guard) = BOARD.try_lock_for(wait) {
			r.check()?;
			return Ok(guard);
		}
	}
}

pub(super) struct Mac {
	board: Retained<NSPasteboard>,
	reader: Arc<native_reader::NativeReader>,
	interval: Duration,
	timeout: Duration,
}
impl Mac {
	pub fn open(o: &Options) -> Result<Self> {
		let _guard = access(&Request {
			deadline: Instant::now() + o.timeout,
			cancelled: &|| false,
		})?;
		Ok(Self {
			board: NSPasteboard::generalPasteboard(),
			reader: native_reader::NativeReader::shared(),
			interval: o.poll_interval,
			timeout: o.timeout,
		})
	}
}
impl Driver for Mac {
	fn revision(&self, r: &Request<'_>) -> Result<u64> {
		let mut guard = access(r)?;
		let current = self.board.changeCount() as u64;
		if guard.as_ref().is_some_and(|urls| urls.revision != current) {
			*guard = None;
		}
		Ok(current)
	}
	fn targets(&self, r: &Request<'_>) -> Result<Vec<Vec<Target>>> {
		let _guard = access(r)?;
		autoreleasepool(|_| {
			let mut groups = Vec::new();
			if let Some(items) = self.board.pasteboardItems() {
				for item in items {
					let mut targets = Vec::new();
					for (id, ty) in item.types().iter().enumerate() {
						let name = ty.to_string();
						let portable = portable(&name);
						targets.push(Target {
							id: id as u32,
							portable,
							name,
						});
					}
					groups.push(targets);
				}
			}
			Ok(groups)
		})
	}
	fn read(
		&self,
		index: usize,
		target: &Target,
		_: &Format,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		let revision = {
			let guard = access(r)?;
			let revision = self.board.changeCount() as u64;
			if target.name == "public.file-url" {
				if let Some(bytes) = guard
					.as_ref()
					.filter(|u| u.revision == revision)
					.and_then(|u| u.items.get(&index))
				{
					if bytes.len() > limit {
						return Err(too_large());
					}
					return Ok(Some(bytes.clone()));
				}
			}
			revision
		};
		loop {
			let result = self
				.reader
				.read(revision, index as u64, &target.name, limit, r);
			// Two AppKit clients may observe a publication at different times.
			// Retry only the original generation and never deliver bytes for a
			// different one. Each attempt uses the caller's original deadline.
			if !matches!(result, Err(ClipboardError::Changed(_))) || self.revision(r)? != revision {
				return result;
			}
			std::thread::sleep(Duration::from_millis(1));
		}
	}
	fn replace(&mut self, items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		autoreleasepool(|_| {
			let mut objects = Vec::with_capacity(items.len());
			let mut urls = HashMap::new();
			for values in items {
				let item = NSPasteboardItem::new();
				let mut mapped = HashMap::new();
				for p in values {
					let name = type_name(&p.format).to_owned();
					if let Some(prior) = mapped.get(&name) {
						if prior != &p.bytes {
							return Err(ClipboardError::InvalidInput(
								"conflicting pasteboard types".into(),
							));
						}
						continue;
					}
					if !item
						.setData_forType(&NSData::with_bytes(&p.bytes), &NSString::from_str(&name))
					{
						return Err(ClipboardError::InvalidData(
							"pasteboard rejected representation".into(),
						));
					}
					mapped.insert(name, p.bytes);
				}
				if let Some(bytes) = mapped.remove("public.file-url") {
					urls.insert(objects.len(), bytes);
				}
				objects.push(ProtocolObject::from_retained(item));
			}
			let objects = NSArray::from_retained_slice(&objects);
			let mut guard = access(r)?;
			*guard = None;
			let revision = self.board.clearContents() as u64;
			if !objects.is_empty() && !self.board.writeObjects(&objects) {
				return Err(ClipboardError::PartialWrite {
					committed: vec![],
					cause: Box::new(ClipboardError::Backend("writeObjects failed".into())),
				});
			}
			if !urls.is_empty() && self.board.changeCount() as u64 == revision {
				*guard = Some(PublishedUrls {
					revision,
					items: urls,
				});
			}
			Ok(())
		})
	}
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard> {
		let mut last = self.revision(&Request {
			deadline: Instant::now() + self.timeout,
			cancelled: &|| false,
		})?;
		let interval = self.interval;
		let (stop, rx) = mpsc::channel::<()>();
		std::thread::Builder::new()
			.name("clipboard-pasteboard-watch".into())
			.spawn(move || {
				while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(interval) {
					let Some(guard) = BOARD.try_lock() else {
						continue;
					};
					let next =
						autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount() as u64);
					drop(guard);
					if next != last {
						last = next;
						publisher.notify()
					}
				}
			})
			.map_err(|e| {
				ClipboardError::Unavailable(ErrorContext::native(Backend::MacOs, None, e))
			})?;
		Ok(Box::new(stop))
	}
}
