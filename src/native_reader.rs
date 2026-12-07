//! Contain uninterruptible foreign pasteboard callbacks in one lazily started
//! child per application. Session workers and native write handles stay in the
//! host. EOF or parent exit also terminates the child.
use crate::*;

#[path = "../reader/protocol.rs"]
mod protocol;
use parking_lot::{FairMutex, FairMutexGuard, Mutex};
use std::{
	fs,
	io::{self, Read, Write},
	path::PathBuf,
	process::{Child, ChildStdin, ChildStdout, Command, Stdio},
	sync::{mpsc, Weak},
	thread,
	time::Duration,
};
use tempfile::TempDir;

#[cfg(windows)]
const IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/clipboard-rs-reader.exe"));
#[cfg(target_os = "macos")]
const IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/clipboard-rs-reader"));

pub(super) fn acquire<'a, T>(
	lock: &'a FairMutex<T>,
	r: &Request<'_>,
) -> Result<FairMutexGuard<'a, T>> {
	loop {
		r.check()?;
		let wait = r
			.deadline
			.saturating_duration_since(Instant::now())
			.min(Duration::from_millis(10));
		if let Some(guard) = lock.try_lock_for(wait) {
			r.check()?;
			return Ok(guard);
		}
	}
}

fn context(e: io::Error) -> ErrorContext {
	#[cfg(windows)]
	let backend = Backend::Windows;
	#[cfg(target_os = "macos")]
	let backend = Backend::MacOs;
	ErrorContext::native(backend, e.raw_os_error().map(i64::from), e)
}

fn unavailable(e: io::Error) -> ClipboardError {
	ClipboardError::Unavailable(context(e))
}

struct Image {
	path: PathBuf,
	_directory: Option<TempDir>,
}
impl Image {
	fn prepare() -> io::Result<Self> {
		// An application may ship its signed build product inside its bundle.
		if let Some(relative) = option_env!("CLIPBOARD_RS_READER_PATH") {
			let exe = std::env::current_exe()?;
			let path = exe
				.parent()
				.ok_or_else(|| io::Error::other("missing executable directory"))?
				.join(relative);
			return Ok(Self {
				path,
				_directory: None,
			});
		}
		let mut builder = tempfile::Builder::new();
		builder.prefix("clipboard-rs-reader-");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			builder.permissions(fs::Permissions::from_mode(0o700));
		}
		let dir = builder.tempdir()?;
		let path = dir.path().join(if cfg!(windows) {
			"reader.exe"
		} else {
			"reader"
		});
		let mut options = fs::OpenOptions::new();
		options.create_new(true).write(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o700);
		}
		options.open(&path)?.write_all(IMAGE)?;
		Ok(Self {
			path,
			_directory: Some(dir),
		})
	}
}

struct Job {
	revision: u64,
	target: u64,
	name: String,
	limit: usize,
	reply: mpsc::SyncSender<io::Result<Result<Option<Vec<u8>>>>>,
}

fn exchange(
	input: &mut ChildStdin,
	output: &mut ChildStdout,
	job: &Job,
) -> io::Result<Result<Option<Vec<u8>>>> {
	let fields = [
		job.revision,
		job.target,
		job.limit as u64,
		job.name.len() as u64,
	];
	input.write_all(fields.map(u64::to_le_bytes).as_flattened())?;
	input.write_all(job.name.as_bytes())?;
	let mut header = [0; 16];
	output.read_exact(&mut header)?;
	let status = u64::from_le_bytes(header[..8].try_into().unwrap());
	let n = u64::from_le_bytes(header[8..].try_into().unwrap());
	Ok(match status {
		protocol::DATA if n <= job.limit as u64 => {
			let mut data = vec![0; n as usize];
			output.read_exact(&mut data)?;
			Ok(Some(data))
		}
		protocol::MISSING => Ok(None),
		protocol::CHANGED => Err(ClipboardError::Changed("clipboard revision changed".into())),
		protocol::TOO_LARGE => Err(too_large()),
		protocol::INVALID => Err(ClipboardError::InvalidData(
			"invalid clipboard memory handle".into(),
		)),
		protocol::NATIVE_ERROR => Err(ClipboardError::Backend(context(
			io::Error::from_raw_os_error(n as i32),
		))),
		_ => {
			return Err(io::Error::new(
				io::ErrorKind::InvalidData,
				"invalid clipboard reader response",
			))
		}
	})
}

struct Process {
	child: Child,
	jobs: Option<mpsc::Sender<Job>>,
	io: Option<thread::JoinHandle<()>>,
}
impl Process {
	fn start(image: &Image) -> io::Result<Self> {
		let mut command = Command::new(&image.path);
		#[cfg(windows)]
		{
			use std::os::windows::process::CommandExt;
			command.creation_flags(0x08000000); // CREATE_NO_WINDOW
		}
		let mut child = command
			.arg(std::process::id().to_string())
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.spawn()?;
		let mut input = child.stdin.take().unwrap();
		let mut output = child.stdout.take().unwrap();
		let (tx, rx) = mpsc::channel::<Job>();
		let mut proc = Self {
			child,
			jobs: Some(tx),
			io: None,
		};
		proc.io = Some(
			thread::Builder::new()
				.name("clipboard-reader-ipc".into())
				.spawn(move || {
					for job in rx {
						let result = exchange(&mut input, &mut output, &job);
						let failed = result.is_err();
						let _ = job.reply.send(result);
						if failed {
							break;
						}
					}
				})?,
		);
		Ok(proc)
	}
}
impl Drop for Process {
	fn drop(&mut self) {
		self.jobs.take();
		let _ = self.child.kill();
		let _ = self.child.wait();
		if let Some(io) = self.io.take() {
			let _ = io.join();
		}
	}
}

#[derive(Default)]
struct State {
	process: Option<Process>,
	image: Option<Image>,
}
#[derive(Default)]
pub(super) struct NativeReader(FairMutex<State>);
impl NativeReader {
	pub fn shared() -> Arc<Self> {
		static CURRENT: Mutex<Weak<NativeReader>> = Mutex::new(Weak::new());
		let mut current = CURRENT.lock();
		if let Some(reader) = current.upgrade() {
			return reader;
		}
		let reader = Arc::new(Self::default());
		*current = Arc::downgrade(&reader);
		reader
	}
	pub fn read(
		&self,
		revision: u64,
		target: u64,
		name: &str,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		let mut state = acquire(&self.0, r)?;
		if state.process.is_none() {
			if state.image.is_none() {
				state.image = Some(Image::prepare().map_err(unavailable)?);
			}
			state.process =
				Some(Process::start(state.image.as_ref().unwrap()).map_err(unavailable)?);
		}
		let (reply, rx) = mpsc::sync_channel(1);
		let job = Job {
			revision,
			target,
			name: name.into(),
			limit,
			reply,
		};
		let tx = state.process.as_ref().unwrap().jobs.as_ref().unwrap();
		let result = (|| {
			tx.send(job).map_err(|_| closed())?;
			loop {
				r.check()?;
				let wait = r
					.deadline
					.saturating_duration_since(Instant::now())
					.min(Duration::from_millis(10));
				match rx.recv_timeout(wait) {
					Ok(answer) => return answer.map_err(unavailable),
					Err(mpsc::RecvTimeoutError::Disconnected) => return Err(closed()),
					Err(mpsc::RecvTimeoutError::Timeout) => {}
				}
			}
		})();
		if result.is_err() {
			// Reap before releasing arbitration. A late response cannot reach the
			// next request and the OS releases this reader's open clipboard.
			state.process.take();
		}
		result?
	}
}
