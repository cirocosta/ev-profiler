//! The system calls that the standard library and libbpf do not wrap.
#![allow(unsafe_code)]

use std::io::{Error, Result};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// the start of `struct perf_event_attr`, as its first version had it.
/// the kernel takes the size into account.
#[repr(C)]
#[derive(Default)]
struct Attributes {
    kind: u32,
    size: u32,
    config: u64,
    frequency: u64,
    sample_type: u64,
    read_format: u64,
    flags: u64,
    wakeup: u32,
    breakpoint: u32,
    config1: u64,
}

const SOFTWARE: u32 = 1;
const CPU_CLOCK: u64 = 0;
/// `sample_freq` and not `sample_period` is what `frequency` holds.
const FREQUENCY: u64 = 1 << 10;
const CLOSE_ON_EXEC: libc::c_ulong = 1 << 3;

/// A clock that interrupts `cpu` `frequency` times a second. Nothing runs
/// on it until a program is attached.
pub fn cpu_clock(cpu: u32, frequency: u64) -> Result<OwnedFd> {
    let attributes = Attributes {
        kind: SOFTWARE,
        size: size_of::<Attributes>() as u32,
        config: CPU_CLOCK,
        frequency,
        flags: FREQUENCY,
        ..Attributes::default()
    };
    // SAFETY: the attributes live through the call and state their size.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_perf_event_open,
            &raw const attributes,
            -1,
            cpu as libc::c_int,
            -1,
            CLOSE_ON_EXEC,
        )
    };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: the kernel just made this descriptor for us.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    debug_assert!(fd.as_raw_fd() >= 0);
    Ok(fd)
}

/// The clock of `bpf_ktime_get_ns`, in nanoseconds.
pub fn monotonic() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the clock exists on every Linux and `time` is ours.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut time) };
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

/// Asks a process to end.
pub fn terminate(pid: u32) {
    // SAFETY: a signal to a child that was not waited for yet.
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
}
