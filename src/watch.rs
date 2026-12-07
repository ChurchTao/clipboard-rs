use crate::{ClipboardError, Result};
use futures_lite::Stream;
use std::{
	pin::Pin,
	sync::{Arc, Mutex, Weak},
	task::{Context, Poll, Waker},
};

#[derive(Clone, Copy, Debug)]
pub struct Change {
	pub sequence: u64,
	pub coalesced: bool,
}

#[derive(Default)]
struct Slot {
	pending: Option<Result<Change>>,
	ended: bool,
	waker: Option<Waker>,
}
struct Listener {
	hub: Weak<Mutex<Registry>>,
	slot: Mutex<Slot>,
}
#[derive(Clone)]
/// Cancels one subscription. Dropping this handle leaves the subscription active.
pub struct CancelHandle(Arc<Listener>);
impl CancelHandle {
	pub fn cancel(&self) {
		let wake = {
			let mut slot = self.0.slot.lock().unwrap();
			slot.pending = None;
			slot.ended = true;
			slot.waker.take()
		};
		if let Some(w) = wake {
			w.wake();
		}
		if let Some(hub) = self.0.hub.upgrade() {
			let mut reg = hub.lock().unwrap();
			reg.listeners
				.retain(|w| !w.ptr_eq(&Arc::downgrade(&self.0)));
			if reg.listeners.is_empty() {
				reg.monitor.take();
			}
		}
	}
}
/// A bounded stream of change notifications. Dropping it cancels this listener.
pub struct Subscription(CancelHandle);
impl Subscription {
	pub fn cancel_handle(&self) -> CancelHandle {
		self.0.clone()
	}
}
impl Drop for Subscription {
	fn drop(&mut self) {
		self.0.cancel()
	}
}
impl Stream for Subscription {
	type Item = Result<Change>;
	fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
		let mut s = self.0 .0.slot.lock().unwrap();
		if let Some(item) = s.pending.take() {
			return Poll::Ready(Some(item));
		}
		if s.ended {
			return Poll::Ready(None);
		}
		s.waker = Some(cx.waker().clone());
		Poll::Pending
	}
}

pub(crate) type MonitorGuard = Box<dyn Send>;
#[derive(Default)]
struct Registry {
	listeners: Vec<Weak<Listener>>,
	monitor: Option<MonitorGuard>,
	generation: u64,
	sequence: u64,
}
#[derive(Default)]
pub(crate) struct Hub(Arc<Mutex<Registry>>);
#[derive(Clone)]
pub(crate) struct Publisher {
	hub: Weak<Mutex<Registry>>,
	generation: u64,
}
impl Publisher {
	pub fn notify(&self) {
		self.publish(None)
	}
	#[cfg_attr(target_os = "macos", allow(dead_code))]
	pub fn failed(&self, e: ClipboardError) {
		self.publish(Some(e))
	}
	fn publish(&self, error: Option<ClipboardError>) {
		let Some(h) = self.hub.upgrade() else { return };
		let mut r = h.lock().unwrap();
		if r.generation != self.generation {
			return;
		}
		r.sequence = r.sequence.wrapping_add(1);
		let seq = r.sequence;
		let mut wakes = Vec::new();
		for listener in r.listeners.iter().filter_map(Weak::upgrade) {
			let mut slot = listener.slot.lock().unwrap();
			if slot.ended {
				continue;
			}
			slot.pending = Some(match &error {
				Some(e) => {
					slot.ended = true;
					Err(e.clone())
				}
				None => Ok(Change {
					sequence: seq,
					coalesced: slot.pending.is_some(),
				}),
			});
			if let Some(w) = slot.waker.take() {
				wakes.push(w)
			}
		}
		if error.is_some() {
			r.listeners.clear();
			r.monitor.take();
		}
		drop(r);
		for w in wakes {
			w.wake()
		}
	}
}
impl Hub {
	pub fn subscribe(
		&self,
		start: impl FnOnce(Publisher) -> Result<MonitorGuard>,
	) -> Result<Subscription> {
		let mut r = self.0.lock().unwrap();
		let needs_monitor = r.monitor.is_none();
		if needs_monitor {
			r.generation = r.generation.wrapping_add(1);
		}
		let generation = r.generation;
		let listener = Arc::new(Listener {
			hub: Arc::downgrade(&self.0),
			slot: Mutex::default(),
		});
		r.listeners.push(Arc::downgrade(&listener));
		let subscription = Subscription(CancelHandle(listener));
		drop(r);
		if needs_monitor {
			// The session worker serializes subscribe calls. A native monitor can
			// deliver events (including failure) before registration returns.
			let guard = start(Publisher {
				hub: Arc::downgrade(&self.0),
				generation,
			})?;
			let mut r = self.0.lock().unwrap();
			if !r.listeners.is_empty() {
				r.monitor = Some(guard);
			}
		}
		Ok(subscription)
	}
}
impl Drop for Hub {
	fn drop(&mut self) {
		let listeners = std::mem::take(&mut self.0.lock().unwrap().listeners);
		for l in listeners.into_iter().filter_map(|w| w.upgrade()) {
			CancelHandle(l).cancel()
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use futures_lite::{
		future::{block_on, poll_once},
		StreamExt,
	};

	#[test]
	fn coalescing_and_terminal_errors_are_per_subscription() {
		let hub = Hub::default();
		let mut publisher = None;
		let mut first = hub
			.subscribe(|p| {
				publisher = Some(p);
				Ok(Box::new(()))
			})
			.unwrap();
		let mut second = hub
			.subscribe(|_| panic!("duplicate native listener"))
			.unwrap();
		let publisher = publisher.unwrap();
		publisher.notify();
		let initial = block_on(first.next()).unwrap().unwrap();
		publisher.notify();
		let latest = block_on(second.next()).unwrap().unwrap();
		assert!(latest.coalesced && latest.sequence > initial.sequence);
		assert!(!block_on(first.next()).unwrap().unwrap().coalesced);
		assert!(block_on(poll_once(first.next())).is_none());
		first.cancel_handle().cancel();
		publisher.failed(crate::closed());
		assert!(block_on(first.next()).is_none());
		assert!(block_on(second.next()).unwrap().is_err());
		assert!(block_on(second.next()).is_none());
	}

	#[test]
	fn abandoned_next_and_stale_monitor_do_not_cancel_new_events() {
		use std::sync::mpsc;
		let hub = Hub::default();
		let (tx, rx) = mpsc::channel::<()>();
		let mut old = None;
		let mut first = hub
			.subscribe(|p| {
				old = Some(p);
				Ok(Box::new(tx))
			})
			.unwrap();
		drop(first.cancel_handle());
		assert!(block_on(poll_once(first.next())).is_none());
		let old = old.unwrap();
		old.notify();
		assert!(block_on(first.next()).unwrap().is_ok());
		old.notify();
		first.cancel_handle().cancel();
		assert!(block_on(first.next()).is_none());
		assert!(matches!(
			rx.try_recv(),
			Err(mpsc::TryRecvError::Disconnected)
		));
		let mut new = None;
		let mut second = hub
			.subscribe(|p| {
				new = Some(p);
				Ok(Box::new(()))
			})
			.unwrap();
		old.failed(crate::closed());
		old.notify();
		assert!(block_on(poll_once(second.next())).is_none());
		new.unwrap().notify();
		assert!(block_on(second.next()).unwrap().is_ok());
	}
}
