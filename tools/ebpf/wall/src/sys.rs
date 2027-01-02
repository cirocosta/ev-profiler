//! The system calls that the standard library and libbpf do not wrap.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, OsStr};
use std::io::{Error, Result};
use std::os::fd::{FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::CommandExt as _;
use std::process::Command;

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
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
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

/// Raises how many files may be open to what the system allows. Gives the
/// limits from before.
pub fn raise_open_files() -> Result<libc::rlimit> {
    let mut before = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `before` is ours, and so is the changed copy of it.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut before) != 0 {
            return Err(Error::last_os_error());
        }
        let raised = libc::rlimit {
            rlim_cur: before.rlim_max,
            ..before
        };
        if libc::setrlimit(libc::RLIMIT_NOFILE, &raw const raised) != 0 {
            return Err(Error::last_os_error());
        }
    }
    Ok(before)
}

/// Gives `command` a limit of open files.
pub fn limit_open_files(command: &mut Command, limit: libc::rlimit) {
    // SAFETY: this runs in the child between fork and exec, and makes one
    // system call, with a value that it owns.
    unsafe {
        command.pre_exec(
            move || match libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) {
                0 => Ok(()),
                _ => Err(Error::last_os_error()),
            },
        );
    }
}

/// Makes `command` run as a user, with the groups and the names that the
/// user has after a login.
pub fn run_as(command: &mut Command, user: u32, group: u32) -> Result<()> {
    // SAFETY: nothing else here reads the database of users, which the
    // answer is in until the next question. What is used is copied.
    let (name, home) = unsafe {
        let found = libc::getpwuid(user);
        if found.is_null() {
            return Err(Error::other(format!("there is no user {user}")));
        }
        let text = |text| CStr::from_ptr(text).to_owned();
        (text((*found).pw_name), text((*found).pw_dir))
    };
    let mut groups = vec![0; 65536];
    let mut count = groups.len() as libc::c_int;
    // SAFETY: `groups` has room for `count` of them.
    if unsafe { libc::getgrouplist(name.as_ptr(), group, groups.as_mut_ptr(), &raw mut count) } < 0
    {
        return Err(Error::other("the user has too many groups"));
    }
    groups.truncate(count as usize);
    let value = |text: &CString| OsStr::from_bytes(text.as_bytes()).to_owned();
    command
        .env("HOME", value(&home))
        .env("USER", value(&name))
        .env("LOGNAME", value(&name));
    let done = |result: libc::c_int| match result {
        0 => Ok(()),
        _ => Err(Error::last_os_error()),
    };
    // SAFETY: this runs in the child between fork and exec, and makes
    // system calls only. The user is last, as it gives up the right to
    // the others.
    unsafe {
        command.pre_exec(move || {
            done(libc::setgroups(groups.len(), groups.as_ptr()))?;
            done(libc::setgid(group))?;
            done(libc::setuid(user))
        });
    }
    Ok(())
}
