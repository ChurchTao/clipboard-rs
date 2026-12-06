//! Blocking entry points use the same session and native operations as the async API.
use crate::{
	CancelHandle, Capabilities, Change, Format, Item, NativeFormat, Offer, ReadSlot, Result, Value,
};
use futures_lite::{future::block_on, StreamExt};
#[derive(Clone)]
pub struct Clipboard(pub(crate) crate::Clipboard);
impl Clipboard {
	pub fn open() -> Result<Self> {
		crate::Options::new().open_blocking()
	}
	pub fn capabilities(&self) -> &Capabilities {
		self.0.capabilities()
	}
	pub fn named_format(&self, name: &str) -> Result<NativeFormat> {
		self.0.named_format(name)
	}
	pub fn inspect(&self) -> Result<Offer> {
		wait(self.0.inspect())
	}
	pub fn read_item(
		&self,
		offer: &Offer,
		index: usize,
		formats: &[Format],
	) -> Result<Vec<ReadSlot>> {
		wait(self.0.read_item(offer, index, formats))
	}
	pub fn read_preferred(&self, formats: &[Format]) -> Result<Option<Value>> {
		wait(self.0.read_preferred(formats))
	}
	pub fn read_text(&self) -> Result<Option<String>> {
		wait(self.0.read_text())
	}
	pub fn read_files(&self) -> Result<Option<Vec<std::path::PathBuf>>> {
		wait(self.0.read_files())
	}
	pub fn write_files(&self, paths: Vec<std::path::PathBuf>) -> Result<()> {
		wait(self.0.write_files(paths))
	}
	pub fn write_text(&self, s: impl Into<String> + Send) -> Result<()> {
		wait(self.0.write_text(s))
	}
	pub fn write(&self, item: Item) -> Result<()> {
		wait(self.0.write(item))
	}
	pub fn write_items(&self, items: Vec<Item>) -> Result<()> {
		wait(self.0.write_items(items))
	}
	pub fn clear(&self) -> Result<()> {
		wait(self.0.clear())
	}
	pub fn subscribe(&self) -> Result<Subscription> {
		wait(self.0.subscribe()).map(Subscription)
	}
}
pub struct Subscription(crate::Subscription);
impl Subscription {
	pub fn cancel_handle(&self) -> CancelHandle {
		self.0.cancel_handle()
	}
}
impl Iterator for Subscription {
	type Item = Result<Change>;
	fn next(&mut self) -> Option<Self::Item> {
		#[cfg(target_os = "ios")]
		if objc2::MainThreadMarker::new().is_some() {
			return futures_lite::future::block_on(futures_lite::future::poll_once(self.0.next()))
				.unwrap_or_else(|| Some(Err(main_thread_error())));
		}
		block_on(self.0.next())
	}
}

#[cfg(target_os = "ios")]
fn main_thread_error() -> crate::ClipboardError {
	crate::ClipboardError::WouldBlock("blocking clipboard I/O on the UIKit main thread".into())
}
pub(crate) fn wait<T>(operation: impl std::future::Future<Output = Result<T>>) -> Result<T> {
	#[cfg(target_os = "ios")]
	if objc2::MainThreadMarker::new().is_some() {
		return Err(main_thread_error());
	}
	block_on(operation)
}
