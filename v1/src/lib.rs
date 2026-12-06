#![doc = include_str!("../README.md")]
// On platforms whose RFC backend has not landed yet the public types remain
// usable and open returns Unsupported.
#![cfg_attr(
	not(any(
		windows,
		target_os = "macos",
		target_os = "ios",
		all(target_os = "linux", any(feature = "x11", feature = "wayland"))
	)),
	allow(dead_code)
)]
#[cfg(target_os = "android")]
compile_error!("clipboard-rs does not support Android");
pub mod blocking;
mod files;
#[cfg(feature = "image")]
mod pixels;
use std::path::PathBuf;
mod types;
mod watch;
pub use types::*;
pub use watch::{CancelHandle, Change, Subscription};

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(any(windows, target_os = "macos"))]
mod native_reader;
#[cfg(all(target_os = "linux", feature = "wayland"))]
mod wayland;
#[cfg(windows)]
mod win;
#[cfg(all(target_os = "linux", feature = "x11"))]
mod x11;

use async_channel::Sender;
use futures_channel::oneshot;
use std::{
	sync::{
		atomic::{AtomicBool, AtomicU64, Ordering},
		Arc,
	},
	time::Instant,
};
use types::Target;
use watch::{Hub, MonitorGuard, Publisher};

struct Request<'a> {
	deadline: Instant,
	cancelled: &'a dyn Fn() -> bool,
}
impl Request<'_> {
	fn check(&self) -> Result<()> {
		if (self.cancelled)() {
			return Err(closed());
		}
		if Instant::now() >= self.deadline {
			return Err(timed_out());
		}
		Ok(())
	}
}
struct Payload {
	format: Format,
	bytes: Vec<u8>,
}
trait Driver {
	fn revision(&self, _: &Request<'_>) -> Result<u64>;
	fn targets(&self, req: &Request<'_>) -> Result<Vec<Vec<Target>>>;
	fn read(
		&self,
		index: usize,
		target: &Target,
		format: &Format,
		limit: usize,
		req: &Request<'_>,
	) -> Result<Option<Vec<u8>>>;
	fn replace(&mut self, items: Vec<Vec<Payload>>, req: &Request<'_>) -> Result<()>;
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard>;
}
struct Worker {
	driver: Box<dyn Driver>,
	caps: Capabilities,
	limit: usize,
	hub: Hub,
}
impl Worker {
	fn inspect(&self, r: &Request<'_>) -> Result<Offer> {
		let revision = self.driver.revision(r)?;
		let groups = self.driver.targets(r)?;
		self.check_revision(revision, r)?;
		let items = groups
			.into_iter()
			.enumerate()
			.map(|(index, targets)| {
				let mut formats = Vec::new();
				let mut native_names = std::collections::HashSet::new();
				for t in &targets {
					if let Some(f) = &t.portable {
						if !formats.contains(f) {
							formats.push(f.clone())
						}
					}
					let id = matches!(self.caps.backend, Backend::X11 | Backend::Windows)
						.then_some(t.id);
					if native_names.insert((id, &t.name)) {
						formats.push(Format::Native(NativeFormat {
							session: self.caps.session,
							name: t.name.clone(),
							id,
						}));
					}
				}
				#[cfg(feature = "image")]
				if formats.contains(&Format::Png) && !formats.contains(&Format::Rgba8) {
					formats.push(Format::Rgba8)
				}
				ItemInfo {
					index,
					formats,
					targets,
				}
			})
			.collect::<Vec<_>>();
		Ok(Offer {
			session: self.caps.session,
			revision,
			consistency: if matches!(
				self.caps.backend,
				Backend::MacOs | Backend::Ios | Backend::Wayland
			) || (self.caps.backend == Backend::Windows && revision != 0)
			{
				Consistency::Checked
			} else {
				Consistency::BestEffort
			},
			items: items.into(),
		})
	}
	fn check_revision(&self, expected: u64, r: &Request<'_>) -> Result<()> {
		if self.driver.revision(r)? != expected {
			return Err(ClipboardError::Changed("offer was replaced".into()));
		}
		Ok(())
	}
	fn validate_format(&self, f: &Format) -> Result<()> {
		if matches!(f,Format::Native(n) if n.session!=self.caps.session) {
			return Err(ClipboardError::InvalidInput(
				"format belongs to a different session".into(),
			));
		}
		Ok(())
	}
	fn validate_request(&self, formats: &[Format]) -> Result<()> {
		for (i, f) in formats.iter().enumerate() {
			self.validate_format(f)?;
			if formats[..i].contains(f) {
				return Err(ClipboardError::InvalidInput(
					"duplicate requested format".into(),
				));
			}
		}
		Ok(())
	}
	fn read_one(
		&self,
		item: &ItemInfo,
		f: &Format,
		budget: &mut usize,
		r: &Request<'_>,
	) -> Result<Option<Value>> {
		r.check()?;
		let Some(t) = item.target(f) else {
			return Ok(None);
		};
		let wire_limit = *budget;
		#[cfg(feature = "image")]
		let wire_limit = if *f == Format::Rgba8 {
			pixels::wire_limit(*budget)
		} else {
			wire_limit
		};
		let Some(bytes) = self.driver.read(item.index, t, f, wire_limit, r)? else {
			return Ok(None);
		};
		Value::decode(f, bytes, self.caps.backend, t, budget).map(Some)
	}
	fn preferred(&self, formats: &[Format], r: &Request<'_>) -> Result<Option<Value>> {
		if formats.is_empty() {
			return Err(ClipboardError::InvalidInput("empty preference list".into()));
		}
		self.validate_request(formats)?;
		let offer = self.inspect(r)?;
		let mut budget = self.limit;
		if let Some(item) = offer.first_matching(formats) {
			for format in formats {
				let value = self.read_one(item, format, &mut budget, r);
				self.check_revision(offer.revision, r)?;
				if let Some(value) = value? {
					return Ok(Some(value));
				}
			}
		}
		self.check_revision(offer.revision, r)?;
		Ok(None)
	}
	fn read_item(
		&self,
		offer: &Offer,
		index: usize,
		formats: &[Format],
		r: &Request<'_>,
	) -> Result<Vec<ReadSlot>> {
		if offer.session != self.caps.session {
			return Err(ClipboardError::InvalidInput("foreign offer".into()));
		}
		let item = offer
			.items
			.get(index)
			.ok_or_else(|| ClipboardError::InvalidInput("invalid item index".into()))?;
		self.validate_request(formats)?;
		self.check_revision(offer.revision, r)?;
		let mut slots = Vec::new();
		let mut budget = self.limit;
		for f in formats {
			let value = match self.read_one(item, f, &mut budget, r) {
				value @ (Ok(_)
				| Err(ClipboardError::InvalidData(_) | ClipboardError::Unsupported(_))) => value,
				Err(e) => return Err(e),
			};
			slots.push(ReadSlot {
				format: f.clone(),
				value,
			});
		}
		self.check_revision(offer.revision, r)?;
		Ok(slots)
	}
	fn write(&mut self, items: Vec<Item>, r: &Request<'_>) -> Result<()> {
		let mut groups = Vec::with_capacity(items.len());
		let mut budget = self.limit;
		for item in items {
			let mut values = Vec::new();
			for value in item.0 {
				let format = value.format();
				self.validate_format(&format)?;
				let bytes = value.encode(self.caps.backend, &mut budget)?;
				values.push(Payload { format, bytes });
			}
			groups.push(values);
		}
		self.driver.replace(groups, r)
	}
}

type Job = Box<dyn FnOnce(&mut Worker) + Send>;
struct Session {
	tx: Sender<Job>,
	caps: Capabilities,
	timeout: std::time::Duration,
}
#[derive(Clone)]
/// Cloneable handle to one clipboard session. Keep a handle alive to serve X11 and Wayland selections.
pub struct Clipboard(Arc<Session>);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Options {
	pub async fn open(self) -> Result<Clipboard> {
		if self.timeout.is_zero()
			|| Instant::now().checked_add(self.timeout).is_none()
			|| self.poll_interval.is_zero()
			|| self.max_bytes == 0
		{
			return Err(ClipboardError::InvalidInput(
				"invalid timeout, interval, or byte budget".into(),
			));
		}
		if self.seat.is_some() && !matches!(self.backend, Backend::Wayland | Backend::Auto) {
			return Err(ClipboardError::Unsupported(
				"seat selection requires Wayland".into(),
			));
		}
		let (tx, rx) = async_channel::bounded::<Job>(32);
		let (ready, opened) = oneshot::channel();
		let timeout = self.timeout;
		let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
		std::thread::Builder::new()
			.name("clipboard-session".into())
			.spawn(move || {
				let mut worker = match connect(self, id) {
					Ok(w) => w,
					Err(e) => {
						let _ = ready.send(Err(e));
						return;
					}
				};
				if ready.send(Ok(worker.caps.clone())).is_err() {
					return;
				}
				while let Ok(job) = rx.recv_blocking() {
					job(&mut worker)
				}
			})
			.map_err(|_| ClipboardError::Unavailable("cannot start session worker".into()))?;
		let caps = futures_lite::future::or(async { opened.await.map_err(|_| closed())? }, async {
			futures_timer::Delay::new(timeout).await;
			Err(timed_out())
		})
		.await?;
		Ok(Clipboard(Arc::new(Session { tx, caps, timeout })))
	}
	pub fn open_blocking(self) -> Result<blocking::Clipboard> {
		blocking::wait(self.open()).map(blocking::Clipboard)
	}
}
fn connect(options: Options, id: u64) -> Result<Worker> {
	let (driver, backend, watch) = open_driver(&options)?;
	Ok(Worker {
		driver,
		caps: Capabilities {
			backend,
			watch,
			session: id,
		},
		limit: options.max_bytes,
		hub: Hub::default(),
	})
}

type OpenedDriver = (Box<dyn Driver>, Backend, WatchSupport);
#[cfg(all(target_os = "linux", feature = "x11"))]
fn open_x11(options: &Options) -> Result<OpenedDriver> {
	let driver = x11::X11::open(options)?;
	let watch = driver.watch_support();
	Ok((Box::new(driver), Backend::X11, watch))
}
fn open_driver(options: &Options) -> Result<OpenedDriver> {
	#[cfg(all(target_os = "linux", feature = "wayland"))]
	if options.backend == Backend::Wayland
		|| (options.backend == Backend::Auto
			&& (!cfg!(feature = "x11")
				|| options.seat.is_some()
				|| std::env::var_os("WAYLAND_DISPLAY").is_some()
				|| std::env::var_os("WAYLAND_SOCKET").is_some()))
	{
		match wayland::Wayland::open(options) {
			Ok(driver) => return Ok((Box::new(driver), Backend::Wayland, WatchSupport::Events)),
			#[cfg(feature = "x11")]
			Err(e @ (ClipboardError::Unsupported(_) | ClipboardError::Unavailable(_)))
				if options.backend == Backend::Auto && options.seat.is_none() =>
			{
				return open_x11(options).map_err(|x| {
					ClipboardError::Unavailable(format!("Wayland: {e}; X11: {x}").as_str().into())
				});
			}
			Err(e) => return Err(e),
		}
	}
	if options.seat.is_some() {
		return Err(ClipboardError::Unsupported(
			"seat selection requires Wayland".into(),
		));
	}
	match options.backend {
		#[cfg(target_os = "ios")]
		Backend::Ios | Backend::Auto if options.selection == Selection::Clipboard => Ok((
			Box::new(ios::Ios::new(options)?),
			Backend::Ios,
			WatchSupport::Polling,
		)),
		#[cfg(target_os = "macos")]
		Backend::MacOs | Backend::Auto if options.selection == Selection::Clipboard => Ok((
			Box::new(mac::Mac::open(options)?),
			Backend::MacOs,
			WatchSupport::Polling,
		)),
		#[cfg(all(target_os = "linux", feature = "x11"))]
		Backend::X11 | Backend::Auto => open_x11(options),
		#[cfg(windows)]
		Backend::Windows | Backend::Auto if options.selection == Selection::Clipboard => Ok((
			Box::new(win::Windows::open()?),
			Backend::Windows,
			WatchSupport::Events,
		)),
		_ => Err(ClipboardError::Unsupported(
			"backend or selection unavailable in this build".into(),
		)),
	}
}

#[derive(Clone, Copy)]
enum Operation {
	Read,
	Update,
}

impl Clipboard {
	pub async fn open() -> Result<Self> {
		Options::new().open().await
	}
	async fn run<T: Send + 'static>(
		&self,
		kind: Operation,
		op: impl FnOnce(&mut Worker, &Request<'_>) -> Result<T> + Send + 'static,
	) -> Result<T> {
		let (reply, answer) = oneshot::channel();
		let deadline = Instant::now() + self.0.timeout;
		// A queued operation may expire before dispatch. A read can also stop
		// waiting inside an uninterruptible OS call without abandoning a commit.
		let pending = Arc::new(AtomicBool::new(true));
		let queued = pending.clone();
		let work = async {
			self.0
				.tx
				.send(Box::new(move |worker| {
					if !queued.swap(false, Ordering::AcqRel) {
						return;
					}
					let request = Request {
						deadline,
						cancelled: &|| reply.is_canceled(),
					};
					let value = request.check().and_then(|()| op(worker, &request));
					let value = if matches!(kind, Operation::Read) && Instant::now() >= deadline {
						Err(timed_out())
					} else {
						value
					};
					let _ = reply.send(value);
				}))
				.await
				.map_err(|_| closed())?;
			answer.await.map_err(|_| closed())?
		};
		let expiry = async {
			futures_timer::Delay::new(deadline.saturating_duration_since(Instant::now())).await;
			if pending.swap(false, Ordering::AcqRel) || matches!(kind, Operation::Read) {
				Err(timed_out())
			} else {
				std::future::pending().await
			}
		};
		futures_lite::future::or(work, expiry).await
	}
	pub fn capabilities(&self) -> &Capabilities {
		&self.0.caps
	}
	pub fn named_format(&self, name: &str) -> Result<NativeFormat> {
		if matches!(self.capabilities().backend(), Backend::MacOs | Backend::Ios)
			&& name
				.bytes()
				.any(|b| b.is_ascii() && !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')))
		{
			return Err(ClipboardError::InvalidInput(
				"expected an Apple uniform type identifier".into(),
			));
		}
		let too_long = match self.capabilities().backend() {
			Backend::Windows => name.encode_utf16().count() > 255,
			Backend::Wayland => name.len() > 4083,
			_ => name.len() > u16::MAX as usize,
		};
		if name.is_empty() || name.contains('\0') || too_long {
			return Err(ClipboardError::InvalidInput("invalid native name".into()));
		}
		Ok(NativeFormat {
			session: self.0.caps.session,
			name: name.into(),
			id: None,
		})
	}
	/// Enumerate items and formats without fetching their payloads.
	pub async fn inspect(&self) -> Result<Offer> {
		self.run(Operation::Read, |w, r| w.inspect(r)).await
	}
	/// Read the requested representations of a single item in this session’s offer.
	pub async fn read_item(
		&self,
		offer: &Offer,
		index: usize,
		formats: &[Format],
	) -> Result<Vec<ReadSlot>> {
		let offer = offer.clone();
		let formats = formats.to_vec();
		self.run(Operation::Read, move |w, r| {
			w.read_item(&offer, index, &formats, r)
		})
		.await
	}
	/// Select the first matching item, then read its first available preferred format.
	pub async fn read_preferred(&self, formats: &[Format]) -> Result<Option<Value>> {
		let formats = formats.to_vec();
		self.run(Operation::Read, move |w, r| w.preferred(&formats, r))
			.await
	}
	/// Return the first text representation. An empty string is distinct from absent text.
	pub async fn read_text(&self) -> Result<Option<String>> {
		Ok(self
			.read_preferred(&[Format::Text])
			.await?
			.map(|v| match v {
				Value::Text(s) => s,
				_ => unreachable!(),
			}))
	}
	/// Collect the ordered file representations of all items in one offer.
	pub async fn read_files(&self) -> Result<Option<Vec<PathBuf>>> {
		self.run(Operation::Read, |w, r| {
			let offer = w.inspect(r)?;
			let mut budget = w.limit;
			let mut paths = Vec::new();
			for item in offer.items() {
				let result = w.read_one(item, &Format::Files, &mut budget, r);
				w.check_revision(offer.revision, r)?;
				if let Some(Value::Files(more)) = result? {
					paths.extend(more)
				}
			}
			Ok((!paths.is_empty()).then_some(paths))
		})
		.await
	}
	/// Publish an ordered file list, projecting to native file items where necessary.
	pub async fn write_files(&self, paths: Vec<PathBuf>) -> Result<()> {
		if self.capabilities().multiple_items() {
			self.write_items(
				paths
					.into_iter()
					.map(|p| Item::new().with(Value::Files(vec![p])))
					.collect(),
			)
			.await
		} else {
			self.write(Item::new().with(Value::Files(paths))).await
		}
	}
	pub async fn write_text(&self, s: impl Into<String> + Send) -> Result<()> {
		self.write(Item::new().text(s)).await
	}
	pub async fn write(&self, item: Item) -> Result<()> {
		self.write_items(vec![item]).await
	}
	/// Replace all items. Backends with a single logical item reject multiple items before clearing.
	pub async fn write_items(&self, items: Vec<Item>) -> Result<()> {
		if items.is_empty() || items.iter().any(|item| item.0.is_empty()) {
			return Err(ClipboardError::InvalidInput(
				"empty batch or clipboard item".into(),
			));
		}
		if items.len() > 1 && !self.capabilities().multiple_items() {
			return Err(ClipboardError::Unsupported(
				"backend only represents one item".into(),
			));
		}
		self.run(Operation::Update, move |w, r| w.write(items, r))
			.await
	}
	pub async fn clear(&self) -> Result<()> {
		self.run(Operation::Update, |w, r| w.driver.replace(vec![], r))
			.await
	}
	/// Register for subsequent changes. The subscription is ready when this call returns.
	pub async fn subscribe(&self) -> Result<Subscription> {
		self.run(Operation::Update, |w, _| {
			w.hub.subscribe(|p| w.driver.monitor(p))
		})
		.await
	}
}

#[cfg(doctest)]
#[doc = include_str!("../docs/migration-0.3-to-1.0.zh-CN.md")]
struct MigrationExamples;

#[cfg(test)]
mod contract_tests {
	use super::*;
	use futures_lite::future::block_on;
	use std::time::Duration;

	#[test]
	fn inspection_is_lazy_and_mid_read_revision_changes_invalidate_all_slots() {
		use std::{cell::Cell, rc::Rc};
		struct Source {
			generation: Cell<u64>,
			reads: Rc<Cell<usize>>,
		}
		impl Driver for Source {
			fn revision(&self, _: &Request<'_>) -> Result<u64> {
				Ok(self.generation.get())
			}
			fn targets(&self, _: &Request<'_>) -> Result<Vec<Vec<Target>>> {
				let text = Target {
					id: 1,
					name: "text/plain".into(),
					portable: Some(Format::Text),
				};
				let html = Target {
					id: 2,
					name: "text/html".into(),
					portable: Some(Format::HtmlFragment),
				};
				Ok(vec![vec![text.clone(), text, html]])
			}
			fn read(
				&self,
				_: usize,
				_: &Target,
				_: &Format,
				_: usize,
				_: &Request<'_>,
			) -> Result<Option<Vec<u8>>> {
				self.reads.set(self.reads.get() + 1);
				if self.reads.get() == 2 {
					self.generation.set(2);
				}
				Ok(Some(b"read".to_vec()))
			}
			fn replace(&mut self, _: Vec<Vec<Payload>>, _: &Request<'_>) -> Result<()> {
				unreachable!()
			}
			fn monitor(&self, _: Publisher) -> Result<MonitorGuard> {
				unreachable!()
			}
		}
		let reads = Rc::new(Cell::new(0));
		let worker = Worker {
			driver: Box::new(Source {
				generation: Cell::new(1),
				reads: reads.clone(),
			}),
			caps: Capabilities {
				backend: Backend::Wayland,
				session: 1,
				watch: WatchSupport::Events,
			},
			limit: 64,
			hub: Hub::default(),
		};
		let request = Request {
			deadline: Instant::now() + Duration::from_secs(5),
			cancelled: &|| false,
		};
		let offer = worker.inspect(&request).unwrap();
		assert_eq!(reads.get(), 0);
		assert_eq!(offer.items()[0].formats().len(), 4);
		assert!(matches!(
			worker.read_item(&offer, 0, &[Format::Text, Format::HtmlFragment], &request),
			Err(ClipboardError::Changed(_))
		));
		assert_eq!(reads.get(), 2);
	}

	#[test]
	fn options_and_session_type_contract() {
		fn shared<T: Clone + Send + Sync>() {}
		fn send<T: Send>(_: T) {}
		shared::<Clipboard>();
		shared::<blocking::Clipboard>();
		shared::<CancelHandle>();
		fn stream<T: Send + Unpin + futures_lite::Stream<Item = Result<Change>>>() {}
		fn iterator<T: Send + Iterator<Item = Result<Change>>>() {}
		fn error<T: std::error::Error + Send + Sync + 'static>() {}
		stream::<Subscription>();
		iterator::<blocking::Subscription>();
		error::<ClipboardError>();
		fn operations(cb: &Clipboard, offer: &Offer) {
			send(Clipboard::open());
			send(cb.read_item(offer, 0, &[Format::Text]));
			send(cb.read_preferred(&[Format::Text]));
			send(cb.inspect());
			send(cb.read_text());
			send(cb.read_files());
			send(cb.write_files(vec![]));
			send(cb.write_items(vec![]));
			send(cb.write_text("text"));
			send(cb.clear());
			send(cb.subscribe());
		}
		let _ = operations;
		let o = Options::new();
		assert_eq!(o.timeout, Duration::from_secs(5));
		assert_eq!(o.max_bytes, 64 << 20);
		assert_eq!(o.poll_interval, Duration::from_millis(500));
		for invalid in [
			o.clone().max_bytes(0),
			o.clone().timeout(Duration::ZERO),
			o.poll_interval(Duration::ZERO),
		] {
			assert!(matches!(
				block_on(invalid.open()),
				Err(ClipboardError::InvalidInput(_))
			));
		}
		#[cfg(all(target_os = "linux", not(any(feature = "wayland", feature = "x11"))))]
		assert!(matches!(
			block_on(Clipboard::open()),
			Err(ClipboardError::Unsupported(_))
		));
	}

	#[test]
	#[cfg(any(
		windows,
		target_os = "macos",
		all(target_os = "linux", any(feature = "wayland", feature = "x11"))
	))]
	#[ignore = "requires a dedicated clipboard"]
	fn cancelled_and_expired_queued_writes_preserve_contents() {
		use std::sync::mpsc;
		let mut cb = block_on(Clipboard::open()).unwrap();
		block_on(cb.write_text("original")).unwrap();
		Arc::get_mut(&mut cb.0).unwrap().timeout = Duration::from_millis(100);
		let (release, gate) = mpsc::channel();
		cb.0.tx
			.send_blocking(Box::new(move |_| {
				gate.recv_timeout(Duration::from_secs(5)).unwrap();
			}))
			.unwrap();
		let mut abandoned = Box::pin(cb.write_text("cancelled"));
		assert!(block_on(futures_lite::future::poll_once(abandoned.as_mut())).is_none());
		drop(abandoned);
		assert!(matches!(
			block_on(cb.write_text("expired")),
			Err(ClipboardError::Timeout(_))
		));
		release.send(()).unwrap();
		Arc::get_mut(&mut cb.0).unwrap().timeout = Duration::from_secs(5);
		assert_eq!(
			block_on(cb.read_text()).unwrap().as_deref(),
			Some("original")
		);
	}
}
