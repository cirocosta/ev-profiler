//! Records programs that know what they do, and reads the recordings
//! with the importer of ev-profiler. It needs sudo without a password.

use evp_import::Options;
use evp_model::{Kind, PathId, Profile, Track};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const WALL: &str = env!("CARGO_BIN_EXE_evp-wall");

/// a directory of its own for a test, empty.
fn directory(test: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

fn known(directory: &Path) -> PathBuf {
    let program = directory.join("known");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/known.c");
    let status = Command::new("cc")
        .args(["-O1", "-g", "-fno-omit-frame-pointer", "-pthread", "-o"])
        .args([&program, &source])
        .status()
        .unwrap();
    assert!(status.success());
    program
}

fn wall(arguments: &[&str]) -> Output {
    Command::new("sudo")
        .args(["-n", WALL])
        .args(arguments)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn read(path: &Path) -> Profile {
    evp_import::open(path, &Options::default()).unwrap()
}

fn track<'a>(profile: &'a Profile, name: &str) -> &'a Track {
    let found: Vec<&Track> = profile
        .tracks()
        .iter()
        .filter(|track| track.name().contains(&format!("{name} [")) && track.spans().is_empty())
        .collect();
    assert_eq!(found.len(), 1, "tracks named {name}");
    found[0]
}

/// the names in a stack, the innermost first.
fn names(profile: &Profile, path: PathId) -> Vec<&str> {
    let named = |id| profile.symbol(id).name.as_ref();
    let mut names = vec![named(profile.leaf(path).unwrap())];
    names.extend(profile.callers(path).map(named));
    names
}

/// the weight of the stacks that hold all of `wanted`.
fn weight(profile: &Profile, track: &Track, wanted: &[&str]) -> u64 {
    let holds = |path| {
        let names = names(profile, path);
        wanted.iter().all(|name| names.contains(name))
    };
    let samples = track.samples().iter();
    samples
        .filter(|sample| holds(sample.path))
        .map(|sample| sample.weight)
        .sum()
}

#[track_caller]
fn near(what: &str, seen: u64, known: u64) {
    let room = known / 20 + 2_000_000;
    assert!(
        seen.abs_diff(known) <= room,
        "{what}: recorded {seen} ns, and the program says {known} ns"
    );
}

