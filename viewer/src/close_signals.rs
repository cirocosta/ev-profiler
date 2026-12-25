//! Signal policy of the standalone Linux executable, not the toolkit.
use std::{
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
};

pub(crate) struct Registrations(Vec<signal_hook::SigId>);

impl Drop for Registrations {
    fn drop(&mut self) {
        // The standalone launcher returns directly to process exit. Do not
        // restore a disposition another component might have changed.
        for id in self.0.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

/// Installs only signals with default dispositions before importing data,
/// initializing SDL, or starting any threads. SDL leaves installed
/// dispositions alone. An explicit SDL policy belongs to the caller.
pub(crate) fn install() -> io::Result<Option<(Registrations, UnixStream)>> {
    if std::env::var_os("SDL_NO_SIGNAL_HANDLERS").is_some() {
        return Ok(None);
    }
    let signals = [libc::SIGINT, libc::SIGTERM];
    let defaults = [is_default(signals[0])?, is_default(signals[1])?];
    if !defaults.iter().any(|&default| default) {
        return Ok(None);
    }

    let (reader, writer) = UnixStream::pair()?;
    let mut registrations = Registrations(Vec::with_capacity(signals.len()));
    for (signal, default) in signals.into_iter().zip(defaults) {
        if !default {
            continue;
        }
        let writer = writer.try_clone()?;
        // SAFETY: registration owns this socket until all callbacks using
        // it have retired. The callback only performs an async-signal-safe,
        // nonblocking send; the registry preserves errno.
        let id = unsafe {
            signal_hook::low_level::register(signal, move || {
                let byte = 1u8;
                libc::send(
                    writer.as_raw_fd(),
                    (&byte as *const u8).cast(),
                    1,
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                );
            })?
        };
        registrations.0.push(id);
    }
    Ok(Some((registrations, reader)))
}

fn is_default(signal: libc::c_int) -> io::Result<bool> {
    let mut previous = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: null act is a read-only inspection; oldact points to writable
    // storage initialized by sigaction on success.
    if unsafe { libc::sigaction(signal, std::ptr::null(), previous.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { previous.assume_init() }.sa_sigaction == libc::SIG_DFL)
}
