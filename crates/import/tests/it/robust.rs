//! Damaged input never panics, hangs or allocates without bound: every
//! prefix of a valid recording and thousands of mutations of it give a
//! profile or an error. This is the stable stand-in for a fuzzer, with a
//! fixed seed so that a failure can be run again.

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// xorshift64: small, fast and the same on every machine.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap()
    }
}

/// Bytes that some format gives a meaning to.
const MEANINGFUL: &[u8] = b"\n;:()[]{}\",0 \t\xff\x00<>/=&+";

/// One of the ways a file goes wrong: a flipped bit, a replaced byte, a
/// byte that matters to some format, a cut, a doubled or a lost run.
fn mutate(random: &mut Random, valid: &[u8]) -> Vec<u8> {
    let mut bytes = valid.to_vec();
    for _ in 0..=random.below(3) {
        if bytes.is_empty() {
            break;
        }
        let at = random.below(bytes.len());
        match random.below(6) {
            0 => bytes[at] ^= 1 << random.below(8),
            1 => bytes[at] = u8::try_from(random.below(256)).unwrap(),
            2 => bytes[at] = MEANINGFUL[random.below(MEANINGFUL.len())],
            3 => bytes.truncate(at),
            4 => {
                let run = bytes[at..bytes.len().min(at + 1 + random.below(64))].to_vec();
                bytes.splice(at..at, run);
            }
            _ => {
                bytes.drain(at..bytes.len().min(at + 1 + random.below(64)));
            }
        }
    }
    bytes
}

/// A decoder must survive every prefix and `mutations` mutations of a
/// valid input, and say something useful for the valid input itself.
fn survives(format: Format, valid: &[u8], mutations: usize) {
    let started = Instant::now();
    let read = |bytes: &[u8]| decode_as(format, bytes, Limits::default());
    read(valid).unwrap_or_else(|error| panic!("{format:?}: the valid input fails: {error}"));
    // every prefix of a small input; a spread of prefixes of a large one.
    let step = (valid.len() / 4096).max(1);
    for end in (0..valid.len()).step_by(step) {
        if let Err(error) = read(&valid[..end]) {
            assert!(error.to_string().len() < 600, "{format:?}: a long message");
        }
    }
    let mut random = Random(0x9E37_79B9_7F4A_7C15 ^ valid.len() as u64);
    for _ in 0..mutations {
        let bytes = mutate(&mut random, valid);
        if let Err(error) = read(&bytes) {
            assert!(error.to_string().len() < 600, "{format:?}: a long message");
        }
        // detection sees the same damage, under any name.
        let _ = decode("", &bytes, &Options::default());
    }
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{format:?}: damaged input is slow to refuse"
    );
}

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn unzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(bytes)
        .read_to_end(&mut out)
        .unwrap();
    out
}

#[test]
fn pprof_survives_damage() {
    for name in ["pprof/cpu.pprof", "pprof/allocs.pprof", "pprof/mutex.pprof"] {
        survives(Format::Pprof, &unzip(&fixture(name)), 3000);
    }
}

#[test]
fn gzip_survives_damage() {
    // the compressed bytes themselves, through detection.
    let valid = fixture("pprof/block.pprof");
    let options = Options::default();
    decode("block.pprof", &valid, &options).unwrap();
    let mut random = Random(7);
    for _ in 0..3000 {
        let _ = decode("block.pprof", &mutate(&mut random, &valid), &options);
    }
    for end in 0..valid.len() {
        assert!(decode("", &valid[..end], &options).is_err(), "prefix {end}");
    }
}

#[test]
fn folded_survives_damage() {
    let valid = "# comment\nmain;f;f;函数  1\n\nmain;f;g 3\r\nworker loop\t5\n<T as U>::f;x 18\n";
    survives(Format::Folded, valid.as_bytes(), 5000);
}

#[test]
fn sample_survives_damage() {
    let valid = "\
Analysis of sampling demo (pid 1) every 1 millisecond
Process: demo [1]

Call graph:
    9 Thread_23   DispatchQueue_1: main (serial)
    + 8 start  (in dyld) + 3  [0x1]
    + ! 6 foo  (in demo) + 1  [0x2]
    + ! : 3 foo  (in demo) + 2  [0x3]
    + ! : | 1 -[Obj do:  more:]  (in App Kit) + 7  (App.m:27)  [0x4]
    + ! 1 ???  (in <unknown binary>)  [0x5]
    5 Thread_42: ev-arena
      5 Thread_9_start  (in libpthread)
        5 semaphore_wait_trap  (in libkernel) + 8  [0x6]  trap.s:12

Total number in stack (recursive counted multiple, when >=5):
    999 start
Binary Images:
";
    survives(Format::Sample, valid.as_bytes(), 5000);
}

#[test]
fn perf_script_survives_damage() {
    let valid = "\
# perf script --header
pool  7 51/52 [003] 12345678.000000002: 10010 cycles:u:
    7ff1 worker::operator+(int)+0xfe (/bin/Test App (deleted))
    7ff2 run+0x5 (/bin/Test App)
    7ff3 _ZN3foo3bar17h0123456789abcdefE+0x2 (/bin/Test App)

pool  7 51/52 [002] 12345678.000000001: 20202 cycles:u:
    ffff [unknown] ([kernel.kallsyms])
pool  7 51/53 12345678.5: cycles:u:
    7ff4 run (inlined)
    7ff6 outer (/lib/x.so)
swapper 0 [001] 12345679.000000: instructions: 7ff5 run (/bin/Test App)
";
    survives(Format::PerfScript, valid.as_bytes(), 5000);
}

#[test]
fn bpftrace_survives_damage() {
    for name in ["bpftrace/workload.txt", "bpftrace/workload.json"] {
        survives(Format::Bpftrace, &fixture(name), 3000);
    }
    // every kind of value and a stack with modules.
    let valid = "\
Attached 2 probes
@[
\tffffb82a20add248 schedule+64
,\x20
\tb49e int f(int)+28 (/opt/app)
, a, 7]: 3
@h[x]:
[4, 8)                 4 |@@@@|

@s[1]: { .count = 2, .average = 7, .total = 14 }
@n[
        f+1
]: -2
";
    survives(Format::Bpftrace, valid.as_bytes(), 5000);
}

#[test]
fn noise_is_refused_by_detection() {
    let mut random = Random(42);
    for round in 0..4000 {
        let len = random.below(200);
        // noise that leans on the bytes that start some format.
        let bytes: Vec<u8> = (0..len)
            .map(|i| match (i, round % 4) {
                (0, 1) => b'{',
                (0, 2) => b'<',
                (0, 3) => 0x0a,
                _ => u8::try_from(random.below(256)).unwrap(),
            })
            .collect();
        match decode("capture", &bytes, &Options::default()) {
            Ok(profile) => assert!(!profile.tracks().is_empty()),
            Err(error) => {
                // nothing of the input is repeated at length.
                assert!(error.to_string().len() < 600, "{error}");
                assert!(!matches!(error, ImportError::Io(_)));
            }
        }
    }
}
