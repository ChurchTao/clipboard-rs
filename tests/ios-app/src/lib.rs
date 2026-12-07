use clipboard_rs::{blocking, Backend, ClipboardError, Format, Item, Options, Value, WatchSupport};
use futures_lite::{
	future::{block_on, or},
	StreamExt,
};
use image::{Rgba, RgbaImage};
use std::{panic::catch_unwind, path::PathBuf, time::Duration};

// Called by the test application's scene delegate on the UIKit main queue.
#[no_mangle]
pub extern "C" fn main_thread_contract() -> bool {
	matches!(
		blocking::Clipboard::open(),
		Err(ClipboardError::WouldBlock(_))
	)
}

#[no_mangle]
pub extern "C" fn background_contract() -> bool {
	catch_unwind(|| {
		block_on(async {
			let sync = blocking::Clipboard::open().unwrap();
			let cb = Options::new()
				.backend(Backend::Ios)
				.poll_interval(Duration::from_millis(50))
				.open()
				.await
				.unwrap();
			assert!(cb.capabilities().multiple_items());
			assert_eq!(cb.capabilities().watch(), WatchSupport::Polling);
			assert!(probe(true).unwrap().contains("RFC0001-SELF"));
			assert_eq!(probe(false).unwrap(), "Ok(Some(RFC0001-SELF))");
			let html = cb.named_format("public.html").unwrap();
			cb.write(
				Item::new()
					.text("")
					.with(Value::Native(html, vec![255]))
					.with(Value::Rtf(vec![123, 255, 125])),
			)
			.await
			.unwrap();
			let snapshot = sync.inspect().unwrap();
			let mut slots = sync
				.read_item(
					&snapshot,
					0,
					&[Format::HtmlFragment, Format::Rtf, Format::Text],
				)
				.unwrap()
				.into_iter();
			assert!(matches!(
				slots.next().unwrap().value,
				Err(ClipboardError::InvalidData(_))
			));
			assert_eq!(
				slots.next().unwrap().value.unwrap(),
				Some(Value::Rtf(vec![123, 255, 125]))
			);
			assert_eq!(
				slots.next().unwrap().value.unwrap(),
				Some(Value::Text(String::new()))
			);
			let files = vec![
				PathBuf::from("/tmp/a b#%.txt"),
				PathBuf::from("/tmp/中文.txt"),
			];
			sync.write_files(files.clone()).unwrap();
			assert_eq!(cb.read_files().await.unwrap(), Some(files.clone()));
			assert_eq!(cb.inspect().await.unwrap().items().len(), 2);
			let img = RgbaImage::from_pixel(2, 1, Rgba([13, 27, 33, 109]));
			let mut sub = cb.subscribe().await.unwrap();
			cb.write_items(vec![
				Item::new()
					.text("first")
					.with(Value::Rgba8(img.clone()))
					.with(Value::Files(vec![files[0].clone()])),
				Item::new().html_fragment("<b>second</b>"),
			])
			.await
			.unwrap();
			let event = or(sub.next(), async {
				futures_timer::Delay::new(Duration::from_secs(5)).await;
				None
			})
			.await;
			assert!(event.unwrap().is_ok());
			sub.cancel_handle().cancel();
			assert!(sub.next().await.is_none());
			let offer = sync.inspect().unwrap();
			assert_eq!(offer.items().len(), 2);
			assert_eq!(
				sync.read_preferred(&[Format::HtmlFragment, Format::Text])
					.unwrap(),
				Some(Value::Text("first".into()))
			);
			let slots = sync
				.read_item(
					&offer,
					0,
					&[Format::Rgba8, Format::Files, Format::HtmlFragment],
				)
				.unwrap();
			assert_eq!(
				slots
					.into_iter()
					.map(|s| s.value.unwrap())
					.collect::<Vec<_>>(),
				vec![
					Some(Value::Rgba8(img)),
					Some(Value::Files(vec![files[0].clone()])),
					None
				]
			);
			sync.write_text("done").unwrap();
			assert!(matches!(
				sync.read_item(&offer, 0, &[Format::Text]),
				Err(ClipboardError::Changed(_))
			));
			assert_eq!(cb.read_text().await.unwrap().as_deref(), Some("done"));
			cb.clear().await.unwrap();
			assert_eq!(sync.read_files().unwrap(), None);
		})
	})
	.is_ok()
}

// Linked only by the manual test app. Access occurs on an explicit button
// press. Report synthetic markers and error metadata without logging user data.
fn probe(write_control: bool) -> clipboard_rs::Result<String> {
	let cb = Options::new()
		.timeout(Duration::from_secs(45))
		.open_blocking()?;
	if write_control {
		cb.write_text("RFC0001-SELF")?;
		return Ok("写入 RFC0001-SELF 成功".into());
	}
	Ok(match cb.read_text()? {
		None => "Ok(None)".into(),
		Some(s) => match s.as_str() {
			"RFC0001-SELF" | "RFC0001-ALLOW" | "RFC0001-DENY" => format!("Ok(Some({s}))"),
			"" => "Ok(Some(空串))".into(),
			_ => "Ok(Some(其他文本))".into(),
		},
	})
}

#[no_mangle]
pub extern "C" fn clipboard_probe(write_control: bool) -> *mut std::ffi::c_char {
	let start = std::time::Instant::now();
	let result = catch_unwind(|| match probe(write_control) {
		Ok(value) => value,
		Err(error) => format!("{error:?}"),
	})
	.unwrap_or_else(|_| "探针发生 panic".into());
	let text = format!("{result} ({} ms)", start.elapsed().as_millis());
	std::ffi::CString::new(text.replace('\0', " "))
		.unwrap()
		.into_raw()
}

/// # Safety
/// Pass the live pointer obtained from clipboard_probe exactly once.
#[no_mangle]
pub unsafe extern "C" fn clipboard_probe_free(result: *mut std::ffi::c_char) {
	if !result.is_null() {
		drop(unsafe { std::ffi::CString::from_raw(result) });
	}
}

// The simulator harness keeps one subscription through two real scene transitions.
// Callbacks run on this background thread; the scene delegate verifies UIKit state.
#[no_mangle]
pub extern "C" fn lifecycle_contract(
	ready: extern "C" fn(),
	observed: extern "C" fn(u64) -> i32,
) -> bool {
	catch_unwind(|| {
		block_on(async {
			let cb = Options::new()
				.poll_interval(Duration::from_millis(100))
				.open()
				.await
				.unwrap();
			let mut sub = cb.subscribe().await.unwrap();
			ready();
			let mut last = 0;
			loop {
				let change = sub.next().await.unwrap().unwrap();
				assert!(change.sequence > last);
				last = change.sequence;
				match observed(last) {
					0 | 1 => continue,
					2 => break,
					_ => panic!("unexpected background delivery or stale pasteboard generation"),
				}
			}
			sub.cancel_handle().cancel();
			assert!(sub.next().await.is_none());
		})
	})
	.is_ok()
}
