use super::*;
use clipboard_win::{formats, raw, Clipboard as OpenClipboard, ErrorCode, Monitor};
use std::{sync::mpsc, thread, time::Duration};
use windows_win::{
	raw::window::Builder,
	sys::{PostMessageW, WM_APP},
	Messages, Window,
};

fn native(e: ErrorCode) -> ErrorContext {
	ErrorContext::native(Backend::Windows, Some(e.raw_code().into()), e)
}
fn error(e: ErrorCode) -> ClipboardError {
	ClipboardError::Backend(native(e))
}
fn registered(name: &str) -> Result<u32> {
	clipboard_win::register_format(name)
		.map(|n| n.get())
		.ok_or_else(|| ClipboardError::InvalidInput("cannot register clipboard format".into()))
}

// Serialize local contenders with FIFO hand-off. External applications still
// arbitrate through OpenClipboard.
static BOARD: parking_lot::FairMutex<()> = parking_lot::FairMutex::new(());

struct OwnerWindow(usize);
impl OwnerWindow {
	fn new() -> Result<Self> {
		let (tx, rx) = mpsc::sync_channel(1);
		thread::Builder::new()
			.name("clipboard-windows-owner".into())
			.spawn(move || {
				let window = match Window::from_builder(
					Builder::new().class_name("STATIC").parent_message(),
				) {
					Ok(w) => w,
					Err(e) => {
						let _ = tx.send(Err(error(e)));
						return;
					}
				};
				if tx.send(Ok(window.inner() as usize)).is_err() {
					return;
				}
				for message in Messages::new() {
					match message {
						Ok(m) if m.id() != WM_APP => m.dispatch(),
						_ => break,
					}
				}
			})
			.map_err(|_| closed())?;
		rx.recv().map_err(|_| closed())?.map(Self)
	}
}
impl Drop for OwnerWindow {
	fn drop(&mut self) {
		// The message-only window belongs to the thread above. Drop requests
		// termination; the creating thread destroys the window.
		unsafe {
			PostMessageW(self.0 as _, WM_APP, 0, 0);
		}
	}
}
pub(super) struct Windows {
	window: OwnerWindow,
	reader: Arc<native_reader::NativeReader>,
	html: u32,
	rtf: u32,
	png: u32,
}
impl Windows {
	pub fn open() -> Result<Self> {
		Ok(Self {
			window: OwnerWindow::new()?,
			reader: native_reader::NativeReader::shared(),
			html: registered("HTML Format")?,
			rtf: registered("Rich Text Format")?,
			png: registered("PNG")?,
		})
	}
	fn lock(&self, r: &Request<'_>) -> Result<OpenClipboard> {
		self.counted_lock(r, &mut 0)
	}
	fn counted_lock(&self, r: &Request<'_>, retries: &mut usize) -> Result<OpenClipboard> {
		loop {
			r.check()?;
			match OpenClipboard::new_for(self.window.0 as _) {
				Ok(c) => return Ok(c),
				Err(e) if e.raw_code() != 5 => return Err(error(e)),
				Err(e)
					if r.deadline.saturating_duration_since(Instant::now())
						< Duration::from_millis(2) =>
				{
					return Err(ClipboardError::Busy(native(e)))
				}
				Err(_) => {
					*retries += 1;
					thread::sleep(Duration::from_millis(2));
				}
			}
		}
	}
	fn id(&self, f: &Format) -> Result<u32> {
		Ok(match f {
			Format::Text => formats::CF_UNICODETEXT,
			Format::HtmlFragment => self.html,
			Format::Png => self.png,
			Format::Files => formats::CF_HDROP,
			#[cfg(feature = "image")]
			Format::Rgba8 => formats::CF_DIBV5,
			Format::Rtf => self.rtf,
			Format::Native(n) => {
				if let Some(id) = n.id {
					id
				} else {
					registered(&n.name)?
				}
			}
		})
	}
}
fn cf_html(fragment: &str) -> Vec<u8> {
	const PREFIX: &str = "<html><body><!--StartFragment-->";
	const SUFFIX: &str = "<!--EndFragment--></body></html>";
	let header = |a, b, c, d| {
		format!("Version:1.0\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\nEndFragment:{d:010}\r\n")
	};
	let start = header(0, 0, 0, 0).len();
	let begin = start + PREFIX.len();
	let end = begin + fragment.len();
	let mut html = header(start, end + SUFFIX.len(), begin, end);
	html.push_str(PREFIX);
	html.push_str(fragment);
	html.push_str(SUFFIX);
	html.push('\0');
	html.into_bytes()
}
fn html_fragment(bytes: &[u8]) -> Result<Vec<u8>> {
	let bytes = bytes.split(|b| *b == 0).next().unwrap_or(bytes);
	let bad = || ClipboardError::InvalidData("invalid CF_HTML byte range".into());
	let mut bounds = [None; 4];
	for line in bytes.split(|b| *b == b'\n') {
		if line.starts_with(b"<") {
			break;
		}
		let Some(colon) = line.iter().position(|b| *b == b':') else {
			break;
		};
		let pos = match &line[..colon] {
			b"StartFragment" => 0,
			b"EndFragment" => 1,
			b"StartHTML" => 2,
			b"EndHTML" => 3,
			_ => continue,
		};
		let number = std::str::from_utf8(&line[colon + 1..])
			.map_err(|_| bad())?
			.trim();
		if number != "-1" {
			bounds[pos] = Some(number.parse::<usize>().map_err(|_| bad())?)
		}
	}
	let (start, end) = match (bounds[0], bounds[1], bounds[2], bounds[3]) {
		(Some(a), Some(b), _, _) | (None, None, Some(a), Some(b)) => (a, b),
		(None, None, None, None) if bytes.starts_with(b"<") => (0, bytes.len()),
		_ => return Err(bad()),
	};
	Ok(bytes.get(start..end).ok_or_else(bad)?.to_vec())
}
struct PreparedFormat {
	id: u32,
	bytes: Vec<u8>,
	inputs: Vec<(usize, Format)>,
}

