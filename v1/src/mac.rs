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

// AppKit shares the general pasteboard type cache across connections in a
// process. Even querying item.types() concurrently can invalidate that cache.
static BOARD: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn access(r: &Request<'_>) -> Result<parking_lot::MutexGuard<'static, ()>> {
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
			interval: o.poll_interval,
			timeout: o.timeout,
		})
	}
}
impl Driver for Mac {
	fn revision(&self, r: &Request<'_>) -> Result<u64> {
		let _guard = access(r)?;
		Ok(self.board.changeCount() as u64)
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
		let _guard = access(r)?;
		autoreleasepool(|_| {
			let Some(items) = self.board.pasteboardItems() else {
				return Ok(None);
			};
			if index >= items.len() {
				return Ok(None);
			}
			let item = items.objectAtIndex(index);
			let Some(data) = item.dataForType(&NSString::from_str(&target.name)) else {
				return Ok(None);
			};
			r.check()?;
			if data.len() > limit {
				return Err(too_large());
			}
			Ok(Some(data.to_vec()))
		})
	}
	fn replace(&mut self, items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		autoreleasepool(|_| {
			let mut objects = Vec::with_capacity(items.len());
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
				objects.push(ProtocolObject::from_retained(item));
			}
			let objects = NSArray::from_retained_slice(&objects);
			let _guard = access(r)?;
			self.board.clearContents();
			if !objects.is_empty() && !self.board.writeObjects(&objects) {
				return Err(ClipboardError::PartialWrite {
					committed: vec![],
					cause: Box::new(ClipboardError::Backend("writeObjects failed".into())),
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
