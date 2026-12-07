use crate::{
	apple::{portable, type_name},
	*,
};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{
	rc::{autoreleasepool, Retained},
	runtime::AnyObject,
	MainThreadMarker,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSProgress, NSString};
use objc2_ui_kit::{UIApplication, UIApplicationState, UIPasteboard};
use std::{
	collections::BTreeMap,
	sync::{mpsc, Weak},
	time::Duration,
};

pub(super) struct Ios {
	timeout: Duration,
	interval: Duration,
}
impl Ios {
	pub fn new(o: &Options) -> Result<Self> {
		DispatchTime::try_from(o.poll_interval).map_err(|_| {
			ClipboardError::InvalidInput("polling interval exceeds dispatch timer range".into())
		})?;
		on_main(
			&Request {
				deadline: Instant::now() + o.timeout,
				cancelled: &|| false,
			},
			false,
			|_| Ok(()),
		)?;
		Ok(Self {
			timeout: o.timeout,
			interval: o.poll_interval,
		})
	}
}

// UIKit objects stay on the main queue. A timeout or dropped future revokes a
// queued call. Once setItems starts, its caller waits for the commit result.
fn on_main<T: Send + 'static>(
	r: &Request<'_>,
	commit: bool,
	op: impl FnOnce(&UIPasteboard) -> Result<T> + Send + 'static,
) -> Result<T> {
	r.check()?;
	let pending = Arc::new(AtomicBool::new(true));
	let queued = pending.clone();
	let deadline = r.deadline;
	let (tx, rx) = mpsc::channel();
	DispatchQueue::main().exec_async(move || {
		if !queued.swap(false, Ordering::AcqRel) {
			return;
		}
		let result = if Instant::now() >= deadline {
			Err(timed_out())
		} else {
			autoreleasepool(|_| op(&UIPasteboard::generalPasteboard()))
		};
		let _ = tx.send(result);
	});
	loop {
		let wait = deadline
			.saturating_duration_since(Instant::now())
			.min(Duration::from_millis(20));
		match rx.recv_timeout(wait) {
			Ok(result) => return result,
			Err(mpsc::RecvTimeoutError::Disconnected) => return Err(closed()),
			Err(mpsc::RecvTimeoutError::Timeout) => {
				if let Err(e) = r.check() {
					if pending.swap(false, Ordering::AcqRel) || !commit {
						return Err(e);
					}
					return rx.recv().map_err(|_| closed())?;
				}
			}
		}
	}
}
fn foreground_count(board: &UIPasteboard) -> Option<i64> {
	let main = MainThreadMarker::new().expect("running on UIKit main queue");
	let app = UIApplication::sharedApplication(main);
	// All non-atomic pasteboard properties are accessed on the main queue.
	(app.applicationState() == UIApplicationState::Active)
		.then(|| unsafe { board.changeCount() } as i64)
}
// Progress may arrive after the waiting Rust future has already been dropped.
struct Transfer(Option<Retained<NSProgress>>);
impl Drop for Transfer {
	fn drop(&mut self) {
		if let Some(progress) = &self.0 {
			progress.cancel()
		}
	}
}
fn provider_error(e: &NSError) -> ClipboardError {
	let domain = e.domain().to_string();
	let code = e.code() as i64;
	let reason = std::io::Error::other(format!("{domain} ({code}): {}", e.localizedDescription()));
	let context = ErrorContext::native(Backend::Ios, Some(code), reason);
	match (domain.as_str(), code) {
		("NSCocoaErrorDomain", 257) | ("NSPOSIXErrorDomain", 1 | 13) => {
			ClipboardError::PermissionDenied(context)
		}
		_ => ClipboardError::Backend(context),
	}
}
struct Monitor {
	publisher: Publisher,
	interval: Duration,
}
impl Monitor {
	fn schedule(weak: Weak<Self>, last: Option<i64>, interval: Duration) -> Result<()> {
		let when = DispatchTime::try_from(interval).map_err(|_| timed_out())?;
		DispatchQueue::main()
			.after(when, move || {
				let Some(this) = weak.upgrade() else { return };
				let current =
					autoreleasepool(|_| foreground_count(&UIPasteboard::generalPasteboard()));
				if current.is_some() && last != current {
					this.publisher.notify()
				}
				if let Err(e) = Self::schedule(weak, current, this.interval) {
					this.publisher.failed(e)
				}
			})
			.map_err(|_| closed())
	}
}
impl Driver for Ios {
	fn revision(&self, r: &Request<'_>) -> Result<u64> {
		on_main(r, false, |board| Ok(unsafe { board.changeCount() } as u64))
	}
	fn targets(&self, r: &Request<'_>) -> Result<Vec<Vec<Target>>> {
		on_main(r, false, |board| {
			let count = unsafe { board.numberOfItems() };
			if count == 0 {
				return Ok(Vec::new());
			}
			// A nil index set requests types for every item without fetching item data.
			let types = board.pasteboardTypesForItemSet(None).ok_or_else(|| {
				ClipboardError::Unavailable("UIKit withheld pasteboard metadata".into())
			})?;
			if types.len() != count as usize {
				return Err(ClipboardError::Changed(
					"pasteboard item count changed".into(),
				));
			}
			Ok(types
				.iter()
				.map(|group| {
					group
						.iter()
						.map(|ty| {
							let name = ty.to_string();
							Target {
								id: 0,
								portable: portable(&name),
								name,
							}
						})
						.collect()
				})
				.collect())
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
		let name = target.name.clone();
		let (reply, answer) = mpsc::channel();
		let mut transfer = on_main(r, false, move |board| {
			// Access UIKit's non-atomic provider array exclusively on the main queue.
			let providers = unsafe { board.itemProviders() };
			if index >= providers.len() {
				return Err(ClipboardError::Unavailable(
					"UIKit withheld the advertised pasteboard item".into(),
				));
			}
			let provider = providers.objectAtIndex(index);
			let done = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
				// Foundation retains both optional arguments for the duration of this callback.
				let result = if let Some(e) = unsafe { error.as_ref() } {
					Err(provider_error(e))
				} else if let Some(d) = unsafe { data.as_ref() } {
					if d.len() > limit {
						Err(too_large())
					} else {
						Ok(Some(d.to_vec()))
					}
				} else {
					Err(ClipboardError::Unavailable(
						"pasteboard provider returned no data".into(),
					))
				};
				let _ = reply.send(result);
			});
			// The copied completion block captures only a Send channel and the byte limit.
			Ok(Transfer(Some(unsafe {
				provider.loadDataRepresentationForTypeIdentifier_completionHandler(
					&NSString::from_str(&name),
					&done,
				)
			})))
		})?;
		loop {
			r.check()?;
			match answer.recv_timeout(
				Duration::from_millis(20).min(r.deadline.saturating_duration_since(Instant::now())),
			) {
				Ok(result) => {
					transfer.0.take();
					return result;
				}
				Err(mpsc::RecvTimeoutError::Timeout) => (),
				Err(mpsc::RecvTimeoutError::Disconnected) => return Err(closed()),
			}
		}
	}
	fn replace(&mut self, items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		let mut prepared = Vec::with_capacity(items.len());
		for item in items {
			let mut values = BTreeMap::new();
			for p in item {
				let name = type_name(&p.format).to_owned();
				if values
					.get(&name)
					.is_some_and(|previous| previous != &p.bytes)
				{
					return Err(ClipboardError::InvalidInput(
						"conflicting pasteboard types".into(),
					));
				}
				values.insert(name, p.bytes);
			}
			prepared.push(values);
		}
		let deadline = r.deadline;
		on_main(r, true, move |board| {
			let mut objects = Vec::with_capacity(prepared.len());
			for item in prepared {
				let mut keys = Vec::with_capacity(item.len());
				let mut data = Vec::with_capacity(item.len());
				for (name, bytes) in item {
					keys.push(NSString::from_str(&name));
					data.push(NSData::from_vec(bytes).into_super().into_super());
				}
				let refs = keys.iter().map(|k| &**k).collect::<Vec<_>>();
				objects.push(NSDictionary::<NSString, AnyObject>::from_retained_objects(
					&refs, &data,
				));
			}
			// Every key is a UTI and every value an NSData. setItems replaces
			// the entire ordered array in one call on the application main queue.
			let items = NSArray::from_retained_slice(&objects);
			if Instant::now() >= deadline {
				return Err(timed_out());
			}
			unsafe { board.setItems(&items) };
			Ok(())
		})
	}
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard> {
		let monitor = Arc::new(Monitor {
			publisher,
			interval: self.interval,
		});
		let weak = Arc::downgrade(&monitor);
		let interval = self.interval;
		on_main(
			&Request {
				deadline: Instant::now() + self.timeout,
				cancelled: &|| false,
			},
			false,
			move |board| Monitor::schedule(weak, foreground_count(board), interval),
		)?;
		Ok(Box::new(monitor))
	}
}