// EmptyClipboard is the irreversible boundary. One native format may satisfy
// several input representations, interleaved with representations of other IDs.
fn publish(
	wire: &[PreparedFormat],
	empty: impl FnOnce() -> Result<()>,
	mut set: impl FnMut(u32, &[u8]) -> Result<()>,
) -> Result<()> {
	empty()?;
	for (index, entry) in wire.iter().enumerate() {
		if let Err(cause) = set(entry.id, &entry.bytes) {
			let mut inputs: Vec<_> = wire[..index].iter().flat_map(|e| &e.inputs).collect();
			inputs.sort_unstable_by_key(|(position, _)| *position);
			let committed = inputs
				.into_iter()
				.map(|(_, format)| WrittenFormat {
					item_index: 0,
					format: format.clone(),
				})
				.collect();
			return Err(ClipboardError::PartialWrite {
				committed,
				cause: Box::new(cause),
			});
		}
	}
	Ok(())
}

impl Driver for Windows {
	fn revision(&self, _: &Request<'_>) -> Result<u64> {
		Ok(raw::seq_num().map_or(0, |n| n.get().into()))
	}
	fn targets(&self, r: &Request<'_>) -> Result<Vec<Vec<Target>>> {
		let _turn = native_reader::acquire(&BOARD, r)?;
		let _guard = self.lock(r)?;
		let targets: Vec<_> = raw::EnumFormats::new()
			.map(|id| {
				let portable = if id == formats::CF_UNICODETEXT {
					Some(Format::Text)
				} else if id == formats::CF_HDROP {
					Some(Format::Files)
				} else if id == self.html {
					Some(Format::HtmlFragment)
				} else if id == self.rtf {
					Some(Format::Rtf)
				} else if id == self.png {
					Some(Format::Png)
				} else {
					None
				};
				#[cfg(feature = "image")]
				let portable = if matches!(id, formats::CF_DIB | formats::CF_DIBV5) {
					Some(Format::Rgba8)
				} else {
					portable
				};
				Target {
					id,
					name: raw::format_name_big(id).unwrap_or_else(|| format!("format-{id}")),
					portable,
				}
			})
			.collect();
		#[cfg(feature = "image")]
		let targets = {
			let mut targets = targets;
			targets.sort_by_key(|t| t.id != formats::CF_DIBV5);
			targets
		};
		Ok(if targets.is_empty() {
			vec![]
		} else {
			vec![targets]
		})
	}
	fn read(
		&self,
		_: usize,
		t: &Target,
		f: &Format,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		if !windows_bytes(t.id) {
			return Err(ClipboardError::Unsupported(
				"format has no byte representation".into(),
			));
		}
		// UTF-16 and CF_HTML framing can be larger than the returned payload.
		let bound = match f {
			Format::Text => limit.saturating_add(1).saturating_mul(2),
			Format::HtmlFragment => limit.saturating_add(65536),
			_ => limit,
		};
		let bytes = {
			let _turn = native_reader::acquire(&BOARD, r)?;
			let Some(bytes) = self
				.reader
				.read(self.revision(r)?, u64::from(t.id), "", bound, r)?
			else {
				return Ok(None);
			};
			bytes
		};
		match f {
			Format::Text => {
				let (pairs, remainder) = bytes.as_chunks::<2>();
				if !remainder.is_empty() {
					return Err(ClipboardError::InvalidData("odd UTF-16 byte count".into()));
				}
				let units = pairs
					.iter()
					.copied()
					.map(u16::from_le_bytes)
					.take_while(|u| *u != 0);
				let mut text = String::new();
				for c in char::decode_utf16(units) {
					text.push(c.map_err(|_| ClipboardError::InvalidData("invalid UTF-16".into()))?);
					if text.len() > limit {
						return Err(too_large());
					}
				}
				Ok(Some(text.into_bytes()))
			}
			Format::HtmlFragment => Ok(Some(html_fragment(&bytes)?)),
			_ => Ok(Some(bytes)),
		}
	}
	fn replace(&mut self, mut items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		let values = items.pop().unwrap_or_default();
		let mut wire: Vec<PreparedFormat> = Vec::new();
		for (position, p) in values.into_iter().enumerate() {
			let id = self.id(&p.format)?;
			if !windows_bytes(id) {
				return Err(ClipboardError::Unsupported(
					"cannot publish a native handle as bytes".into(),
				));
			}
			let bytes = match &p.format {
				Format::Text => {
					let text = std::str::from_utf8(&p.bytes).expect("Value::Text contains UTF-8");
					if text.contains('\0') {
						return Err(ClipboardError::InvalidInput(
							"CF_UNICODETEXT cannot represent embedded NUL".into(),
						));
					}
					text.encode_utf16()
						.chain(Some(0))
						.flat_map(u16::to_le_bytes)
						.collect()
				}
				Format::HtmlFragment => cf_html(
					std::str::from_utf8(&p.bytes).expect("Value::HtmlFragment contains UTF-8"),
				),
				_ => p.bytes,
			};
			if bytes.is_empty() {
				return Err(ClipboardError::Unsupported(
					"empty native memory object".into(),
				));
			}
			if let Some(entry) = wire.iter_mut().find(|entry| entry.id == id) {
				if entry.bytes != bytes {
					return Err(ClipboardError::InvalidInput(
						"conflicting native representations".into(),
					));
				}
				entry.inputs.push((position, p.format));
			} else {
				wire.push(PreparedFormat {
					id,
					bytes,
					inputs: vec![(position, p.format)],
				});
			}
		}
		let start = Instant::now();
		let mut retries = 0;
		let turn = native_reader::acquire(&BOARD, r)?;
		let guard = self.counted_lock(r, &mut retries)?;
		let acquired = Instant::now();
		r.check()?;
		let result = publish(
			&wire,
			|| raw::empty().map_err(error),
			|id, bytes| raw::set_without_clear(id, bytes).map_err(error),
		);
		drop(guard);
		drop(turn);
		let released = Instant::now();
		if std::env::var_os("CLIPBOARD_RS_PROFILE_WRITE").is_some()
			&& std::path::Path::new("warm").exists()
		{
			use std::io::Write;
			writeln!(
				std::fs::OpenOptions::new()
					.create(true)
					.append(true)
					.open("win-lock.tsv")
					.unwrap(),
				"{} {} {}",
				retries,
				(acquired - start).as_nanos(),
				(released - acquired).as_nanos()
			)
			.unwrap();
		}
		result
	}
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard> {
		let (tx, rx) = mpsc::sync_channel(1);
		thread::Builder::new()
			.name("clipboard-windows-watch".into())
			.spawn(move || {
				let mut monitor = match Monitor::new() {
					Ok(m) => m,
					Err(e) => {
						let _ = tx.send(Err(error(e)));
						return;
					}
				};
				if tx.send(Ok(monitor.shutdown_channel())).is_err() {
					return;
				}
				loop {
					match monitor.recv() {
						Ok(true) => publisher.notify(),
						Ok(false) => break,
						Err(e) => {
							publisher.failed(error(e));
							break;
						}
					}
				}
			})
			.map_err(|_| closed())?;
		Ok(Box::new(rx.recv().map_err(|_| closed())??))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn publication_reports_only_confirmed_inputs_in_original_order() {
		let native = Format::Native(NativeFormat {
			session: 1,
			name: "alias".into(),
			id: None,
		});
		let wire = [
			PreparedFormat {
				id: 1,
				bytes: vec![11],
				inputs: vec![(0, Format::Text), (2, native.clone())],
			},
			PreparedFormat {
				id: 2,
				bytes: vec![12],
				inputs: vec![(1, Format::Rtf)],
			},
			PreparedFormat {
				id: 3,
				bytes: vec![13],
				inputs: vec![(3, Format::Png)],
			},
		];
		assert!(matches!(
			publish(&wire, || Err(closed()), |_, _| unreachable!()),
			Err(ClipboardError::Unavailable(_))
		));
		for (failed_id, expected) in [(1, vec![]), (3, vec![Format::Text, Format::Rtf, native])] {
			let mut attempted = Vec::new();
			let result = publish(
				&wire,
				|| Ok(()),
				|id, bytes| {
					attempted.push(id);
					assert_eq!(bytes, &[(10 + id) as u8]);
					if id == failed_id {
						Err(closed())
					} else {
						Ok(())
					}
				},
			);
			let Err(ClipboardError::PartialWrite { committed, cause }) = result else {
				panic!("missing partial write")
			};
			assert!(matches!(*cause, ClipboardError::Unavailable(_)));
			assert_eq!(attempted, (1..=failed_id).collect::<Vec<_>>());
			assert!(committed.iter().all(|w| w.item_index == 0));
			assert_eq!(
				committed.into_iter().map(|w| w.format).collect::<Vec<_>>(),
				expected
			);
		}
	}

	#[test]
	fn cf_html_offsets_are_byte_offsets() {
		let fragment = "🦀链接";
		let bytes = cf_html(fragment);
		assert_eq!(html_fragment(&bytes).unwrap(), fragment.as_bytes());
		assert!(matches!(
			html_fragment(b"StartFragment:99\r\nEndFragment:1\r\n<body/>"),
			Err(ClipboardError::InvalidData(_))
		));
	}
}
