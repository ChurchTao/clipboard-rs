use super::*;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::{
	collections::{HashMap, HashSet},
	io::{Read, Write},
	os::unix::net::UnixStream,
	sync::mpsc,
	thread,
	time::Duration,
};
use x11rb::{
	connection::{Connection, RequestConnection},
	protocol::{
		xfixes,
		xproto::{
			Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux, EventMask,
			PropMode, Property, SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
			SELECTION_NOTIFY_EVENT,
		},
		Event,
	},
	rust_connection::RustConnection,
	wrapper::ConnectionExt as _,
	CURRENT_TIME, NONE,
};

x11rb::atom_manager! { Atoms: AtomCookies { CLIPBOARD, TARGETS, INCR, PROPERTY, UTF8_STRING, HTML: b"text/html", RTF: b"text/rtf", PNG: b"image/png", FILES: b"text/uri-list", BMP: b"image/bmp", } }

fn error(e: impl std::error::Error + Send + Sync + 'static) -> ClipboardError {
	ClipboardError::Backend(ErrorContext::native(Backend::X11, None, e))
}
trait XResult<T> {
	fn x(self) -> Result<T>;
}
impl<T, E: std::error::Error + Send + Sync + 'static> XResult<T> for std::result::Result<T, E> {
	fn x(self) -> Result<T> {
		self.map_err(error)
	}
}
fn connect_x() -> Result<(RustConnection, usize)> {
	x11rb::connect(None)
		.map_err(|e| ClipboardError::Unavailable(ErrorContext::native(Backend::X11, None, e)))
}
fn window(conn: &RustConnection, root: Window) -> Result<Window> {
	let w = conn.generate_id().x()?;
	conn.create_window(
		0,
		w,
		root,
		0,
		0,
		1,
		1,
		0,
		WindowClass::INPUT_OUTPUT,
		0,
		&CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
	)
	.x()?
	.check()
	.x()?;
	Ok(w)
}
// The peer socket wakes an idle event loop as soon as the owner/monitor guard drops.
// Distinguish a native fd wakeup from a local command/stop notification.
fn control_ready(
	conn: &RustConnection,
	control: &UnixStream,
	wait: Option<Duration>,
) -> Result<bool> {
	let mut fds = [
		PollFd::new(control, PollFlags::IN),
		PollFd::new(conn.stream(), PollFlags::IN),
	];
	let timeout = wait.and_then(|d| Timespec::try_from(d).ok());
	match poll(&mut fds, timeout.as_ref()) {
		Ok(_) => Ok(!fds[0].revents().is_empty()),
		Err(rustix::io::Errno::INTR) => Ok(false),
		Err(e) => Err(error(e)),
	}
}
type Contents = Vec<(Atom, Arc<Vec<u8>>)>;
struct Replace {
	data: Contents,
	reply: mpsc::Sender<Result<()>>,
}
struct Transfer {
	target: Atom,
	data: Arc<Vec<u8>>,
	offset: usize,
	expires: Instant,
}
struct Owner {
	conn: RustConnection,
	atoms: Atoms,
	window: Window,
	selection: Atom,
	contents: Contents,
	transfers: HashMap<(Window, Atom), Transfer>,
	subscribed: HashSet<Window>,
	chunk: usize,
	timeout: Duration,
}
impl Owner {
	fn publish_to(&mut self, e: &SelectionRequestEvent, p: Atom) -> Result<bool> {
		if e.selection != self.selection {
			return Ok(false);
		}
		let data = &self.contents;
		if e.target == self.atoms.TARGETS {
			let mut targets = vec![self.atoms.TARGETS];
			targets.extend(data.iter().map(|(a, _)| *a));
			self.conn
				.change_property32(PropMode::REPLACE, e.requestor, p, AtomEnum::ATOM, &targets)
				.x()?
				.check()
				.x()?;
		} else if let Some((_, bytes)) = data.iter().find(|(a, _)| *a == e.target) {
			if bytes.len() <= self.chunk {
				self.conn
					.change_property8(PropMode::REPLACE, e.requestor, p, e.target, bytes)
					.x()?
					.check()
					.x()?;
			} else {
				let len = u32::try_from(bytes.len()).map_err(|_| too_large())?;
				if !self.subscribed.contains(&e.requestor) {
					self.conn
						.change_window_attributes(
							e.requestor,
							&ChangeWindowAttributesAux::new().event_mask(
								EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY,
							),
						)
						.x()?
						.check()
						.x()?;
					self.subscribed.insert(e.requestor);
				}
				self.conn
					.change_property32(PropMode::REPLACE, e.requestor, p, self.atoms.INCR, &[len])
					.x()?
					.check()
					.x()?;
				self.transfers.insert(
					(e.requestor, p),
					Transfer {
						target: e.target,
						data: bytes.clone(),
						offset: 0,
						expires: Instant::now() + self.timeout,
					},
				);
			}
		} else {
			return Ok(false);
		}
		Ok(true)
	}
	fn event(&mut self, event: Option<Event>) -> Result<Option<Duration>> {
		self.transfers.retain(|_, t| t.expires > Instant::now());
		match event {
			Some(Event::SelectionRequest(e)) => {
				let property = if e.property == NONE {
					e.target
				} else {
					e.property
				};
				let ok = self.publish_to(&e, property).unwrap_or(false);
				let notify = SelectionNotifyEvent {
					response_type: SELECTION_NOTIFY_EVENT,
					sequence: 0,
					time: e.time,
					requestor: e.requestor,
					selection: e.selection,
					target: e.target,
					property: if ok { property } else { NONE },
				};
				self.conn
					.send_event(false, e.requestor, EventMask::NO_EVENT, notify)
					.x()?;
				self.conn.flush().x()?;
			}
			Some(Event::PropertyNotify(e)) if e.state == Property::DELETE => {
				let key = (e.window, e.atom);
				if let Some(t) = self.transfers.get_mut(&key) {
					let end = t.data.len().min(t.offset + self.chunk);
					let done = end == t.offset;
					let result = self
						.conn
						.change_property8(
							PropMode::REPLACE,
							e.window,
							e.atom,
							t.target,
							&t.data[t.offset..end],
						)
						.x()?
						.check();
					t.offset = end;
					t.expires = Instant::now() + self.timeout;
					if done || result.is_err() {
						self.transfers.remove(&key);
					}
				}
			}
			Some(Event::DestroyNotify(e)) => {
				self.transfers.retain(|(w, _), _| *w != e.window);
				self.subscribed.remove(&e.window);
			}
			Some(Event::SelectionClear(_)) => {
				let current_owner = self
					.conn
					.get_selection_owner(self.selection)
					.x()?
					.reply()
					.x()?
					.owner;
				if current_owner != self.window {
					self.contents.clear()
				}
			}
			_ => (),
		}
		// Once all INCR transfers to a requestor finish, stop watching that
		// window's property changes even if the other application stays open.
		self.subscribed.retain(|window| {
			if self.transfers.keys().any(|(w, _)| w == window) {
				return true;
			}
			if let Ok(cookie) = self.conn.change_window_attributes(
				*window,
				&ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
			) {
				let _ = cookie.check();
			}
			false
		});
		Ok(self
			.transfers
			.values()
			.map(|t| t.expires.saturating_duration_since(Instant::now()))
			.min())
	}
}
pub(super) struct X11 {
	reader: RustConnection,
	root: Window,
	selection: Atom,
	atoms: Atoms,
	commands: mpsc::Sender<Replace>,
	control: UnixStream,
	fixes: bool,
}
impl X11 {
	pub fn open(options: &Options) -> Result<Self> {
		let (reader, screen) = connect_x()?;
		let root = reader.setup().roots[screen].root;
		let atoms = Atoms::new(&reader).x()?.reply().x()?;
		let selection = match options.selection {
			Selection::Clipboard => atoms.CLIPBOARD,
			Selection::Primary => AtomEnum::PRIMARY.into(),
		};
		let (conn, _) = connect_x()?;
		let owner = window(&conn, root)?;
		let chunk = conn
			.maximum_request_bytes()
			.saturating_sub(64)
			.clamp(1, 64 * 1024);
		let mut server = Owner {
			conn,
			atoms,
			window: owner,
			selection,
			contents: Vec::new(),
			transfers: HashMap::new(),
			subscribed: HashSet::new(),
			chunk,
			timeout: options.timeout,
		};
		let (stop, end) = UnixStream::pair().x()?;
		let (commands, jobs) = mpsc::channel();
		// Only this thread consumes events on the owner's connection.
		thread::Builder::new()
			.name("clipboard-x11-owner".into())
			.spawn(move || run_owner(&mut server, end, jobs))
			.x()?;
		let fixes = xfixes::query_version(&reader, 5, 0)
			.ok()
			.and_then(|c| c.reply().ok())
			.is_some();
		Ok(Self {
			reader,
			root,
			selection,
			atoms,
			commands,
			control: stop,
			fixes,
		})
	}
	pub fn watch_support(&self) -> WatchSupport {
		if self.fixes {
			WatchSupport::Events
		} else {
			WatchSupport::Unavailable
		}
	}
	fn receive(&self, target: Atom, limit: usize, r: &Request<'_>) -> Result<Option<Vec<u8>>> {
		let win = window(&self.reader, self.root)?;
		let result = self.convert(win, target, limit, r);
		// A fresh requestor prevents late INCR/SelectionNotify events satisfying the next read.
		self.reader.destroy_window(win).x()?;
		self.reader.flush().x()?;
		result
	}
	fn convert(
		&self,
		w: Window,
		target: Atom,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		let conn = &self.reader;
		let p = self.atoms.PROPERTY;
		conn.convert_selection(w, self.selection, target, p, CURRENT_TIME)
			.x()?;
		conn.flush().x()?;
		let mut incr = false;
		let mut out = Vec::new();
		loop {
			r.check()?;
			match conn.poll_for_event().x()? {
				None => {
					let mut fds = [PollFd::new(conn.stream(), PollFlags::IN)];
					let timeout = Timespec::try_from(
						r.deadline
							.saturating_duration_since(Instant::now())
							.min(Duration::from_millis(50)),
					)
					.unwrap();
					if let Err(e) = poll(&mut fds, Some(&timeout)) {
						if e != rustix::io::Errno::INTR {
							return Err(error(e));
						}
					}
					continue;
				}
				Some(Event::SelectionNotify(e))
					if e.requestor == w && e.target == target && e.selection == self.selection =>
				{
					if e.property == NONE {
						return Ok(None);
					}
					if e.property != p {
						continue;
					}
				}
				Some(Event::PropertyNotify(e))
					if incr && e.window == w && e.atom == p && e.state == Property::NEW_VALUE => {}
				_ => continue,
			}
			let remaining = limit - out.len();
			let units = u32::try_from(remaining.div_ceil(4).max(1)).unwrap_or(u32::MAX);
			let reply = conn
				.get_property(true, w, p, AtomEnum::ANY, 0, units)
				.x()?
				.reply()
				.x()?;
			if !incr && reply.type_ == self.atoms.INCR {
				incr = true;
				continue;
			}
			if reply.bytes_after != 0 || reply.value.len() > remaining {
				return Err(too_large());
			}
			let want = if target == self.atoms.TARGETS {
				AtomEnum::ATOM.into()
			} else {
				target
			};
			if reply.type_ != want
				|| reply.format != if target == self.atoms.TARGETS { 32 } else { 8 }
			{
				return Err(ClipboardError::InvalidData(
					"unexpected selection property type".into(),
				));
			}
			if incr && reply.value.is_empty() {
				return Ok(Some(out));
			}
			out.extend(reply.value);
			if !incr {
				return Ok(Some(out));
			}
		}
	}
	fn atom(&self, f: &Format) -> Result<Atom> {
		Ok(match f {
			Format::Text => self.atoms.UTF8_STRING,
			Format::HtmlFragment => self.atoms.HTML,
			Format::Rtf => self.atoms.RTF,
			Format::Png => self.atoms.PNG,
			Format::Files => self.atoms.FILES,
			#[cfg(feature = "image")]
			Format::Rgba8 => self.atoms.BMP,
			Format::Native(n) => match n.id {
				Some(id) => id,
				None => {
					self.reader
						.intern_atom(false, n.name.as_bytes())
						.x()?
						.reply()
						.x()?
						.atom
				}
			},
		})
	}
}

