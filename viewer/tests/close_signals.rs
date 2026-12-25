#[cfg(target_os = "linux")]
#[path = "../src/close_signals.rs"]
mod close_signals;
#[cfg(target_os = "linux")]
fn main() {
    // A harness-free test binary starts on the initial thread. Each case
    // owns its process's dispositions and descriptor limit independently.
    let Some(mode) = std::env::args().nth(1) else {
        let me = std::env::current_exe().unwrap();
        for mode in [
            "custom",
            "ignored",
            "both-ignore",
            "closed",
            "eof",
            "error",
            "optout-zero",
            "optout-one",
        ] {
            let mut child = std::process::Command::new(&me);
            child.arg(mode).env_remove("SDL_NO_SIGNAL_HANDLERS");
            if mode == "optout-zero" {
                child.env("SDL_NO_SIGNAL_HANDLERS", "0");
            }
            if mode == "optout-one" {
                child.env("SDL_NO_SIGNAL_HANDLERS", "1");
            }
            assert!(child.status().unwrap().success(), "{mode}");
        }
        return;
    };
    use std::{
        io::Read,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    static CUSTOM: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn handler(_: i32) {
        CUSTOM.fetch_add(1, Ordering::Relaxed);
    }
    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGPIPE] {
            assert_ne!(libc::signal(signal, libc::SIG_DFL), libc::SIG_ERR);
        }
        match mode.as_str() {
            "custom" => assert_ne!(
                libc::signal(libc::SIGINT, handler as *const () as libc::sighandler_t),
                libc::SIG_ERR
            ),
            "ignored" => assert_ne!(libc::signal(libc::SIGINT, libc::SIG_IGN), libc::SIG_ERR),
            "both-ignore" => {
                assert_ne!(libc::signal(libc::SIGINT, libc::SIG_IGN), libc::SIG_ERR);
                assert_ne!(libc::signal(libc::SIGTERM, libc::SIG_IGN), libc::SIG_ERR);
            }
            "optout-zero" | "optout-one" | "error" | "closed" | "eof" => (),
            _ => panic!("mode"),
        }
    }
    if mode.starts_with("optout-") || mode == "both-ignore" {
        assert!(close_signals::install().unwrap().is_none());
        println!("{mode}: preexisting policy untouched");
        return;
    }
    if mode == "error" {
        // Process-private limit only: pair needs two fds, one clone (first
        // registration) needs one more; second clone must fail.
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        unsafe {
            assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()), 0);
        }
        let mut limit = unsafe { limit.assume_init() };
        let count = std::fs::read_dir("/proc/self/fd").unwrap().count() as u64 - 1;
        let original = limit.rlim_cur;
        limit.rlim_cur = count + 3;
        unsafe { assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0) };
        let result = close_signals::install();
        limit.rlim_cur = original;
        unsafe { assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0) };
        assert!(result.is_err());
        let after = std::fs::read_dir("/proc/self/fd").unwrap().count() as u64 - 1;
        assert_eq!(count, after);
        println!("second registration failure cleaned owned fds: before={count} after={after}");
        return;
    }
    let (guard, mut reader) = close_signals::install().unwrap().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let mut b = [0; 4];
    if mode == "custom" || mode == "ignored" {
        assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0);
        assert_eq!(
            CUSTOM.load(Ordering::Relaxed),
            usize::from(mode == "custom")
        );
        assert!(reader.read(&mut b).is_err());
    }
    assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
    assert_eq!(reader.read(&mut b).unwrap(), 1);
    if mode == "closed" {
        drop(reader);
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        println!("consumer closed: no SIGPIPE despite SIG_DFL");
        drop(guard);
    } else {
        drop(guard);
        assert_eq!(reader.read(&mut b).unwrap(), 0);
        println!("{mode}: owned reader EOF after unregister");
    }
}
#[cfg(not(target_os = "linux"))]
fn main() {}
