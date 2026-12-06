//! Run on an isolated desktop: cargo test --test session -- --include-ignored --test-threads=1
#![cfg(any(
	windows,
	target_os = "macos",
	all(target_os = "linux", any(feature = "x11", feature = "wayland"))
))]
use clipboard_rs::{blocking, Clipboard, ClipboardError, Format, Item, Options, Value};
use futures_lite::{
	future::{block_on, poll_once},
	StreamExt,
};
use std::{process::Command, sync::mpsc, thread, time::Duration};

const TEXT: &str = "复制 Rust 🦀";
const HTML: &str = "<b>复制 Rust 🦀</b>";
#[cfg(target_os = "macos")]
const NATIVE_TYPE: &str = "org.clipboard-rs.test";
#[cfg(not(target_os = "macos"))]
const NATIVE_TYPE: &str = "application/x-clipboard-rs-test";
const PNG: &[u8] = &[
	137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
	0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
	5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
fn payload() -> Vec<u8> {
	(0..256 * 1024 + 3).map(|i| (i % 251) as u8).collect()
}

#[test]
fn read_from_another_process() {
	if std::env::var_os("CLIPBOARD_RS_TEST_READER").is_none() {
		return;
	}
	block_on(async {
		let reader = Clipboard::open().await.unwrap();
		assert_eq!(reader.read_text().await.unwrap().as_deref(), Some(TEXT));
		assert_eq!(
			reader
				.read_preferred(&[Format::HtmlFragment, Format::Text])
				.await
				.unwrap(),
			Some(Value::HtmlFragment(HTML.into()))
		);
		let offer = reader.inspect().await.unwrap();
		assert_eq!(offer.items().len(), 1);
		let native = reader.named_format(NATIVE_TYPE).unwrap();
		let slots = reader
			.read_item(
				&offer,
				0,
				&[
					Format::Text,
					Format::HtmlFragment,
					Format::Native(native.clone()),
					Format::Png,
					Format::Rtf,
				],
			)
			.await
			.unwrap();
		let values = slots
			.into_iter()
			.map(|slot| slot.value.unwrap())
			.collect::<Vec<_>>();
		assert_eq!(
			values,
			vec![
				Some(Value::Text(TEXT.into())),
				Some(Value::HtmlFragment(HTML.into())),
				Some(Value::Native(native, payload())),
				Some(Value::Png(PNG.to_vec())),
				None
			]
		);
	});
}

#[test]
#[ignore = "requires a dedicated system clipboard"]
fn native_session_contract() {
	let writer = blocking::Clipboard::open().unwrap();
	let reader = block_on(Clipboard::open()).unwrap();
	writer.clear().unwrap();
	assert_eq!(block_on(reader.read_text()).unwrap(), None);
	block_on(reader.write_text("")).unwrap();
	assert_eq!(writer.read_text().unwrap(), Some(String::new()));

	let native = writer.named_format(NATIVE_TYPE).unwrap();
	let item = Item::new()
		.text("replaced")
		.text(TEXT)
		.html_fragment(HTML)
		.with(Value::Png(PNG.to_vec()))
		.with(Value::Native(native, payload()));
	writer.write(item).unwrap();
	if !writer.capabilities().multiple_items() {
		assert!(matches!(
			writer.write_items(vec![Item::new().text("1"), Item::new().text("2")]),
			Err(ClipboardError::Unsupported(_))
		));
	}

	let status = Command::new(std::env::current_exe().unwrap())
		.args(["--exact", "read_from_another_process", "--nocapture"])
		.env("CLIPBOARD_RS_TEST_READER", "1")
		.status()
		.unwrap();
	assert!(status.success());

	let offer = block_on(reader.inspect()).unwrap();
	assert!(matches!(
		writer.read_item(&offer, 0, &[Format::Text]),
		Err(ClipboardError::InvalidInput(_))
	));
	let tiny = Options::new().max_bytes(2).open_blocking().unwrap();
	assert!(matches!(tiny.read_text(), Err(ClipboardError::TooLarge(_))));
	assert!(matches!(
		tiny.write_text("oversized"),
		Err(ClipboardError::TooLarge(_))
	));
	assert_eq!(writer.read_text().unwrap().as_deref(), Some(TEXT));

	let mut idle = writer.subscribe().unwrap();
	let cancel = idle.cancel_handle();
	let (started, entered) = mpsc::channel();
	let (done, finished) = mpsc::channel();
	let waiting = thread::spawn(move || {
		started.send(()).unwrap();
		done.send(idle.next().is_none()).unwrap();
	});
	entered.recv_timeout(Duration::from_secs(5)).unwrap();
	let mut active = block_on(reader.subscribe()).unwrap();
	let mut second = block_on(reader.subscribe()).unwrap();
	assert!(block_on(poll_once(second.next())).is_none());
	second.cancel_handle().cancel();
	assert!(block_on(second.next()).is_none());
	cancel.cancel();
	cancel.cancel();
	assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
	waiting.join().unwrap();
	let (change, observed) = mpsc::channel();
	let event_thread = thread::spawn(move || change.send(block_on(active.next())).unwrap());
	block_on(reader.write_text("new content")).unwrap();
	assert!(observed
		.recv_timeout(Duration::from_secs(5))
		.unwrap()
		.unwrap()
		.is_ok());
	event_thread.join().unwrap();
	assert!(matches!(
		block_on(reader.read_item(&offer, 0, &[Format::Text])),
		Err(ClipboardError::Changed(_))
	));
	let mut last = block_on(reader.subscribe()).unwrap();
	drop(reader);
	assert!(block_on(last.next()).is_none());
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires an isolated X server"]
fn primary_owner_lifetime() {
	let primary = || {
		Options::new()
			.selection(clipboard_rs::Selection::Primary)
			.open_blocking()
			.unwrap()
	};
	let reader = primary();
	let owner = primary();
	owner.write_text("primary").unwrap();
	let keep = owner.clone();
	drop(owner);
	assert_eq!(reader.read_text().unwrap().as_deref(), Some("primary"));
	drop(keep);
	let until = std::time::Instant::now() + Duration::from_secs(5);
	loop {
		match reader.read_text() {
			Ok(None) => break,
			Ok(Some(_)) | Err(ClipboardError::Changed(_)) => {}
			Err(e) => panic!("{e}"),
		}
		assert!(
			std::time::Instant::now() < until,
			"owner window outlived the last handle"
		);
		thread::sleep(Duration::from_millis(5));
	}
}

#[cfg(all(target_os = "linux", feature = "x11"))]
#[test]
#[ignore = "requires an isolated X server and xclip"]
fn interoperates_with_xclip_in_both_directions() {
	use std::{io::Write, process::Stdio};
	let owner = blocking::Clipboard::open().unwrap();
	let text = "external client 🦀 ".repeat(20_000);
	owner
		.write(Item::new().text(&text).html_fragment(HTML))
		.unwrap();
	let pasted = Command::new("xclip")
		.args(["-selection", "clipboard", "-out", "-target", "UTF8_STRING"])
		.output()
		.unwrap();
	assert!(pasted.status.success());
	assert_eq!(String::from_utf8(pasted.stdout).unwrap(), text);

	let mut copy = Command::new("xclip")
		.args(["-selection", "clipboard", "-in", "-target", "UTF8_STRING"])
		.stdin(Stdio::piped())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()
		.unwrap();
	let replacement = text.repeat(2);
	copy.stdin
		.take()
		.unwrap()
		.write_all(replacement.as_bytes())
		.unwrap();
	assert!(copy.wait().unwrap().success());
	assert_eq!(
		owner.read_text().unwrap().as_deref(),
		Some(replacement.as_str())
	);
	owner.clear().unwrap();
}

#[cfg(all(target_os = "linux", feature = "x11"))]
#[test]
#[ignore = "requires an isolated X server"]
fn dropping_pending_read_releases_the_session_worker() {
	use x11rb::{
		connection::Connection,
		protocol::{
			xproto::{ConnectionExt, CreateWindowAux, WindowClass},
			Event,
		},
		CURRENT_TIME,
	};
	let (conn, screen) = x11rb::connect(None).unwrap();
	let window = conn.generate_id().unwrap();
	let sel = conn
		.intern_atom(false, b"CLIPBOARD")
		.unwrap()
		.reply()
		.unwrap()
		.atom;
	conn.create_window(
		0,
		window,
		conn.setup().roots[screen].root,
		0,
		0,
		1,
		1,
		0,
		WindowClass::INPUT_OUTPUT,
		0,
		&CreateWindowAux::new(),
	)
	.unwrap()
	.check()
	.unwrap();
	conn.set_selection_owner(window, sel, CURRENT_TIME)
		.unwrap()
		.check()
		.unwrap();

	let clipboard = block_on(Options::new().timeout(Duration::from_secs(4)).open()).unwrap();
	let mut read = Box::pin(clipboard.read_text());
	assert!(block_on(poll_once(read.as_mut())).is_none());
	let (request, received) = mpsc::channel();
	let provider = thread::spawn(move || {
		while let Ok(event) = conn.wait_for_event() {
			if matches!(event, Event::SelectionRequest(_)) {
				request.send(()).unwrap();
				break;
			}
		}
		conn
	});
	received.recv_timeout(Duration::from_secs(5)).unwrap();
	let _live_provider = provider.join().unwrap();
	drop(read); // The provider still owns the selection and has not sent any reply.
	let start = std::time::Instant::now();
	block_on(clipboard.write_text("after cancellation")).unwrap();
	assert_eq!(
		block_on(clipboard.read_text()).unwrap().as_deref(),
		Some("after cancellation")
	);
	assert!(
		start.elapsed() < Duration::from_secs(2),
		"next operation waited for the abandoned read deadline"
	);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a dedicated pasteboard"]
fn macos_preserves_item_order_and_storage_after_close() {
	use clipboard_rs::{Backend, Consistency, WatchSupport};
	let reader = Options::new()
		.backend(Backend::MacOs)
		.open_blocking()
		.unwrap();
	assert!(reader.capabilities().multiple_items());
	assert!(matches!(
		reader.named_format("application/x-example"),
		Err(ClipboardError::InvalidInput(_))
	));
	assert_eq!(reader.capabilities().watch(), WatchSupport::Polling);
	{
		let writer = blocking::Clipboard::open().unwrap();
		writer
			.write_items(vec![
				Item::new().text(TEXT),
				Item::new().html_fragment(HTML),
			])
			.unwrap();
	}
	let offer = reader.inspect().unwrap();
	assert_eq!(offer.items().len(), 2);
	assert_eq!(offer.consistency(), Consistency::Checked);
	assert_eq!(
		reader
			.read_preferred(&[Format::HtmlFragment, Format::Text])
			.unwrap(),
		Some(Value::Text(TEXT.into()))
	);
	let formats = [Format::HtmlFragment, Format::Text];
	let values = |i| {
		reader
			.read_item(&offer, i, &formats)
			.unwrap()
			.into_iter()
			.map(|s| s.value.unwrap())
			.collect::<Vec<_>>()
	};
	assert_eq!(values(0), vec![None, Some(Value::Text(TEXT.into()))]);
	assert_eq!(
		values(1),
		vec![Some(Value::HtmlFragment(HTML.into())), None]
	);
	let foreign = reader.named_format("public.html").unwrap();
	let conflicting = Item::new()
		.html_fragment(HTML)
		.with(Value::Native(foreign, vec![1]));
	assert!(matches!(
		reader.write_items(vec![Item::new().text("new"), conflicting]),
		Err(ClipboardError::InvalidInput(_))
	));
	assert_eq!(reader.inspect().unwrap().items().len(), 2);
}

#[cfg(all(target_os = "linux", feature = "wayland"))]
#[test]
#[ignore = "requires a Wayland compositor with seat0 and seat1"]
fn wayland_seats_are_independent() {
	use clipboard_rs::{Backend, Selection, WatchSupport};
	let open = |name| {
		Options::new()
			.backend(Backend::Wayland)
			.seat(name)
			.open_blocking()
	};
	let a = open("seat0").unwrap();
	let b = open("seat1").unwrap();
	assert_eq!(a.capabilities().backend(), Backend::Wayland);
	assert_eq!(a.capabilities().watch(), WatchSupport::Events);
	assert!(matches!(
		open("clipboard-rs-missing"),
		Err(ClipboardError::Unavailable(_))
	));
	a.write_text("seat zero").unwrap();
	b.write_text("seat one").unwrap();
	let quiet = block_on(
		Options::new()
			.backend(Backend::Wayland)
			.seat("seat1")
			.open(),
	)
	.unwrap();
	let mut events = block_on(quiet.subscribe()).unwrap();
	a.clear().unwrap();
	assert_eq!(a.read_text().unwrap(), None);
	assert_eq!(b.read_text().unwrap().as_deref(), Some("seat one"));
	block_on(quiet.inspect()).unwrap(); // Synchronize this seat with the compositor.
	assert!(block_on(poll_once(events.next())).is_none());
	let primary = Options::new()
		.backend(Backend::Wayland)
		.selection(Selection::Primary)
		.seat("seat1")
		.open_blocking()
		.unwrap();
	primary.write_text("primary").unwrap();
	let output = Command::new("wl-paste")
		.args(["--seat", "seat1", "-n", "-t", "text/plain;charset=utf-8"])
		.output()
		.unwrap();
	assert!(output.status.success());
	assert_eq!(output.stdout, b"seat one");
	block_on(quiet.write_text("seat one changed")).unwrap();
	assert!(block_on(events.next()).unwrap().is_ok());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a dedicated pasteboard"]
fn interoperates_with_macos_text_tools() {
	use std::{io::Write, process::Stdio};
	let clip = blocking::Clipboard::open().unwrap();
	clip.write_text("clipboard-rs to pbpaste").unwrap();
	let out = Command::new("pbpaste").output().unwrap();
	assert!(out.status.success());
	assert_eq!(out.stdout, b"clipboard-rs to pbpaste");
	let mut copy = Command::new("pbcopy")
		.stdin(Stdio::piped())
		.spawn()
		.unwrap();
	copy.stdin
		.take()
		.unwrap()
		.write_all(b"pbcopy to clipboard-rs")
		.unwrap();
	assert!(copy.wait().unwrap().success());
	assert_eq!(
		clip.read_text().unwrap().as_deref(),
		Some("pbcopy to clipboard-rs")
	);
}

#[cfg(all(target_os = "linux", feature = "wayland"))]
#[test]
fn explicit_wayland_rejects_missing_compositor() {
	const CHILD: &str = "CLIPBOARD_RS_TEST_MISSING_WAYLAND";
	if std::env::var_os(CHILD).is_some() {
		let result = Options::new()
			.backend(clipboard_rs::Backend::Wayland)
			.open_blocking();
		assert!(matches!(result, Err(ClipboardError::Unavailable(_))));
		return;
	}
	assert!(Command::new(std::env::current_exe().unwrap())
		.args(["--exact", "explicit_wayland_rejects_missing_compositor"])
		.env(CHILD, "1")
		.env_remove("WAYLAND_SOCKET")
		.env("WAYLAND_DISPLAY", "/dev/null/clipboard-rs-missing")
		.status()
		.unwrap()
		.success());
}

#[test]
#[ignore = "requires a dedicated system clipboard"]
fn ordered_file_projection_and_invalid_inputs() {
	use std::path::PathBuf;
	let sync = blocking::Clipboard::open().unwrap();
	let asynchronous = block_on(Clipboard::open()).unwrap();
	let dir = std::env::temp_dir();
	let paths = vec![dir.join("a #100%.txt"), dir.join("中文.txt")];
	sync.write_files(paths.clone()).unwrap();
	assert_eq!(
		block_on(asynchronous.read_files()).unwrap(),
		Some(paths.clone())
	);
	let offer = sync.inspect().unwrap();
	let apple = sync.capabilities().multiple_items();
	assert_eq!(offer.items().len(), if apple { 2 } else { 1 });
	if apple {
		assert_eq!(
			sync.read_item(&offer, 1, &[Format::Files])
				.unwrap()
				.pop()
				.unwrap()
				.value
				.unwrap(),
			Some(Value::Files(vec![paths[1].clone()]))
		);
		assert!(matches!(
			sync.write(
				Item::new()
					.text("untouched")
					.with(Value::Files(paths.clone()))
			),
			Err(ClipboardError::Unsupported(_))
		));
	}
	for invalid in [vec![], vec![PathBuf::from("relative")]] {
		assert!(matches!(
			block_on(asynchronous.write_files(invalid)),
			Err(ClipboardError::InvalidInput(_))
		));
	}
	assert_eq!(sync.read_files().unwrap(), Some(paths.clone()));
	let mut reversed = paths;
	reversed.reverse();
	block_on(asynchronous.write_files(reversed.clone())).unwrap();
	assert_eq!(sync.read_files().unwrap(), Some(reversed));
	sync.write_text("plain").unwrap();
	assert_eq!(sync.read_files().unwrap(), None);
}

#[cfg(feature = "image")]
#[test]
#[ignore = "requires a dedicated system clipboard"]
fn file_pixel_multiformat_contract() {
	use image::RgbaImage;
	let sync = blocking::Clipboard::open().unwrap();
	let asynchronous = block_on(Clipboard::open()).unwrap();
	let pixels = RgbaImage::from_raw(
		2,
		2,
		vec![255, 0, 0, 255, 0, 244, 0, 127, 0, 0, 253, 1, 37, 56, 71, 0],
	)
	.unwrap();
	let paths = vec![std::env::temp_dir().join("clip % # 汉字.txt")];
	for async_write in [false, true] {
		let item = Item::new()
			.text(TEXT)
			.with(Value::Files(paths.clone()))
			.with(Value::Png(PNG.to_vec()))
			.with(Value::Rgba8(pixels.clone()));
		let request = [Format::Rgba8, Format::Files, Format::Png, Format::Text];
		let slots = if async_write {
			block_on(asynchronous.write(item)).unwrap();
			sync.read_item(&sync.inspect().unwrap(), 0, &request)
				.unwrap()
		} else {
			sync.write(item).unwrap();
			block_on(async {
				let offer = asynchronous.inspect().await.unwrap();
				asynchronous.read_item(&offer, 0, &request).await.unwrap()
			})
		};
		assert_eq!(
			slots
				.into_iter()
				.map(|s| s.value.unwrap().unwrap())
				.collect::<Vec<_>>(),
			vec![
				Value::Rgba8(pixels.clone()),
				Value::Files(paths.clone()),
				Value::Png(PNG.to_vec()),
				Value::Text(TEXT.into())
			]
		);
	}
	sync.write(Item::new().with(Value::Rgba8(pixels.clone())))
		.unwrap();
	assert!(!sync.inspect().unwrap().items()[0]
		.formats()
		.contains(&Format::Png));
	let exact = Options::new().max_bytes(16).open_blocking().unwrap();
	assert_eq!(
		exact.read_preferred(&[Format::Rgba8]).unwrap(),
		Some(Value::Rgba8(pixels.clone()))
	);
	let small = Options::new().max_bytes(15).open_blocking().unwrap();
	assert!(matches!(
		small.read_preferred(&[Format::Rgba8]),
		Err(ClipboardError::TooLarge(_))
	));
	assert!(matches!(
		small.write(Item::new().with(Value::Rgba8(pixels))),
		Err(ClipboardError::TooLarge(_))
	));
	let mut png = std::io::Cursor::new(Vec::new());
	let one = RgbaImage::from_pixel(1, 1, image::Rgba([8, 7, 6, 5]));
	one.write_to(&mut png, image::ImageFormat::Png).unwrap();
	sync.write(Item::new().with(Value::Png(png.into_inner())))
		.unwrap();
	assert_eq!(
		exact.read_preferred(&[Format::Rgba8]).unwrap(),
		Some(Value::Rgba8(one))
	);
}
