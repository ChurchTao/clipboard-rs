use std::{error::Error, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
	Auto,
	Windows,
	MacOs,
	Ios,
	X11,
	Wayland,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
	Clipboard,
	Primary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchSupport {
	Events,
	Polling,
	Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consistency {
	Checked,
	BestEffort,
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct ErrorContext {
	message: String,
	backend: Option<Backend>,
	native_code: Option<i64>,
	#[source]
	source: Option<Arc<dyn Error + Send + Sync>>,
}
impl ErrorContext {
	pub fn backend(&self) -> Option<Backend> {
		self.backend
	}
	pub fn native_code(&self) -> Option<i64> {
		self.native_code
	}
	pub(crate) fn native(
		backend: Backend,
		code: Option<i64>,
		e: impl Error + Send + Sync + 'static,
	) -> Self {
		Self {
			message: e.to_string(),
			backend: Some(backend),
			native_code: code,
			source: Some(Arc::new(e)),
		}
	}
}
impl From<&str> for ErrorContext {
	fn from(s: &str) -> Self {
		Self {
			message: s.into(),
			backend: None,
			native_code: None,
			source: None,
		}
	}
}
#[derive(Clone, Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClipboardError {
	#[error("invalid input: {0}")]
	InvalidInput(#[source] ErrorContext),
	#[error("unsupported: {0}")]
	Unsupported(#[source] ErrorContext),
	#[error("busy: {0}")]
	Busy(#[source] ErrorContext),
	#[error("timeout: {0}")]
	Timeout(#[source] ErrorContext),
	#[error("would block: {0}")]
	WouldBlock(#[source] ErrorContext),
	#[error("permission denied: {0}")]
	PermissionDenied(#[source] ErrorContext),
	#[error("unavailable: {0}")]
	Unavailable(#[source] ErrorContext),
	#[error("clipboard changed: {0}")]
	Changed(#[source] ErrorContext),
	#[error("invalid data: {0}")]
	InvalidData(#[source] ErrorContext),
	#[error("too large: {0}")]
	TooLarge(#[source] ErrorContext),
	#[error("partially committed clipboard write: {cause}")]
	PartialWrite {
		committed: Vec<WrittenFormat>,
		#[source]
		cause: Box<ClipboardError>,
	},
	#[error("backend error: {0}")]
	Backend(#[source] ErrorContext),
}
pub type Result<T> = std::result::Result<T, ClipboardError>;
pub(crate) fn too_large() -> ClipboardError {
	ClipboardError::TooLarge("payload exceeds session budget".into())
}
pub(crate) fn timed_out() -> ClipboardError {
	ClipboardError::Timeout("operation deadline expired".into())
}
pub(crate) fn closed() -> ClipboardError {
	ClipboardError::Unavailable("session closed".into())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NativeFormat {
	pub(crate) session: u64,
	pub(crate) name: String,
	pub(crate) id: Option<u32>,
}
impl NativeFormat {
	pub fn name(&self) -> &str {
		&self.name
	}
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
	Text,
	HtmlFragment,
	Rtf,
	Png,
	Native(NativeFormat),
}
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Value {
	Text(String),
	HtmlFragment(String),
	Rtf(Vec<u8>),
	Png(Vec<u8>),
	Native(NativeFormat, Vec<u8>),
}
impl Value {
	pub fn format(&self) -> Format {
		match self {
			Self::Text(_) => Format::Text,
			Self::HtmlFragment(_) => Format::HtmlFragment,
			Self::Rtf(_) => Format::Rtf,
			Self::Png(_) => Format::Png,
			Self::Native(id, _) => Format::Native(id.clone()),
		}
	}
	pub(crate) fn into_bytes(self) -> Vec<u8> {
		match self {
			Self::Text(s) | Self::HtmlFragment(s) => s.into_bytes(),
			Self::Png(b) | Self::Rtf(b) | Self::Native(_, b) => b,
		}
	}
	pub(crate) fn decode(format: &Format, bytes: Vec<u8>) -> Result<Self> {
		let string = |b| {
			String::from_utf8(b).map_err(|_| ClipboardError::InvalidData("expected UTF-8".into()))
		};
		Ok(match format {
			Format::Text => Self::Text(string(bytes)?),
			Format::HtmlFragment => Self::HtmlFragment(string(bytes)?),
			Format::Rtf => Self::Rtf(bytes),
			Format::Png => Self::Png(bytes),
			Format::Native(id) => Self::Native(id.clone(), bytes),
		})
	}
}
#[derive(Default, Debug)]
pub struct Item(pub(crate) Vec<Value>);
impl Item {
	pub fn new() -> Self {
		Self::default()
	}
	pub fn with(mut self, value: Value) -> Self {
		if let Some(slot) = self.0.iter_mut().find(|v| v.format() == value.format()) {
			*slot = value;
		} else {
			self.0.push(value);
		}
		self
	}
	pub fn text(self, s: impl Into<String>) -> Self {
		self.with(Value::Text(s.into()))
	}
	pub fn html_fragment(self, s: impl Into<String>) -> Self {
		self.with(Value::HtmlFragment(s.into()))
	}
}
#[derive(Clone, Debug)]
pub struct WrittenFormat {
	pub item_index: usize,
	pub format: Format,
}
#[derive(Debug)]
pub struct ReadSlot {
	pub format: Format,
	pub value: Result<Option<Value>>,
}
#[derive(Clone, Debug)]
pub(crate) struct Target {
	pub id: u32,
	pub name: String,
	pub portable: Option<Format>,
}
#[derive(Clone, Debug)]
pub struct ItemInfo {
	pub(crate) index: usize,
	pub(crate) formats: Vec<Format>,
	pub(crate) targets: Vec<Target>,
}
impl ItemInfo {
	pub(crate) fn target(&self, f: &Format) -> Option<&Target> {
		self.targets.iter().find(|t| match f {
			Format::Native(n) => n.id.map_or_else(|| t.name == n.name, |id| id == t.id),
			portable => t.portable.as_ref() == Some(portable),
		})
	}
	pub fn formats(&self) -> &[Format] {
		&self.formats
	}
}
#[derive(Clone, Debug)]
pub struct Offer {
	pub(crate) session: u64,
	pub(crate) revision: u64,
	pub(crate) consistency: Consistency,
	pub(crate) items: Arc<[ItemInfo]>,
}
impl Offer {
	pub(crate) fn first_matching(&self, formats: &[Format]) -> Option<&ItemInfo> {
		self.items
			.iter()
			.find(|item| formats.iter().any(|f| item.target(f).is_some()))
	}
	pub fn items(&self) -> &[ItemInfo] {
		&self.items
	}
	pub fn consistency(&self) -> Consistency {
		self.consistency
	}
}
#[derive(Clone, Debug)]
pub struct Options {
	pub(crate) backend: Backend,
	pub(crate) selection: Selection,
	pub(crate) seat: Option<String>,
	pub(crate) timeout: Duration,
	pub(crate) max_bytes: usize,
	pub(crate) poll_interval: Duration,
}
impl Default for Options {
	fn default() -> Self {
		Self {
			backend: Backend::Auto,
			selection: Selection::Clipboard,
			seat: None,
			timeout: Duration::from_secs(5),
			max_bytes: 64 << 20,
			poll_interval: Duration::from_millis(500),
		}
	}
}
impl Options {
	pub fn new() -> Self {
		Self::default()
	}
	pub fn backend(mut self, b: Backend) -> Self {
		self.backend = b;
		self
	}
	pub fn selection(mut self, s: Selection) -> Self {
		self.selection = s;
		self
	}
	pub fn seat(mut self, s: impl Into<String>) -> Self {
		self.seat = Some(s.into());
		self
	}
	pub fn timeout(mut self, t: Duration) -> Self {
		self.timeout = t;
		self
	}
	pub fn max_bytes(mut self, n: usize) -> Self {
		self.max_bytes = n;
		self
	}
	pub fn poll_interval(mut self, t: Duration) -> Self {
		self.poll_interval = t;
		self
	}
}
#[derive(Clone, Debug)]
pub struct Capabilities {
	pub(crate) backend: Backend,
	pub(crate) watch: WatchSupport,
	pub(crate) session: u64,
}
impl Capabilities {
	pub fn backend(&self) -> Backend {
		self.backend
	}
	pub fn watch(&self) -> WatchSupport {
		self.watch
	}
	pub fn multiple_items(&self) -> bool {
		self.backend == Backend::MacOs
	}
	pub fn can_read(&self, f: &Format) -> bool {
		match f {
			Format::Native(n) => {
				n.session == self.session
					&& (self.backend != Backend::Windows || n.id.is_none_or(windows_bytes))
			}
			_ => true,
		}
	}
	pub fn can_write(&self, f: &Format) -> bool {
		self.can_read(f)
	}
}
// Registered formats and the standard memory-backed formats supported in phase one.
pub(crate) fn windows_bytes(id: u32) -> bool {
	(0xc000..=0xffff).contains(&id) || matches!(id, 1 | 7 | 8 | 13 | 15 | 16 | 17)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn preference_respects_item_order() {
		fn item(id: u32, format: Format) -> ItemInfo {
			ItemInfo {
				index: 0,
				formats: vec![format.clone()],
				targets: vec![Target {
					id,
					name: id.to_string(),
					portable: Some(format),
				}],
			}
		}
		let offer = Offer {
			session: 1,
			revision: 1,
			consistency: Consistency::Checked,
			items: vec![item(1, Format::Text), item(2, Format::HtmlFragment)].into(),
		};
		let chosen = offer
			.first_matching(&[Format::HtmlFragment, Format::Text])
			.unwrap();
		assert_eq!(chosen.formats(), &[Format::Text]);
	}
}
