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
		block_on(self.0.inspect())
	}
	pub fn read_item(
		&self,
		offer: &Offer,
		index: usize,
		formats: &[Format],
	) -> Result<Vec<ReadSlot>> {
		block_on(self.0.read_item(offer, index, formats))
	}
	pub fn read_preferred(&self, formats: &[Format]) -> Result<Option<Value>> {
		block_on(self.0.read_preferred(formats))
	}
	pub fn read_text(&self) -> Result<Option<String>> {
		block_on(self.0.read_text())
	}
	pub fn read_files(&self) -> Result<Option<Vec<std::path::PathBuf>>> {
		block_on(self.0.read_files())
	}
	pub fn write_files(&self, paths: Vec<std::path::PathBuf>) -> Result<()> {
		block_on(self.0.write_files(paths))
	}
	pub fn write_text(&self, s: impl Into<String> + Send) -> Result<()> {
		block_on(self.0.write_text(s))
	}
	pub fn write(&self, item: Item) -> Result<()> {
		block_on(self.0.write(item))
	}
	pub fn write_items(&self, items: Vec<Item>) -> Result<()> {
		block_on(self.0.write_items(items))
	}
	pub fn clear(&self) -> Result<()> {
		block_on(self.0.clear())
	}
	pub fn subscribe(&self) -> Result<Subscription> {
		block_on(self.0.subscribe()).map(Subscription)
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
		block_on(self.0.next())
	}
}
