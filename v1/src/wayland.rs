mod protocol;
use crate::*;
use protocol::{Device, ReadOffer};
use rustix::{
	event::{poll, PollFd, PollFlags, Timespec},
	fs::{fcntl_getfl, fcntl_setfl, OFlags},
	io::Errno,
};
use std::{
	collections::{BTreeMap, HashMap},
	io::{self, Read, Write},
	os::{
		fd::{AsFd, BorrowedFd, OwnedFd},
		unix::net::UnixStream,
	},
	path::PathBuf,
	sync::{mpsc, Weak},
	time::Duration,
};
use wayland_client::{
	backend::ObjectId,
	protocol::{
		wl_callback,
		wl_registry::{self, WlRegistry},
		wl_seat::{self, WlSeat},
	},
	Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
type Data = BTreeMap<String, Arc<Vec<u8>>>;
type Command = Box<dyn FnOnce(&mut Reactor) + Send>;

fn unavailable(e: impl std::error::Error + Send + Sync + 'static) -> ClipboardError {
	ClipboardError::Unavailable(ErrorContext::native(Backend::Wayland, None, e))
}
fn connect() -> Result<Connection> {
	if std::env::var_os("WAYLAND_SOCKET").is_some() {
		return Connection::connect_to_env().map_err(unavailable);
	}
	let display =
		PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into()));
	let path = if display.is_absolute() {
		display
	} else {
		PathBuf::from(
			std::env::var_os("XDG_RUNTIME_DIR")
				.ok_or_else(|| ClipboardError::Unavailable("missing XDG_RUNTIME_DIR".into()))?,
		)
		.join(display)
	};
	let stream = UnixStream::connect(path).map_err(|e| {
		if e.kind() == io::ErrorKind::PermissionDenied {
			ClipboardError::PermissionDenied(ErrorContext::native(
				Backend::Wayland,
				e.raw_os_error().map(i64::from),
				e,
			))
		} else {
			unavailable(e)
		}
	})?;
	Connection::from_socket(stream).map_err(unavailable)
}
fn nonblocking(fd: &impl AsFd) -> Result<()> {
	fcntl_setfl(fd, fcntl_getfl(fd).map_err(unavailable)? | OFlags::NONBLOCK).map_err(unavailable)
}
struct Transfer {
	fd: OwnedFd,
	data: Arc<Vec<u8>>,
	offset: usize,
	expires: Instant,
}
struct State {
	managers: HashMap<String, (u32, u32)>,
	seats: BTreeMap<u32, (WlSeat, Option<String>)>,
	bound_seat: Option<u32>,
	device: Option<Box<dyn Device>>,
	primary: bool,
	pending: HashMap<ObjectId, Vec<String>>,
	offer: Option<(Box<dyn ReadOffer>, Vec<String>)>,
	revision: u64,
	listener: Weak<Publisher>,
	finished: bool,
	transfers: Vec<Transfer>,
	timeout: Duration,
}
impl State {
	fn send(&mut self, fd: OwnedFd, data: Arc<Vec<u8>>) {
		if !data.is_empty() && self.transfers.len() < 32 && nonblocking(&fd).is_ok() {
			self.transfers.push(Transfer {
				fd,
				data,
				offset: 0,
				expires: Instant::now() + self.timeout,
			});
		}
	}
	fn write_ready(&mut self) {
		let now = Instant::now();
		self.transfers.retain_mut(|t| {
			if now >= t.expires {
				return false;
			}
			let end = t.data.len().min(t.offset.saturating_add(65536));
			match rustix::io::write(&t.fd, &t.data[t.offset..end]) {
				Ok(0) => false,
				Ok(n) => {
					t.offset += n;
					t.offset < t.data.len()
				}
				Err(Errno::AGAIN | Errno::INTR) => true,
				Err(_) => false,
			}
		});
	}
}
impl Dispatch<WlRegistry, ()> for State {
	fn event(
		s: &mut Self,
		reg: &WlRegistry,
		event: wl_registry::Event,
		_: &(),
		_: &Connection,
		qh: &QueueHandle<Self>,
	) {
		match event {
			wl_registry::Event::Global {
				name,
				interface,
				version,
			} if interface == "wl_seat" => {
				let seat = reg.bind::<WlSeat, _, _>(name, version.min(2), qh, name);
				s.seats.insert(name, (seat, None));
			}
			wl_registry::Event::Global {
				name,
				interface,
				version,
			} if matches!(
				interface.as_str(),
				"ext_data_control_manager_v1" | "zwlr_data_control_manager_v1"
			) =>
			{
				s.managers.insert(interface, (name, version));
			}
			wl_registry::Event::GlobalRemove { name } => {
				s.seats.remove(&name);
				if s.bound_seat == Some(name) {
					s.finished = true
				}
			}
			_ => (),
		}
	}
}
impl Dispatch<WlSeat, u32> for State {
	fn event(
		s: &mut Self,
		_: &WlSeat,
		event: wl_seat::Event,
		id: &u32,
		_: &Connection,
		_: &QueueHandle<Self>,
	) {
		if let wl_seat::Event::Name { name } = event {
			if let Some(seat) = s.seats.get_mut(id) {
				seat.1 = Some(name);
			}
		}
	}
}
impl Dispatch<wl_callback::WlCallback, Arc<AtomicBool>> for State {
	fn event(
		_: &mut Self,
		_: &wl_callback::WlCallback,
		_: wl_callback::Event,
		done: &Arc<AtomicBool>,
		_: &Connection,
		_: &QueueHandle<Self>,
	) {
		done.store(true, Ordering::Release)
	}
}
struct Reactor {
	conn: Connection,
	queue: EventQueue<State>,
	state: State,
}
impl Reactor {
	fn open(options: &Options) -> Result<Self> {
		let deadline = Instant::now() + options.timeout;
		let conn = connect()?;
		let queue = conn.new_event_queue();
		let qh = queue.handle();
		let reg = conn.display().get_registry(&qh, ());
		let state = State {
			managers: HashMap::new(),
			seats: BTreeMap::new(),
			bound_seat: None,
			device: None,
			primary: options.selection == Selection::Primary,
			pending: HashMap::new(),
			offer: None,
			revision: 0,
			listener: Weak::new(),
			finished: false,
			transfers: Vec::new(),
			timeout: options.timeout,
		};
		let mut reactor = Self { conn, queue, state };
		reactor.sync(deadline)?;
		reactor.sync(deadline)?; // wl_seat.name follows binding each registry global.
		let s = &mut reactor.state;
		let (&global, (seat, _)) = s
			.seats
			.iter()
			.find(|(_, (_, name))| options.seat.is_none() || options.seat.as_ref() == name.as_ref())
			.ok_or_else(|| {
				ClipboardError::Unavailable("requested Wayland seat is unavailable".into())
			})?;
		s.device = Some(protocol::bind(s, &reg, seat, &qh)?);
		s.bound_seat = Some(global);
		reactor.sync(deadline)?;
		if reactor.state.revision == 0 {
			return Err(ClipboardError::Unsupported(
				"selection is unavailable on this seat".into(),
			));
		}
		Ok(reactor)
	}
	fn dispatch(&mut self) -> Result<()> {
		self.queue
			.dispatch_pending(&mut self.state)
			.map_err(unavailable)?;
		if self.state.finished {
			return Err(ClipboardError::Unavailable(
				"Wayland seat or device was removed".into(),
			));
		}
		Ok(())
	}
	fn sync(&mut self, deadline: Instant) -> Result<()> {
		let done = Arc::new(AtomicBool::new(false));
		self.conn.display().sync(&self.queue.handle(), done.clone());
		loop {
			self.dispatch()?;
			if done.load(Ordering::Acquire) {
				return Ok(());
			}
			let remaining = deadline
				.checked_duration_since(Instant::now())
				.ok_or_else(timed_out)?;
			self.queue.flush().map_err(unavailable)?;
			let Some(guard) = self.queue.prepare_read() else {
				continue;
			};
			let mut fd = [PollFd::new(&self.conn, PollFlags::IN)];
			wait(&mut fd, Some(remaining))?;
			if !fd[0].revents().is_empty() {
				guard.read().map_err(unavailable)?;
			}
		}
	}
	fn run(&mut self, mut wake: UnixStream, rx: mpsc::Receiver<Command>) -> Result<()> {
		loop {
			self.dispatch()?;
			self.state.write_ready();
			self.queue.flush().map_err(unavailable)?;
			let Some(guard) = self.queue.prepare_read() else {
				continue;
			};
			let mut fds = vec![
				PollFd::new(&wake, PollFlags::IN),
				PollFd::new(&self.conn, PollFlags::IN),
			];
			fds.extend(
				self.state
					.transfers
					.iter()
					.map(|t| PollFd::new(&t.fd, PollFlags::OUT)),
			);
			let timeout = self
				.state
				.transfers
				.iter()
				.map(|t| t.expires.saturating_duration_since(Instant::now()))
				.min();
			wait(&mut fds, timeout)?;
			let command_ready = !fds[0].revents().is_empty();
			let events_ready = !fds[1].revents().is_empty();
			drop(fds);
			if events_ready {
				guard.read().map_err(unavailable)?;
			} else {
				drop(guard)
			}
			if command_ready {
				let mut byte = [0];
				if wake.read(&mut byte).map_err(unavailable)? == 0 {
					return Ok(());
				}
				if let Ok(command) = rx.try_recv() {
					command(self);
				}
			}
		}
	}
}
fn wait(fds: &mut [PollFd<'_>], timeout: Option<Duration>) -> Result<()> {
	let duration = timeout.and_then(|d| Timespec::try_from(d).ok());
	match poll(fds, duration.as_ref()) {
		Ok(_) | Err(Errno::INTR) => Ok(()),
		Err(e) => Err(unavailable(e)),
	}
}
pub(super) struct Wayland {
	tx: mpsc::Sender<Command>,
	wake: UnixStream,
	timeout: Duration,
}
impl Wayland {
	pub fn open(options: &Options) -> Result<Self> {
		let (wake, server) = UnixStream::pair().map_err(unavailable)?;
		let (tx, rx) = mpsc::channel();
		let (ready, result) = mpsc::channel();
		let options = options.clone();
		let timeout = options.timeout;
		std::thread::Builder::new()
			.name("clipboard-wayland".into())
			.spawn(move || {
				let mut reactor = match Reactor::open(&options) {
					Ok(r) => r,
					Err(e) => {
						let _ = ready.send(Err(e));
						return;
					}
				};
				if ready.send(Ok(())).is_ok() {
					if let Err(e) = reactor.run(server, rx) {
						if let Some(listener) = reactor.state.listener.upgrade() {
							listener.failed(e);
						}
					}
				}
			})
			.map_err(unavailable)?;
		result.recv_timeout(timeout).map_err(recv_error)??;
		Ok(Self { tx, wake, timeout })
	}
	fn call<T: Send + 'static>(
		&self,
		deadline: Instant,
		op: impl FnOnce(&mut Reactor) -> Result<T> + Send + 'static,
	) -> Result<T> {
		let (tx, rx) = mpsc::channel();
		self.tx
			.send(Box::new(move |reactor| {
				let result = if Instant::now() >= deadline {
					Err(timed_out())
				} else {
					op(reactor)
				};
				let _ = tx.send(result);
			}))
			.map_err(|_| closed())?;
		(&self.wake).write_all(&[1]).map_err(unavailable)?;
		rx.recv().map_err(|_| closed())?
	}
}
fn recv_error(e: mpsc::RecvTimeoutError) -> ClipboardError {
	match e {
		mpsc::RecvTimeoutError::Timeout => timed_out(),
		mpsc::RecvTimeoutError::Disconnected => closed(),
	}
}
fn portable(name: &str) -> Option<Format> {
	if name.eq_ignore_ascii_case("text/plain;charset=utf-8") {
		return Some(Format::Text);
	}
	match name {
		"text/plain" | "UTF8_STRING" => Some(Format::Text),
		"text/html" => Some(Format::HtmlFragment),
		"text/rtf" | "application/rtf" => Some(Format::Rtf),
		"image/png" => Some(Format::Png),
		"text/uri-list" => Some(Format::Files),
		#[cfg(feature = "image")]
		"image/bmp" | "image/x-bmp" => Some(Format::Rgba8),
		_ => None,
	}
}
impl Driver for Wayland {
	fn revision(&self, r: &Request<'_>) -> Result<u64> {
		let deadline = r.deadline;
		self.call(deadline, move |a| {
			a.sync(deadline)?;
			Ok(a.state.revision)
		})
	}
	fn targets(&self, r: &Request<'_>) -> Result<Vec<Vec<Target>>> {
		self.call(r.deadline, |a| {
			Ok(a.state
				.offer
				.iter()
				.map(|(_, types)| {
					types
						.iter()
						.map(|name| Target {
							id: 0,
							name: name.clone(),
							portable: portable(name),
						})
						.collect()
				})
				.collect())
		})
	}
	fn read(
		&self,
		_: usize,
		target: &Target,
		_: &Format,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		let (mut input, output) = io::pipe().map_err(unavailable)?;
		let mime = target.name.clone();
		let available = self.call(r.deadline, move |a| {
			let Some((offer, types)) = &a.state.offer else {
				return Ok(false);
			};
			if !types.contains(&mime) {
				return Ok(false);
			}
			offer.receive(mime, output.as_fd());
			a.queue.flush().map_err(unavailable)?;
			Ok(true)
		})?;
		if !available {
			return Ok(None);
		}
		nonblocking(&input)?;
		let mut data = Vec::new();
		let mut buf = [0u8; 16384];
		loop {
			r.check()?;
			match input.read(&mut buf) {
				Ok(0) => return Ok(Some(data)),
				Ok(n) => {
					if n > limit - data.len() {
						return Err(too_large());
					}
					data.extend_from_slice(&buf[..n]);
				}
				Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
					let mut fd = [PollFd::new(&input, PollFlags::IN)];
					wait(
						&mut fd,
						Some(
							Duration::from_millis(20)
								.min(r.deadline.saturating_duration_since(Instant::now())),
						),
					)?;
				}
				Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
				Err(e) => return Err(unavailable(e)),
			}
		}
	}
	fn replace(&mut self, items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		let mut data = Data::new();
		for p in items.into_iter().flatten() {
			let name = match &p.format {
				Format::Text => "text/plain;charset=utf-8",
				Format::HtmlFragment => "text/html",
				Format::Rtf => "text/rtf",
				Format::Png => "image/png",
				Format::Files => "text/uri-list",
				#[cfg(feature = "image")]
				Format::Rgba8 => "image/bmp",
				Format::Native(n) => &n.name,
			};
			// Wayland messages have a 16-bit total wire size; libwayland's socket
			// buffer accepts at most 4096 bytes including header and padding.
			if name.len() > 4083 {
				return Err(ClipboardError::InvalidInput(
					"Wayland MIME name is too long".into(),
				));
			}
			if let Some(previous) = data.insert(name.to_owned(), Arc::new(p.bytes)) {
				if previous != data[name] {
					return Err(ClipboardError::InvalidInput(
						"conflicting MIME representations".into(),
					));
				}
			}
		}
		r.check()?;
		let deadline = r.deadline;
		self.call(deadline, move |a| {
			a.state
				.device
				.as_ref()
				.unwrap()
				.replace(data, a.state.primary, &a.queue.handle());
			a.sync(deadline).map_err(|e| ClipboardError::PartialWrite {
				committed: vec![],
				cause: Box::new(e),
			})
		})
	}
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard> {
		let publisher = Arc::new(publisher);
		let listener = Arc::downgrade(&publisher);
		let deadline = Instant::now() + self.timeout;
		self.call(deadline, move |a| {
			a.sync(deadline)?;
			a.state.listener = listener;
			Ok(())
		})?;
		Ok(Box::new(publisher))
	}
}
