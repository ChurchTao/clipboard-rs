use crate::{too_large, Backend, ClipboardError, Format, Result, Target};
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, RgbaImage};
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
	let dib = backend == Backend::Windows && target.portable == Some(Format::Rgba8);
	let bytes = if dib { bmp_file(bytes)? } else { bytes };
	let cursor = Cursor::new(bytes);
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
// A packed DIB has no BITMAPFILEHEADER. V4/V5 store masks inside the
// header, while BITMAPINFOHEADER stores BI_BITFIELDS masks after it.
fn bmp_file(mut dib: Vec<u8>) -> Result<Vec<u8>> {
	let bad = || ClipboardError::InvalidData("invalid packed DIB layout".into());
	let field = |at: usize| {
		dib.get(at..at + 4)
			.map(|s| u32::from_le_bytes(s.try_into().unwrap()))
			.ok_or_else(bad)
	};
	let header = field(0)? as usize;
	let (depth_at, palette_entry, colors, masks) = match header {
		12 => (10, 3, 0, 0),
		40 | 52 | 56 | 108 | 124 => {
			let masks = match (header, field(16)?) {
				(40, 3) => 12,
				(40, 6) => 16,
				_ => 0,
			};
			(14, 4, field(32)? as usize, masks)
		}
		_ => return Err(bad()),
	};
	let depth = u16::from_le_bytes(
		dib.get(depth_at..depth_at + 2)
			.ok_or_else(bad)?
			.try_into()
			.unwrap(),
	);
	let colors = if colors == 0 && depth <= 8 {
		1usize << depth
	} else {
		colors
	};
	let offset = (header + masks)
		.checked_add(colors.checked_mul(palette_entry).ok_or_else(bad)?)
		.ok_or_else(bad)?;
	if offset > dib.len() {
		return Err(bad());
	}
	let size = u32::try_from(dib.len())
		.ok()
		.and_then(|n| n.checked_add(14))
		.ok_or_else(too_large)?;
	dib.resize(size as usize, 0);
	dib.copy_within(..size as usize - 14, 14);
	dib[..14].fill(0);
	dib[..2].copy_from_slice(b"BM");
	dib[2..6].copy_from_slice(&size.to_le_bytes());
	dib[10..14].copy_from_slice(&(offset as u32 + 14).to_le_bytes());
	Ok(dib)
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

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn v5_masks_are_in_the_header() {
		let img = RgbaImage::from_raw(1, 1, vec![1, 2, 3, 4]).unwrap();
		let bytes = encode(&img, Backend::Windows, 4).unwrap();
		assert_eq!(&bytes[124..], &[3, 2, 1, 4]);
		let target = Target {
			id: 17,
			name: "CF_DIBV5".into(),
			portable: Some(Format::Rgba8),
		};
		assert_eq!(decode(bytes, &target, Backend::Windows, 4).unwrap(), img);
	}
}
