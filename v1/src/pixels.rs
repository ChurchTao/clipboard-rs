use crate::{too_large, Backend, ClipboardError, Format, Result, Target};
use image::{
	codecs::bmp::BmpDecoder, DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader,
	Limits, RgbaImage,
};
use std::io::Cursor;

fn error(e: ImageError) -> ClipboardError {
	if matches!(e, ImageError::Limits(_)) {
		too_large()
	} else {
		ClipboardError::InvalidData(e.to_string().as_str().into())
	}
}
pub(super) fn encode(img: &RgbaImage, backend: Backend, limit: usize) -> Result<Vec<u8>> {
	let (w, h) = img.dimensions();
	if w == 0 || h == 0 {
		return Err(ClipboardError::InvalidInput(
			"empty image dimensions".into(),
		));
	}
	if img.as_raw().len() > limit {
		return Err(too_large());
	}
	let mut out = Cursor::new(Vec::new());
	if backend == Backend::Windows {
		// A packed BITMAPV5HEADER with explicit straight-alpha BGRA masks and
		// negative height (rows in top-to-bottom order).
		let width = i32::try_from(w).map_err(|_| too_large())?;
		let height = i32::try_from(h).map_err(|_| too_large())?;
		let mut dib = vec![0; 124];
		for (at, n) in [
			(0, 124),
			(4, width as u32),
			(8, (-height) as u32),
			(16, 3),
			(
				20,
				u32::try_from(img.as_raw().len()).map_err(|_| too_large())?,
			),
			(40, 0xff0000),
			(44, 0xff00),
			(48, 0xff),
			(52, 0xff000000),
			(56, 0x73524742),
			(108, 4),
		] {
			dib[at..at + 4].copy_from_slice(&n.to_le_bytes());
		}
		dib[12] = 1;
		dib[14] = 32;
		dib.reserve(img.as_raw().len());
		for &[r, g, b, a] in img.as_raw().as_chunks::<4>().0 {
			dib.extend_from_slice(&[b, g, r, a]);
		}
		return Ok(dib);
	}
	let format = if matches!(backend, Backend::MacOs | Backend::Ios) {
		ImageFormat::Tiff
	} else {
		ImageFormat::Bmp
	};
	img.write_to(&mut out, format).map_err(error)?;
	Ok(out.into_inner())
}
// Wire framing and decoder scratch space are separate from the returned RGBA budget.
pub(super) fn wire_limit(budget: usize) -> usize {
	budget.saturating_mul(2).saturating_add(64 * 1024)
}
pub(super) fn decode(
	bytes: Vec<u8>,
	target: &Target,
	backend: Backend,
	budget: usize,
) -> Result<RgbaImage> {
	let mut limits = Limits::default();
	limits.max_alloc = Some(wire_limit(budget) as u64);
	let cursor = Cursor::new(bytes);
	if backend == Backend::Windows && target.portable == Some(Format::Rgba8) {
		return convert(
			BmpDecoder::new_without_file_header(cursor).map_err(error)?,
			budget,
			limits,
		);
	}
	let format = if target.portable == Some(Format::Png) {
		ImageFormat::Png
	} else if matches!(backend, Backend::MacOs | Backend::Ios) {
		ImageFormat::Tiff
	} else {
		ImageFormat::Bmp
	};
	let mut reader = ImageReader::with_format(cursor, format);
	reader.limits(limits.clone());
	convert(reader.into_decoder().map_err(error)?, budget, limits)
}
fn convert(mut decoder: impl ImageDecoder, budget: usize, limits: Limits) -> Result<RgbaImage> {
	let (w, h) = decoder.dimensions();
	if u64::from(w) * u64::from(h) > (budget / 4) as u64 {
		return Err(too_large());
	}
	decoder.set_limits(limits).map_err(error)?;
	Ok(DynamicImage::from_decoder(decoder)
		.map_err(error)?
		.into_rgba8())
}
