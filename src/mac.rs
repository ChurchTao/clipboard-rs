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
	items: Vec<HashMap<String, Arc<Vec<u8>>>>,
}

struct BoardState {
	sessions: usize,
	publication: Option<Publication>,
}

impl BoardState {
	fn observe(&mut self, revision: u64) -> Option<&Publication> {
		if self
			.publication
			.as_ref()
			.is_some_and(|own| own.revision != revision)
		{
			self.publication = None;
		}
		self.publication.as_ref()
	}
}

// AppKit shares a mutable type cache between sessions and their monitors.
// Keep one snapshot of eagerly published data, tied to the native generation.
// Payload copies and foreign rendering can then run outside the AppKit lock.
static BOARD: parking_lot::FairMutex<BoardState> = parking_lot::FairMutex::new(BoardState {
	sessions: 0,
	publication: None,
});

fn access(r: &Request<'_>) -> Result<parking_lot::FairMutexGuard<'static, BoardState>> {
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
		let mut state = access(&Request {
			deadline: Instant::now() + o.timeout,
			cancelled: &|| false,
		})?;
		state.sessions += 1;
		Ok(Self {
			board: NSPasteboard::generalPasteboard(),
			reader: native_reader::NativeReader::shared(),
			interval: o.poll_interval,
			timeout: o.timeout,
		})
	}
}
impl Drop for Mac {
	fn drop(&mut self) {
		let mut state = BOARD.lock();
		state.sessions -= 1;
		if state.sessions == 0 {
			// Keep the existing file URL fallback for a later session in this
			// process. AppKit can withhold URLs to nonexistent files from a helper.
			state.publication = state.publication.take().filter(|own| {
				own.items
					.iter()
					.any(|item| item.contains_key("public.file-url"))
			});
			if let Some(own) = &mut state.publication {
				for item in &mut own.items {
					item.retain(|name, _| name == "public.file-url");
				}
			}
		}
	}
}

impl Driver for Mac {
	fn revision(&self, r: &Request<'_>) -> Result<u64> {
		let mut guard = access(r)?;
		let current = self.board.changeCount() as u64;
		guard.observe(current);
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
		let (revision, local) = {
			let mut state = access(r)?;
			let revision = self.board.changeCount() as u64;
			let local = state
				.observe(revision)
				.and_then(|own| own.items.get(index))
				.and_then(|item| item.get(&target.name))
				.cloned();
			(revision, local)
		};
		if let Some(data) = local {
			if data.len() > limit {
				return Err(too_large());
			}
			return Ok(Some(data.to_vec()));
		}

		loop {
			let result = self
				.reader
				.read(revision, index as u64, &target.name, limit, r);
			if !matches!(result, Err(ClipboardError::Changed(_))) || self.revision(r)? != revision {
				return result;
			}
			// The helper's AppKit client may observe a publication later than
			// the host. Retry only the same revision within the same deadline.
			std::thread::sleep(Duration::from_millis(1));
		}
	}
	fn replace(&mut self, items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		autoreleasepool(|_| {
			let mut objects = Vec::with_capacity(items.len());
			let mut snapshot = Vec::with_capacity(items.len());
			for values in items {
				let item = NSPasteboardItem::new();
				let mut mapped: HashMap<String, Arc<Vec<u8>>> = HashMap::new();
				for p in values {
					let name = type_name(&p.format).to_owned();
					if let Some(prior) = mapped.get(&name) {
						if prior.as_slice() != p.bytes {
							return Err(ClipboardError::InvalidInput(
								"conflicting pasteboard types".into(),
							));
						}
						continue;
					}
					let data = NSData::with_bytes(&p.bytes);
					if !item.setData_forType(&data, &NSString::from_str(&name)) {
						return Err(ClipboardError::InvalidData(
							"pasteboard rejected representation".into(),
						));
					}
					mapped.insert(name, Arc::new(p.bytes));
				}
				snapshot.push(mapped);
				objects.push(ProtocolObject::from_retained(item));
			}
			let objects = NSArray::from_retained_slice(&objects);
			let mut state = access(r)?;
			state.publication = None;
			let revision = self.board.clearContents() as u64;
			if !objects.is_empty() && !self.board.writeObjects(&objects) {
				return Err(ClipboardError::PartialWrite {
					committed: vec![],
					cause: Box::new(ClipboardError::Backend("writeObjects failed".into())),
				});
			}
			if self.board.changeCount() as u64 == revision {
				state.publication = Some(Publication {
					revision,
					items: snapshot,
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
					let Some(mut state) = BOARD.try_lock() else {
						continue;
					};
					let next =
						autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount() as u64);
					state.observe(next);
					drop(state);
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
