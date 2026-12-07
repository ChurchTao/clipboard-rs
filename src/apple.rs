use crate::Format;
pub(crate) fn type_name(format: &Format) -> &str {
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

pub(crate) fn portable(name: &str) -> Option<Format> {
	[
		Format::Text,
		Format::HtmlFragment,
		Format::Rtf,
		Format::Png,
		Format::Files,
		#[cfg(feature = "image")]
		Format::Rgba8,
	]
	.into_iter()
	.find(|f| type_name(f) == name)
}
