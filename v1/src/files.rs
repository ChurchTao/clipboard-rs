use crate::{too_large, Backend, ClipboardError, Result};
use std::path::PathBuf;

fn invalid() -> ClipboardError {
	ClipboardError::InvalidData("invalid or non-local clipboard file list".into())
}
fn append(out: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<()> {
	if bytes.len() > limit.saturating_sub(out.len()) {
		return Err(too_large());
	}
	out.extend_from_slice(bytes);
	Ok(())
}
pub(super) fn encode(paths: &[PathBuf], backend: Backend, limit: usize) -> Result<Vec<u8>> {
	if paths.is_empty()
		|| paths
			.iter()
			.any(|p| !p.is_absolute() || p.as_os_str().as_encoded_bytes().contains(&0))
	{
		return Err(ClipboardError::InvalidInput(
			"expected absolute paths without NUL".into(),
		));
	}
	#[cfg(windows)]
	if backend == Backend::Windows {
		return hdrop::encode(paths, limit);
	}
	#[cfg(unix)]
	{
		use std::os::unix::ffi::OsStrExt;
		let single = matches!(backend, Backend::MacOs | Backend::Ios);
		if single && paths.len() != 1 {
			return Err(ClipboardError::Unsupported(
				"a file URL represents one path per pasteboard item".into(),
			));
		}
		let mut out = Vec::new();
		for path in paths {
			append(&mut out, b"file://", limit)?;
			for &b in path.as_os_str().as_bytes() {
				if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
					append(&mut out, &[b], limit)?;
				} else {
					const HEX: &[u8; 16] = b"0123456789ABCDEF";
					append(
						&mut out,
						&[b'%', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]],
						limit,
					)?;
				}
			}
			if !single {
				append(&mut out, b"\r\n", limit)?;
			}
		}
		return Ok(out);
	}
	#[allow(unreachable_code)]
	Err(ClipboardError::Unsupported(
		"file representation unavailable".into(),
	))
}

pub(super) fn decode(bytes: &[u8], backend: Backend) -> Result<Vec<PathBuf>> {
	#[cfg(windows)]
	if backend == Backend::Windows {
		return hdrop::decode(bytes);
	}
	#[cfg(unix)]
	{
		use std::{ffi::OsString, os::unix::ffi::OsStringExt};
		let mut paths = Vec::new();
		for line in bytes.split(|&b| b == b'\n') {
			let line = line.strip_suffix(b"\r").unwrap_or(line);
			if line.is_empty() || line.starts_with(b"#") {
				continue;
			}
			let (scheme, rest) = line.split_at_checked(5).ok_or_else(invalid)?;
			if !scheme.eq_ignore_ascii_case(b"file:") {
				return Err(invalid());
			}
			let path = if let Some(authority) = rest.strip_prefix(b"//") {
				let slash = authority
					.iter()
					.position(|&b| b == b'/')
					.ok_or_else(invalid)?;
				if slash != 0 && !authority[..slash].eq_ignore_ascii_case(b"localhost") {
					return Err(invalid());
				}
				&authority[slash..]
			} else {
				rest
			};
			if !path.starts_with(b"/") || path.iter().any(|b| matches!(b, b'?' | b'#' | b'\r' | 0))
			{
				return Err(invalid());
			}
			let mut decoded = Vec::with_capacity(path.len());
			let mut iter = path.iter().copied();
			while let Some(b) = iter.next() {
				if b != b'%' {
					decoded.push(b);
					continue;
				}
				let mut digit = || {
					iter.next()
						.and_then(|b| char::from(b).to_digit(16))
						.ok_or_else(invalid)
				};
				let b = (digit()? * 16 + digit()?) as u8;
				if b == 0 || b == b'/' {
					return Err(invalid());
				}
				decoded.push(b);
			}
			paths.push(PathBuf::from(OsString::from_vec(decoded)));
		}
		if paths.is_empty()
			|| (matches!(backend, Backend::MacOs | Backend::Ios) && paths.len() != 1)
		{
			return Err(invalid());
		}
		return Ok(paths);
	}
	#[allow(unreachable_code)]
	Err(ClipboardError::Unsupported(
		"file representation unavailable".into(),
	))
}

