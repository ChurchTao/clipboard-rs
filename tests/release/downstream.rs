// This program is copied into a fresh Cargo project that depends on the extracted crate.
use clipboard_rs::{blocking::Clipboard, Format, Item, Value};
use std::{env, fs, io};

fn wait_for_probe() -> io::Result<()> {
	let mut line = String::new();
	assert_ne!(io::stdin().read_line(&mut line)?, 0);
	Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut args = env::args().skip(1);
	let operation = args.next().expect("operation");
	let text = args.next().expect("text");
	let html = format!("<b>{text}</b>");
	let clipboard = Clipboard::open()?;
	match operation.as_str() {
		"write" => clipboard.write(Item::new().text(text).html_fragment(html))?,
		"read" => {
			let offer = clipboard.inspect()?;
			let mut values = clipboard
				.read_item(&offer, 0, &[Format::Text, Format::HtmlFragment])?
				.into_iter();
			assert_eq!(values.next().unwrap().value?, Some(Value::Text(text)));
			assert_eq!(
				values.next().unwrap().value?,
				Some(Value::HtmlFragment(html))
			);
			fs::write("read-complete", [])?;
			wait_for_probe()?;
			drop(clipboard);
			fs::write("session-closed", [])?;
			wait_for_probe()?;
		}
		_ => panic!("unknown operation"),
	}
	Ok(())
}
