//! Private CI probe. The supervising script supplies an isolated clipboard and watchdog.
use clipboard_rs::{blocking::Clipboard, Backend, ClipboardError, Format, Options, Result};
use std::{
	env, fs,
	io::{self, BufWriter, Write},
	time::{Duration, Instant},
};

fn wait_for_controller() {
	let mut line = String::new();
	assert!(io::stdin().read_line(&mut line).unwrap() > 0);
}

fn stalled_reader(backend: Backend) -> Result<()> {
	let cb = Options::new()
		.backend(backend)
		.timeout(Duration::from_millis(250))
		.open_blocking()?;
	let offer = cb.inspect()?;
	assert!(offer.items()[0].formats().contains(&Format::Text));
	fs::write("armed", []).unwrap();
	wait_for_controller();

	let start = Instant::now();
	let result = cb
		.read_item(&offer, 0, &[Format::Text])
		.and_then(|mut slots| slots.pop().expect("one slot").value);
	let elapsed = start.elapsed();
	assert!(
		!matches!(result, Ok(Some(_))),
		"unresponsive provider supplied data"
	);
	println!(
		"read_ms={:.3} result={result:?}",
		elapsed.as_secs_f64() * 1000.0
	);
	if matches!(backend, Backend::X11 | Backend::Wayland) {
		assert!(matches!(result, Err(ClipboardError::Timeout(_))));
		assert!((Duration::from_millis(200)..Duration::from_secs(2)).contains(&elapsed));
	}
	fs::write("recovering", []).unwrap();
	let start = Instant::now();
	cb.write_text("recovered")?;
	let write = start.elapsed();
	let start = Instant::now();
	assert_eq!(cb.read_text()?.as_deref(), Some("recovered"));
	println!(
		"recovery_write_ms={:.3} recovery_read_ms={:.3}",
		write.as_secs_f64() * 1000.0,
		start.elapsed().as_secs_f64() * 1000.0
	);
	Ok(())
}

fn sustained(backend: Backend) -> Result<()> {
	let writer = Options::new().backend(backend).open_blocking()?;
	let reader = Options::new().backend(backend).open_blocking()?;
	let payloads = ["a".repeat(65536), "b".repeat(65536)];
	let mut samples = BufWriter::new(fs::File::create("samples.bin").unwrap());
	for (measure, duration) in [(false, 5), (true, 60)] {
		if measure {
			fs::write("warm", []).unwrap();
			wait_for_controller();
		}
		let start = Instant::now();
		let mut n = 0usize;
		while start.elapsed() < Duration::from_secs(duration) {
			let text = &payloads[n % 2];
			let before = Instant::now();
			writer.write_text(text.as_str())?;
			let written = Instant::now();
			let received = reader.read_text()?;
			let read = Instant::now();
			assert_eq!(
				received.as_ref(),
				Some(text),
				"unexpected clipboard contents"
			);
			if measure {
				for d in [written - before, read - written] {
					samples
						.write_all(&(d.as_nanos() as u64).to_le_bytes())
						.unwrap();
				}
			}
			n += 1;
		}
	}
	samples.flush().unwrap();
	fs::write("done", []).unwrap();
	// Keep both sessions alive until the final resident-memory sample.
	wait_for_controller();
	Ok(())
}

fn main() -> Result<()> {
	let args: Vec<_> = env::args().collect();
	let backend = match args[2].as_str() {
		"x11" => Backend::X11,
		"wayland" => Backend::Wayland,
		"windows" => Backend::Windows,
		"macos" => Backend::MacOs,
		_ => panic!("unknown backend"),
	};
	match args[1].as_str() {
		"owner" => {
			let cb: Clipboard = Options::new().backend(backend).open_blocking()?;
			cb.write_text("external provider")?;
			fs::write("ready", []).unwrap();
			wait_for_controller();
			Ok(())
		}
		"stall" => stalled_reader(backend),
		"load" => sustained(backend),
		_ => panic!("unknown probe"),
	}
}
