// One synchronous payload request at a time in a disposable process.
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
mod protocol;

struct Request {
	revision: u64,
	target: u64,
	limit: u64,
	name: Vec<u8>,
}

impl Request {
	fn read_from(input: &mut impl BufRead) -> io::Result<Option<Self>> {
		if input.fill_buf()?.is_empty() {
			return Ok(None);
		}
		let mut header = [0; 32];
		input.read_exact(&mut header)?;
		let fields: [[u8; 8]; 4] = header.as_chunks::<8>().0.try_into().unwrap();
		let [revision, target, limit, len] = fields.map(u64::from_le_bytes);
		let len = u16::try_from(len).map_err(|_| {
			io::Error::new(io::ErrorKind::InvalidData, "clipboard format name too long")
		})?;
		let mut name = vec![0; usize::from(len)];
		input.read_exact(&mut name)?;
		Ok(Some(Self {
			revision,
			target,
			limit,
			name,
		}))
	}
}

fn respond(output: &mut impl Write, status: u64, size: u64, data: &[u8]) -> io::Result<()> {
	debug_assert!(status <= protocol::NATIVE_ERROR);
	output.write_all([status.to_le_bytes(), size.to_le_bytes()].as_flattened())?;
	output.write_all(data)?;
	output.flush()
}

fn main() -> io::Result<()> {
	let pid = std::env::args()
		.nth(1)
		.and_then(|arg| arg.parse::<u32>().ok())
		.filter(|pid| *pid > 0)
		.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent process ID"))?;
	platform::watch_parent(pid)?;
	let mut input = BufReader::new(io::stdin().lock());
	let mut output = BufWriter::new(io::stdout().lock());
	while let Some(request) = Request::read_from(&mut input)? {
		platform::read(&request, &mut output)?;
	}
	Ok(())
}
