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

struct Publication {
	revision: u64,
	file_urls: HashMap<usize, Vec<u8>>,
}

// AppKit shares a mutable type cache between sessions and their monitors.
// The system may withhold file URLs (e.g. a not-yet-created path) from a
// different process. Preserve the publishing process's own representation
// for precisely the generation returned by clearContents.
static PROFILE: std::sync::LazyLock<bool> =
	std::sync::LazyLock::new(|| std::env::var_os("CLIPBOARD_RS_MAC_WRITE_PROFILE").is_some());

static BOARD: parking_lot::FairMutex<Option<Publication>> = parking_lot::FairMutex::new(None);

fn access(r: &Request<'_>) -> Result<parking_lot::FairMutexGuard<'static, Option<Publication>>> {
	native_reader::acquire(&BOARD, r)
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
		let revision = self.revision(r)?;
		loop {
			let result = {
				let guard = access(r)?;
				if self.board.changeCount() as u64 != revision {
					return Err(ClipboardError::Changed("offer was replaced".into()));
				}
				if let Some(own) = guard.as_ref().filter(|p| p.revision == revision) {
					if let Some(bytes) = own
						.file_urls
						.get(&index)
						.filter(|_| target.name == "public.file-url")
					{
						if bytes.len() > limit {
							return Err(too_large());
						}
						return Ok(Some(bytes.clone()));
					}
					// Keep the helper from observing clearContents between two local
					// eager publications. It runs outside the host even for local text.
				} else {
					// Foreign renderers may stall. Keep the host free to replace their data.
					drop(guard);
				}
				let started = Instant::now();
				let value = self
					.reader
					.read(revision, index as u64, &target.name, limit, r);
				if *PROFILE && started.elapsed() > Duration::from_millis(2) {
					eprintln!("MAC_SLOW_READ {}", started.elapsed().as_nanos());
				}
				value
			};
			if !matches!(result, Err(ClipboardError::Changed(_))) {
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
			let started = Instant::now();
			let mut guard = access(r)?;
			let acquired = Instant::now();
			*guard = None;
			let revision = self.board.clearContents() as u64;
			if !objects.is_empty() && !self.board.writeObjects(&objects) {
				return Err(ClipboardError::PartialWrite {
					committed: vec![],
					cause: Box::new(ClipboardError::Backend("writeObjects failed".into())),
				});
			}
			if self.board.changeCount() as u64 == revision {
				*guard = Some(Publication {
					revision,
					file_urls: urls,
				});
			}
			drop(guard);
			if *PROFILE {
				eprintln!(
					"MAC_WRITE_TIMING {} {}",
					(acquired - started).as_nanos(),
					acquired.elapsed().as_nanos()
				);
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