#[cfg(windows)]
mod hdrop {
	use super::*;
	use std::{
		ffi::OsString,
		os::windows::ffi::{OsStrExt, OsStringExt},
	};
	use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};
	pub(super) fn encode(paths: &[PathBuf], limit: usize) -> Result<Vec<u8>> {
		let mut out = Vec::new();
		// DROPFILES is 20 bytes, followed by a double-NUL-terminated UTF-16 list.
		let mut header = [0; 20];
		header[0] = 20;
		header[16] = 1;
		append(&mut out, &header, limit)?;
		for path in paths {
			for u in path.as_os_str().encode_wide().chain(Some(0)) {
				append(&mut out, &u.to_le_bytes(), limit)?;
			}
		}
		append(&mut out, &[0, 0], limit)?;
		Ok(out)
	}
	pub(super) fn decode(bytes: &[u8]) -> Result<Vec<PathBuf>> {
		let header = bytes.get(..20).ok_or_else(invalid)?;
		let offset = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
		if offset < 20 {
			return Err(invalid());
		}
		let data = bytes.get(offset..).ok_or_else(invalid)?;
		let mut paths = Vec::new();
		if header[16..20] != [0; 4] {
			let (units, _) = data.as_chunks::<2>();
			for name in terminated_names(units, &[0, 0])? {
				let wide: Vec<_> = name.iter().copied().map(u16::from_le_bytes).collect();
				paths.push(PathBuf::from(OsString::from_wide(&wide)));
			}
		} else {
			for name in terminated_names(data, &0)? {
				let len = i32::try_from(name.len()).map_err(|_| too_large())?;
				// CP_ACP maps at most one UTF-16 unit per input byte.
				let mut wide = vec![0u16; name.len()];
				let n = unsafe {
					MultiByteToWideChar(CP_ACP, 0, name.as_ptr(), len, wide.as_mut_ptr(), len)
				};
				if n == 0 {
					return Err(invalid());
				}
				paths.push(PathBuf::from(OsString::from_wide(&wide[..n as usize])));
			}
		}
		if paths.iter().any(|p| !p.is_absolute()) {
			return Err(invalid());
		}
		Ok(paths)
	}
	fn terminated_names<'a, T: PartialEq>(mut data: &'a [T], nul: &T) -> Result<Vec<&'a [T]>> {
		let mut names = Vec::new();
		loop {
			let end = data.iter().position(|c| c == nul).ok_or_else(invalid)?;
			if end == 0 {
				return if names.is_empty() {
					Err(invalid())
				} else {
					Ok(names)
				};
			}
			names.push(&data[..end]);
			data = &data[end + 1..];
		}
	}
}

#[cfg(all(test, unix))]
mod tests {
	use super::*;
	use std::{ffi::OsString, os::unix::ffi::OsStringExt};
	#[test]
	fn uri_paths_preserve_bytes_and_reject_remote_entries() {
		let paths = vec![PathBuf::from(OsString::from_vec(b"/x# %\n\xff".to_vec()))];
		let bytes = encode(&paths, Backend::X11, 128).unwrap();
		assert_eq!(bytes, b"file:///x%23%20%25%0A%FF\r\n");
		assert_eq!(decode(&bytes, Backend::Wayland).unwrap(), paths);
		for bad in [
			&b"file:///local\r\nfile://remote/no"[..],
			b"https://example.org/f",
			b"file:///bad%0",
			b"file:///nul%00",
		] {
			assert!(matches!(
				decode(bad, Backend::X11),
				Err(ClipboardError::InvalidData(_))
			));
		}
		assert_eq!(
			decode(b"# note\r\nfile://localhost/tmp/a\r\n", Backend::X11).unwrap(),
			vec![PathBuf::from("/tmp/a")]
		);
	}
}