fn run_owner(
	server: &mut Owner,
	mut control: UnixStream,
	jobs: mpsc::Receiver<Replace>,
) -> Result<()> {
	loop {
		let event = server.conn.poll_for_event().x()?;
		let queued = event.is_some();
		let wait = server.event(event)?;
		if control_ready(
			&server.conn,
			&control,
			if queued { Some(Duration::ZERO) } else { wait },
		)? {
			if control.read(&mut [0]).x()? == 0 {
				return Ok(());
			}
			let Ok(Replace { data, reply }) = jobs.recv() else {
				return Ok(());
			};
			let owner = if data.is_empty() { NONE } else { server.window };
			// X delivers requests to the client claiming ownership. The same
			// connection must claim the selection and dispatch SelectionRequest.
			let result = (|| {
				server
					.conn
					.set_selection_owner(owner, server.selection, CURRENT_TIME)
					.x()?
					.check()
					.x()?;
				let current_owner = server
					.conn
					.get_selection_owner(server.selection)
					.x()?
					.reply()
					.x()?
					.owner;
				if current_owner != owner {
					return Err(ClipboardError::Changed(
						"selection replaced during write".into(),
					));
				}
				server.contents = data;
				Ok(())
			})();
			let _ = reply.send(result);
		}
	}
}
impl Driver for X11 {
	fn revision(&self, _: &Request<'_>) -> Result<u64> {
		Ok(self
			.reader
			.get_selection_owner(self.selection)
			.x()?
			.reply()
			.x()?
			.owner
			.into())
	}
	fn targets(&self, r: &Request<'_>) -> Result<Vec<Vec<Target>>> {
		if self.revision(r)? == 0 {
			return Ok(vec![]);
		}
		let Some(list) = self.receive(self.atoms.TARGETS, 1 << 20, r)? else {
			return Ok(vec![]);
		};
		let (atoms, remainder) = list.as_chunks::<4>();
		if !remainder.is_empty() {
			return Err(ClipboardError::InvalidData("invalid TARGETS".into()));
		}
		let mut result = Vec::new();
		for &bytes in atoms {
			let id = u32::from_ne_bytes(bytes);
			if id == self.atoms.TARGETS {
				continue;
			}
			let name =
				String::from_utf8_lossy(&self.reader.get_atom_name(id).x()?.reply().x()?.name)
					.into_owned();
			let portable = match name.as_str() {
				"UTF8_STRING"
				| "text/plain;charset=utf-8"
				| "text/plain;charset=UTF-8"
				| "text/plain" => Some(Format::Text),
				"text/html" => Some(Format::HtmlFragment),
				"text/rtf" => Some(Format::Rtf),
				"image/png" => Some(Format::Png),
				"text/uri-list" => Some(Format::Files),
				#[cfg(feature = "image")]
				"image/bmp" | "image/x-bmp" => Some(Format::Rgba8),
				"TIMESTAMP" | "MULTIPLE" | "SAVE_TARGETS" | "INCR" => continue,
				_ => None,
			};
			result.push(Target { id, name, portable });
		}
		Ok(if result.is_empty() {
			vec![]
		} else {
			vec![result]
		})
	}
	fn read(
		&self,
		_: usize,
		t: &Target,
		_: &Format,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		self.receive(t.id, limit, r)
	}
	fn replace(&mut self, mut items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		let values = items.pop().unwrap_or_default();
		let mut data = Contents::new();
		for payload in values {
			let atom = self.atom(&payload.format)?;
			if atom == self.atoms.TARGETS || atom == self.atoms.INCR {
				return Err(ClipboardError::InvalidInput(
					"reserved selection target".into(),
				));
			}
			if let Some((_, old)) = data.iter().find(|(id, _)| *id == atom) {
				if old.as_ref() != &payload.bytes {
					return Err(ClipboardError::InvalidInput(
						"conflicting native representations".into(),
					));
				}
			} else {
				data.push((atom, Arc::new(payload.bytes)))
			}
		}
		r.check()?;
		let (reply, result) = mpsc::channel();
		self.commands
			.send(Replace { data, reply })
			.map_err(|_| closed())?;
		self.control.write_all(&[1]).x()?;
		result.recv().map_err(|_| closed())?
	}
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard> {
		if !self.fixes {
			return Err(ClipboardError::Unsupported("XFixes unavailable".into()));
		}
		let (conn, screen) = connect_x()?;
		xfixes::query_version(&conn, 5, 0).x()?.reply().x()?;
		xfixes::select_selection_input(
			&conn,
			conn.setup().roots[screen].root,
			self.selection,
			xfixes::SelectionEventMask::SET_SELECTION_OWNER
				| xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
				| xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
		)
		.x()?
		.check()
		.x()?;
		let (stop, end) = UnixStream::pair().x()?;
		thread::Builder::new()
			.name("clipboard-x11-watch".into())
			.spawn(move || {
				let result = (|| loop {
					let event = conn.poll_for_event().x()?;
					let queued = event.is_some();
					if matches!(event, Some(Event::XfixesSelectionNotify(_))) {
						publisher.notify()
					}
					if control_ready(&conn, &end, queued.then_some(Duration::ZERO))? {
						return Ok(());
					}
				})();
				if let Err(e) = result {
					publisher.failed(e)
				}
			})
			.x()?;
		Ok(Box::new(stop))
	}
}
