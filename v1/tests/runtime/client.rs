//! Private CI probe. The supervising script supplies an isolated clipboard and watchdog.
use clipboard_rs::{blocking::Clipboard, Backend, ClipboardError, Format, Options, Result};
use std::{
	env, fs,
	io::{self, BufWriter, Write},
	process::Command,
	sync::Barrier,
	thread,
	time::{Duration, Instant},
};

fn wait_for_controller() {
	let mut line = String::new();
	assert!(io::stdin().read_line(&mut line).unwrap() > 0);
}

fn run_macos_probe(mode: &str) {
	assert!(Command::new(env::current_exe().unwrap())
		.args([mode, "macos"])
		.status()
		.unwrap()
		.success());
}

fn stalled_reader(backend: Backend) -> Result<()> {
	let warm = Options::new().backend(backend).open_blocking()?;
	if backend == Backend::MacOs {
		run_macos_probe("publish-warm");
	} else {
		warm.write_text("warm")?;
	}
	assert_eq!(warm.read_text()?.as_deref(), Some("warm"));
	let cb = Options::new()
		.backend(backend)
		.timeout(Duration::from_millis(250))
		.open_blocking()?;
	drop(warm);
	fs::write("prepared", []).unwrap();
	wait_for_controller();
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
	assert!(matches!(result, Err(ClipboardError::Timeout(_))));
	assert!((Duration::from_millis(200)..Duration::from_secs(2)).contains(&elapsed));
	if matches!(backend, Backend::Windows | Backend::MacOs) {
		assert!(
			std::path::Path::new("requested").exists(),
			"native render callback did not run before the timed-out read returned"
		);
	}
	fs::write("followup-write", []).unwrap();
	let start = Instant::now();
	let write = cb.write_text("recovered");
	println!(
		"followup_write_ms={:.3} result={write:?}",
		start.elapsed().as_secs_f64() * 1000.0
	);
	fs::write("followup-read", []).unwrap();
	let start = Instant::now();
	let read = cb.read_text();
	println!(
		"followup_read_ms={:.3} result={read:?}",
		start.elapsed().as_secs_f64() * 1000.0
	);
	write?;
	assert_eq!(read?.as_deref(), Some("recovered"));
	if backend == Backend::MacOs {
		// Verify the native pasteboard was updated while the provider remains
		// stalled, independent of the publishing process's eager snapshot.
		run_macos_probe("verify-recovered");
	}
	fs::write("release-provider", []).unwrap();
	wait_for_controller();
	let start = Instant::now();
	cb.write_text("after exit")?;
	let write = start.elapsed();
	let start = Instant::now();
	assert_eq!(cb.read_text()?.as_deref(), Some("after exit"));
	println!(
		"after_exit_write_ms={:.3} after_exit_read_ms={:.3}",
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

// Three independent readers race one writer. Record outcomes as well as latency;
// a checked offer may legitimately change between inspection and delivery.
fn contended(backend: Backend) -> Result<()> {
	let sessions = (0..4)
		.map(|_| Options::new().backend(backend).open_blocking())
		.collect::<Result<Vec<_>>>()?;
	let payloads = ["a".repeat(65536), "b".repeat(65536)];
	sessions[0].write_text(&payloads[0])?;
	for (measure, seconds) in [(false, 5), (true, 30)] {
		if measure {
			fs::write("warm", []).unwrap();
			wait_for_controller();
		}
		let barrier = Barrier::new(4);
		let run = |lane: usize| -> Result<()> {
			let mut log = BufWriter::new(fs::File::create(format!("lane-{lane}")).unwrap());
			let cb = &sessions[lane];
			barrier.wait();
			let start = Instant::now();
			let mut n = 0usize;
			while start.elapsed() < Duration::from_secs(seconds) {
				let before = Instant::now();
				let (elapsed, result) = if lane == 0 {
					let write = cb.write_text(&payloads[n % 2]);
					(before.elapsed(), write.map(|()| true))
				} else {
					let read = cb.read_text();
					let elapsed = before.elapsed();
					(
						elapsed,
						read.map(|value| {
							if let Some(text) = &value {
								assert!(payloads.contains(text), "invalid concurrent payload");
							}
							value.is_some()
						}),
					)
				};
				let status = match result {
					Ok(true) => 0,
					Ok(false) => 1,
					Err(ClipboardError::Changed(_)) => 2,
					Err(ClipboardError::Busy(_)) => 3,
					Err(ClipboardError::Timeout(_)) => 4,
					Err(e) => return Err(e),
				};
				if measure {
					log.write_all(&[status]).unwrap();
					log.write_all(&(elapsed.as_nanos() as u64).to_le_bytes())
						.unwrap();
				}
				n += 1;
				if lane == 0 {
					thread::sleep(Duration::from_millis(2));
				}
			}
			Ok(())
		};
		thread::scope(|scope| {
			let tasks: Vec<_> = (0..4).map(|lane| scope.spawn(move || run(lane))).collect();
			for task in tasks {
				task.join().unwrap()?;
			}
			Ok::<_, ClipboardError>(())
		})?;
	}
	fs::write("done", []).unwrap();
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
		"publish-warm" => Options::new()
			.backend(backend)
			.open_blocking()?
			.write_text("warm"),
		"verify-recovered" => {
			let reader = Options::new().backend(backend).open_blocking()?;
			assert_eq!(reader.read_text()?.as_deref(), Some("recovered"));
			Ok(())
		}
		"stall" => stalled_reader(backend),
		mode @ ("load" | "contended") => {
			fs::write("idle", []).unwrap();
			wait_for_controller();
			if mode == "load" {
				sustained(backend)?;
			} else {
				contended(backend)?;
			}
			fs::write("released", []).unwrap();
			wait_for_controller();
			Ok(())
		}
		_ => panic!("unknown probe"),
	}
}
