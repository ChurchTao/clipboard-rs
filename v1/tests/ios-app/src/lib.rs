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