#[test]
fn the_time_of_a_program_is_what_it_says() {
    let directory = directory("known");
    let program = known(&directory);
    let out = directory.join("wall.json");
    let (program, file) = (program.to_str().unwrap(), out.to_str().unwrap());
    let span = format!("call={program}:request");
    let output = wall(&["-o", file, "--span", &span, "--", program]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(
        !text(&output.stderr).contains("lost"),
        "{}",
        text(&output.stderr)
    );
    let said = text(&output.stdout);
    let said: Vec<u64> = said
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let [total, cpu, slept, locked] = said[..] else {
        panic!("{said:?}")
    };

    let profile = read(&out);
    let main = track(&profile, "known wall");
    assert_eq!(main.kind(), Kind::Intervals);
    near("wall time", main.total(), total);
    near("on a CPU", weight(&profile, main, &["[on cpu]"]), cpu);
    near(
        "asleep",
        weight(&profile, main, &["nap", "request", "main"]),
        slept,
    );
    near(
        "at the lock",
        weight(&profile, main, &["take", "request", "main"]),
        locked,
    );
    // every instant is in a stretch, and in one only.
    for name in ["known wall", "known causes", "holder wall"] {
        let samples = track(&profile, name).samples();
        for pair in samples.windows(2) {
            assert_eq!(pair[0].at + pair[0].weight, pair[1].at, "a hole in {name}");
        }
    }

    // the time at the lock is the sleep of the thread that holds it.
    let causes = track(&profile, "known causes");
    assert_eq!(causes.total(), main.total());
    let blamed = weight(
        &profile,
        causes,
        &["take", "[woken by holder]", "hold", "usleep"],
    );
    assert!(
        blamed > locked / 10 * 9 && blamed < locked + locked / 10,
        "{blamed} ns of {locked} ns have the reason"
    );

    // 200 ms on a CPU are about 200 samples, nearly all in spin.
    let samples = track(&profile, "known cpu samples");
    let spinning = weight(&profile, samples, &["spin", "request"]);
    assert!((100..=320).contains(&spinning), "{spinning} samples");

    let spans: usize = profile
        .tracks()
        .iter()
        .map(|track| track.spans().len())
        .sum();
    assert_eq!(spans, 100);
}

#[test]
fn children_are_recorded_and_named() {
    let directory = directory("children");
    let out = directory.join("wall.json");
    let script = "sleep 0.05 & sleep 0.02; wait; exit 3";
    let output = wall(&["-o", out.to_str().unwrap(), "--", "sh", "-c", script]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let profile = read(&out);
    let sleeps: Vec<u64> = profile
        .tracks()
        .iter()
        .filter(|track| track.name().contains("sleep wall"))
        .map(|track| weight(&profile, track, &["[blocked]", "do_nanosleep"]))
        .collect();
    assert_eq!(sleeps.len(), 2);
    near("the long sleep", *sleeps.iter().max().unwrap(), 50_000_000);
    near("the short sleep", *sleeps.iter().min().unwrap(), 20_000_000);
    // the shell waits for them, and what they do is the reason.
    let shell = track(&profile, "sh causes");
    let blamed = weight(&profile, shell, &["[woken by sleep]", "do_nanosleep"]);
    near("the shell", blamed, 50_000_000);
}

#[test]
fn a_process_that_runs_is_recorded_and_left_alone() {
    let directory = directory("attached");
    let out = directory.join("wall.json");
    let mut program = Command::new("sh")
        .args(["-c", "while :; do sleep 0.01; done"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = program.id().to_string();
    let output = wall(&[
        "-o",
        out.to_str().unwrap(),
        "--pid",
        &pid,
        "--time-limit",
        "300ms",
    ]);
    let alive = program.try_wait().unwrap().is_none();
    program.kill().unwrap();
    program.wait().unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(alive, "the recorder ended a process that it did not start");
    let profile = read(&out);
    let shell = track(&profile, "sh wall").total();
    assert!((250_000_000..400_000_000).contains(&shell), "{shell} ns");
}

#[test]
fn a_program_runs_as_the_caller_and_has_the_file() {
    let directory = directory("caller");
    let out = directory.join("wall.json");
    let output = wall(&["-o", out.to_str().unwrap(), "--", "id", "-u"]);
    let user = Command::new("id").arg("-u").output().unwrap();
    assert_eq!(text(&output.stdout), text(&user.stdout));
    // it can be written and removed without root.
    fs::OpenOptions::new().append(true).open(&out).unwrap();
}

#[test]
fn nothing_is_left_when_it_cannot_record() {
    let directory = directory("refused");
    let program = known(&directory);
    let program = program.to_str().unwrap();
    let out = directory.join("wall.json");
    let file = out.to_str().unwrap();
    for (arguments, says) in [
        (
            vec!["-o", file, "--", "./no-such-program"],
            "no-such-program: No such file",
        ),
        (
            vec!["-o", file, "--pid", "999999999"],
            "no process 999999999",
        ),
        (vec!["-o", file], "--pid PID or -- PROGRAM"),
        (
            vec!["-o", file, "--time-limit", "5", "--", "true"],
            "--time-limit does not take 5",
        ),
    ] {
        let output = wall(&arguments);
        assert_eq!(output.status.code(), Some(1), "{arguments:?}");
        assert!(
            text(&output.stderr).contains(says),
            "{}",
            text(&output.stderr)
        );
        assert!(!out.exists(), "{arguments:?}");
    }
    let span = format!("{program}:no_such_function");
    let output = wall(&["-o", file, "--span", &span, "--", program]);
    assert!(text(&output.stderr).contains("has no function no_such_function"));
    fs::write(&out, "mine").unwrap();
    let output = wall(&["-o", file, "--", "true"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&out).unwrap(), "mine");
}

#[test]
fn a_recording_does_not_add_switches_to_a_busy_machine() {
    let directory = directory("busy");
    let out = directory.join("wall.json");
    let threads = 3 * std::thread::available_parallelism().unwrap().get();
    let busy = format!(
        "for i in $(seq {threads}); do timeout 0.5 sh -c 'while :; do :; done' & done; wait"
    );
    let output = wall(&["-o", out.to_str().unwrap(), "--", "sh", "-c", &busy]);
    assert!(output.status.success(), "{}", text(&output.stderr));

    // a recorder that wakes up for each switch takes the CPU, which is a
    // switch again: that was tens of thousands each second on each CPU.
    // the scheduler by itself does a few hundred.
    let profile = read(&out);
    let wall = |track: &&Track| track.name().contains(" wall [");
    let tracks = profile.tracks().iter().filter(wall);
    let stretches: usize = tracks.map(|track| track.samples().len()).sum();
    assert!(
        stretches < threads * 1_000,
        "{stretches} stretches of {threads} busy processes in half a second"
    );
}
