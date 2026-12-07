use crate::{protocol::*, respond, Request};
use clipboard_win::{raw, Clipboard};
use std::{
	io::{self, Write},
	os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
	slice, thread,
	time::Duration,
};
use windows_sys::Win32::{
	Foundation::{ERROR_ACCESS_DENIED, WAIT_OBJECT_0},
	System::{
		Memory::{GlobalLock, GlobalSize, GlobalUnlock},
		Threading::{ExitProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE},
	},
};

pub(super) fn watch_parent(pid: u32) -> io::Result<()> {
	// SAFETY: OpenProcess supplies an owned handle on success.
	let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
	if handle.is_null() {
		return Err(io::Error::last_os_error());
	}
	let parent = unsafe { OwnedHandle::from_raw_handle(handle) };
	thread::Builder::new().spawn(move || {
		// SAFETY: the owned handle remains open throughout the wait.
		if unsafe { WaitForSingleObject(parent.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0 {
			unsafe { ExitProcess(0) };
		}
	})?;
	Ok(())
}

fn payload(format: u32, limit: u64) -> Result<Vec<u8>, u64> {
	let memory = raw::get_clipboard_data(format)
		.map_err(|_| INVALID)?
		.as_ptr();
	// SAFETY: the caller holds OpenClipboard, and the requested format is a
	// memory-backed representation. The system owns the handle.
	let size = unsafe { GlobalSize(memory) };
	if size == 0 {
		return Err(INVALID);
	}
	if size as u64 > limit {
		return Err(TOO_LARGE);
	}
	let mut bytes = Vec::new();
	bytes.try_reserve_exact(size).map_err(|_| TOO_LARGE)?;
	// SAFETY: copy only the sized allocation while it is locked, then unlock.
	unsafe {
		let ptr = GlobalLock(memory).cast::<u8>();
		if ptr.is_null() {
			return Err(INVALID);
		}
		bytes.extend_from_slice(slice::from_raw_parts(ptr, size));
		GlobalUnlock(memory);
	}
	Ok(bytes)
}

pub(super) fn read(request: &Request, output: &mut impl Write) -> io::Result<()> {
	if !request.name.is_empty() {
		return respond(output, INVALID, 0, &[]);
	}
	let Ok(format) = u32::try_from(request.target) else {
		return respond(output, INVALID, 0, &[]);
	};
	let clipboard = loop {
		match Clipboard::new() {
			Ok(clipboard) => break clipboard,
			Err(e) if e.raw_code() as u32 == ERROR_ACCESS_DENIED => {
				thread::sleep(Duration::from_millis(2))
			}
			Err(e) => return respond(output, NATIVE_ERROR, u64::from(e.raw_code() as u32), &[]),
		}
	};
	let result = if request.revision != 0
		&& raw::seq_num().map_or(0, |n| u64::from(n.get())) != request.revision
	{
		Err(CHANGED)
	} else if !raw::is_format_avail(format) {
		Err(MISSING)
	} else {
		payload(format, request.limit)
	};
	drop(clipboard);
	match result {
		Ok(bytes) => respond(output, DATA, bytes.len() as u64, &bytes),
		Err(status) => respond(output, status, 0, &[]),
	}
}
