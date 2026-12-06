use crate::*;
use objc2::{
	rc::{autoreleasepool, Retained},
	runtime::ProtocolObject,
};
use objc2_app_kit::{NSPasteboard, NSPasteboardItem};
use objc2_foundation::{NSArray, NSData, NSString};
use std::{collections::HashMap, sync::mpsc, time::Duration};

pub(super) struct Mac {
	board: Retained<NSPasteboard>,
	interval: Duration,
}
impl Mac {
	pub fn open(o: &Options) -> Self {
		Self {
			board: NSPasteboard::generalPasteboard(),
			interval: o.poll_interval,
		}
	}
}
fn type_name(format: &Format) -> &str {
	match format {
		Format::Text => "public.utf8-plain-text",
		Format::HtmlFragment => "public.html",
		Format::Png => "public.png",
		Format::Files => "public.file-url",
		#[cfg(feature = "image")]
		Format::Rgba8 => "public.tiff",
		Format::Rtf => "public.rtf",
		Format::Native(n) => &n.name,
	}
}
impl Driver for Mac {
	fn revision(&self, _: &Request<'_>) -> Result<u64> {
		Ok(self.board.changeCount() as u64)
	}
	fn targets(&self, _: &Request<'_>) -> Result<Vec<Vec<Target>>> {
		autoreleasepool(|_| {
			let mut groups = Vec::new();
			if let Some(items) = self.board.pasteboardItems() {
				for item in items {
					let mut targets = Vec::new();
					for (id, ty) in item.types().iter().enumerate() {
						let name = ty.to_string();
						let portable = [
							Format::Text,
							Format::HtmlFragment,
							Format::Rtf,
							Format::Png,
							Format::Files,
							#[cfg(feature = "image")]
							Format::Rgba8,
						]
						.into_iter()
						.find(|f| type_name(f) == name);
						targets.push(Target {
							id: id as u32,
							portable,
							name,
						});
					}
					groups.push(targets);
				}
			}
			Ok(groups)
		})
	}
	fn read(
		&self,
		index: usize,
		target: &Target,
		_: &Format,
		limit: usize,
		r: &Request<'_>,
	) -> Result<Option<Vec<u8>>> {
		autoreleasepool(|_| {
			let Some(items) = self.board.pasteboardItems() else {
				return Ok(None);
			};
			if index >= items.len() {
				return Ok(None);
			}
			let item = items.objectAtIndex(index);
			let Some(data) = item.dataForType(&NSString::from_str(&target.name)) else {
				return Ok(None);
			};
			r.check()?;
			if data.len() > limit {
				return Err(too_large());
			}
			Ok(Some(data.to_vec()))
		})
	}
	fn replace(&mut self, items: Vec<Vec<Payload>>, r: &Request<'_>) -> Result<()> {
		autoreleasepool(|_| {
			let mut objects = Vec::with_capacity(items.len());
			for values in items {
				let item = NSPasteboardItem::new();
				let mut mapped = HashMap::new();
				for p in values {
					let name = type_name(&p.format).to_owned();
					if let Some(prior) = mapped.get(&name) {
						if prior != &p.bytes {
							return Err(ClipboardError::InvalidInput(
								"conflicting pasteboard types".into(),
							));
						}
						continue;
					}
					if !item
						.setData_forType(&NSData::with_bytes(&p.bytes), &NSString::from_str(&name))
					{
						return Err(ClipboardError::InvalidData(
							"pasteboard rejected representation".into(),
						));
					}
					mapped.insert(name, p.bytes);
				}
				objects.push(ProtocolObject::from_retained(item));
			}
			let objects = NSArray::from_retained_slice(&objects);
			r.check()?;
			self.board.clearContents();
			if !objects.is_empty() && !self.board.writeObjects(&objects) {
				return Err(ClipboardError::PartialWrite {
					committed: vec![],
					cause: Box::new(ClipboardError::Backend("writeObjects failed".into())),
				});
			}
			Ok(())
		})
	}
	fn monitor(&self, publisher: Publisher) -> Result<MonitorGuard> {
		let mut last = self.board.changeCount();
		let interval = self.interval;
		let (stop, rx) = mpsc::channel::<()>();
		let name = self.board.name().to_string();
		std::thread::Builder::new()
			.name("clipboard-pasteboard-watch".into())
			.spawn(move || {
				let board = autoreleasepool(|_| {
					NSPasteboard::pasteboardWithName(&NSString::from_str(&name))
				});
				while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(interval) {
					let next = autoreleasepool(|_| board.changeCount());
					if next != last {
						last = next;
						publisher.notify()
					}
				}
			})
			.map_err(|e| {
				ClipboardError::Unavailable(ErrorContext::native(Backend::MacOs, None, e))
			})?;
		Ok(Box::new(stop))
	}
}
