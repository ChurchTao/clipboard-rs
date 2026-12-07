use crate::{
	protocol::{CHANGED, DATA, INVALID, MISSING, TOO_LARGE},
	respond, Request,
};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::{NSCopying, NSString};
use std::{
	io::{self, Write},
	os::fd::{AsRawFd, FromRawFd, OwnedFd},
	ptr, thread,
};

pub(super) fn watch_parent(pid: u32) -> io::Result<()> {
	let fd = unsafe { libc::kqueue() };
	if fd < 0 {
		return Err(io::Error::last_os_error());
	}
	// SAFETY: a successful kqueue call transfers ownership of a new descriptor.
	let queue = unsafe { OwnedFd::from_raw_fd(fd) };
	let registration = libc::kevent {
		ident: pid as libc::uintptr_t,
		filter: libc::EVFILT_PROC,
		flags: libc::EV_ADD | libc::EV_ONESHOT,
		fflags: libc::NOTE_EXIT,
		data: 0,
		udata: ptr::null_mut(),
	};
	// SAFETY: register one change with no event output buffer.
	if unsafe { libc::kevent(fd, &registration, 1, ptr::null_mut(), 0, ptr::null()) } < 0 {
		return Err(io::Error::last_os_error());
	}
	// Detect a parent exit during startup, including before registration.
	if unsafe { libc::getppid() } as u32 != pid {
		return Err(io::Error::new(
			io::ErrorKind::NotFound,
			"reader parent exited",
		));
	}
	thread::Builder::new().spawn(move || loop {
		let mut event = std::mem::MaybeUninit::uninit();
		// SAFETY: this call can write one event to the provided output slot.
		let count = unsafe {
			libc::kevent(
				queue.as_raw_fd(),
				ptr::null(),
				0,
				event.as_mut_ptr(),
				1,
				ptr::null(),
			)
		};
		if count >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
			unsafe { libc::_exit(0) };
		}
	})?;
	Ok(())
}

pub(super) fn read(request: &Request, output: &mut impl Write) -> io::Result<()> {
	let Ok(name) = std::str::from_utf8(&request.name) else {
		return respond(output, INVALID, 0, &[]);
	};
	autoreleasepool(|_| {
		let board = NSPasteboard::generalPasteboard();
		if board.changeCount() as u64 != request.revision {
			return respond(output, CHANGED, 0, &[]);
		}
		let data = board.pasteboardItems().and_then(|items| {
			let index = usize::try_from(request.target)
				.ok()
				.filter(|i| *i < items.len())?;
			items
				.objectAtIndex(index)
				.dataForType(&NSString::from_str(name))
		});
		if board.changeCount() as u64 != request.revision {
			return respond(output, CHANGED, 0, &[]);
		}
		let Some(data) = data else {
			return respond(output, MISSING, 0, &[]);
		};
		if data.len() as u64 > request.limit {
			return respond(output, TOO_LARGE, 0, &[]);
		}
		let data = data.copy();
		// SAFETY: NSData's copy is immutable. Keep it alive until the pipe write completes.
		let bytes = unsafe { data.as_bytes_unchecked() };
		respond(output, DATA, bytes.len() as u64, bytes)
	})
}
