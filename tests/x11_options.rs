#![cfg(target_os = "linux")]

use clipboard_rs::{Clipboard, ClipboardContext, ClipboardContextX11Options};
use std::time::Duration;

#[test]
fn x11_options_apply_to_reads() {
	let ctx = ClipboardContext::new_with_options(ClipboardContextX11Options {
		read_timeout: Some(Duration::ZERO),
	})
	.unwrap();

	assert!(matches!(ctx, ClipboardContext::X11(_)));
	assert_eq!(
		ctx.get_buffer("UTF8_STRING").unwrap_err().to_string(),
		"Timeout while waiting for clipboard data"
	);
}
