//! Records programs that know what they do, and reads the recordings
//! with the importer of ev-profiler. It needs sudo without a password.

use evp_import::Options;
use evp_model::{Kind, PathId, Profile, Track};
use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

const WALL: &str = env!("CARGO_BIN_EXE_evp-wall");

/// a directory of its own for a test, empty.
fn directory(test: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

/// builds `tests/NAME.c`.
fn built(directory: &Path, name: &str) -> PathBuf {
    built_with(directory, name, &[])
}

fn built_with(directory: &Path, name: &str, flags: &[&str]) -> PathBuf {
    let program = directory.join(name);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/{name}.c"));
    let status = Command::new("cc")
        .args(["-O1", "-g", "-fno-omit-frame-pointer", "-pthread"])
        .args(flags)
        .arg("-o")
        .args([&program, &source])
        .status()
        .unwrap();
    assert!(status.success());
    program
}

/// held while something is recorded. some of the programs take every CPU,
/// and others measure how long they wait.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wall(arguments: &[&str]) -> Output {
    let turn = turn();
    wall_in(&turn, arguments)
}

fn wall_in(_turn: &MutexGuard<'_, ()>, arguments: &[&str]) -> Output {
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
    let program = built(&directory, "known");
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

    // the time at the lock is the sleep of the thread that holds it, and
    // then what it takes to get a CPU, which others can be on.
    let causes = track(&profile, "known causes");
    assert_eq!(causes.total(), main.total());
    let blamed = weight(
        &profile,
        causes,
        &["take", "[woken by holder]", "hold", "usleep"],
    );
    let queued = weight(&profile, causes, &["take", "[waiting for a cpu]"])
        - weight(
            &profile,
            causes,
            &["take", "[woken by holder]", "[waiting for a cpu]"],
        );
    assert!(
        (locked / 10 * 9..locked + locked / 10).contains(&(blamed + queued)),
        "{blamed} ns of {locked} ns have the reason, and {queued} ns were in a queue"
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
    assert!(text(&output.stderr).contains("the program failed (exit status: 3)"));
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
    let who = ["sh", "-c", "id; echo $USER $LOGNAME $HOME"];
    let output = wall(&[&["-o", out.to_str().unwrap(), "--"], &who[..]].concat());
    let user = Command::new(who[0]).args(&who[1..]).output().unwrap();
    assert_eq!(text(&output.stdout), text(&user.stdout));
    // it can be written and removed without root.
    fs::OpenOptions::new().append(true).open(&out).unwrap();
}

#[test]
fn nothing_is_left_when_it_cannot_record() {
    let directory = directory("refused");
    let program = built(&directory, "known");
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
        (vec!["-o", file], "give --pid PID or -- PROGRAM"),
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

#[test]
fn a_program_that_replaces_the_file_gets_no_other() {
    let directory = directory("replaced");
    let out = directory.join("wall.json");
    let secret = directory.join("secret");
    let sudo = |arguments: &[&str]| {
        let output = Command::new("sudo").arg("-n").args(arguments).output();
        text(&output.unwrap().stdout)
    };
    sudo(&[
        "install",
        "-m",
        "600",
        "/dev/null",
        secret.to_str().unwrap(),
    ]);
    let replace = format!("rm {0}; ln -s {1} {0}", out.display(), secret.display());
    let output = wall(&["-o", out.to_str().unwrap(), "--", "sh", "-c", &replace]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let owner = sudo(&["stat", "-c", "%u %s", secret.to_str().unwrap()]);
    sudo(&["rm", "-f", secret.to_str().unwrap()]);
    assert_eq!(owner, "0 0\n", "the program was given a file of root");
}

#[test]
fn a_time_limit_holds_for_a_program_that_never_rests() {
    let directory = directory("limit");
    let out = directory.join("wall.json");
    let pairs = "for i in 1 2 3 4; do timeout 5 yes | tr y n & done > /dev/null 2>&1; wait";
    let arguments = ["--time-limit", "300ms", "--", "sh", "-c", pairs];
    let started = std::time::Instant::now();
    let output = wall(&[&["-o", out.to_str().unwrap()], &arguments[..]].concat());
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(started.elapsed().as_secs() < 20);
    let profile = read(&out);
    let recorded = profile.duration();
    assert!(
        (250_000_000..=301_000_000).contains(&recorded),
        "{recorded} ns"
    );
}

#[test]
fn a_program_that_a_second_thread_runs_has_its_own_time() {
    let directory = directory("replace");
    let out = directory.join("wall.json");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    let output = wall(&["-o", out.to_str().unwrap(), "--", program, "replace"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let profile = read(&out);
    let walls = || {
        let tracks = profile.tracks().iter();
        tracks.filter(|track| track.name().contains(" wall ["))
    };
    // the Firefox Profiler shows no more than one main thread.
    let file = fs::read_to_string(&out).unwrap();
    assert!(walls().count() > 1);
    assert_eq!(file.matches("\"isMainThread\":true").count(), 1);
    let of = |wanted: &[&str]| walls().map(|track| weight(&profile, track, wanted)).sum();
    near("asleep", of(&["usleep"]), 200_000_000);
    let running: u64 = of(&["[on cpu]"]);
    assert!(running < 60_000_000, "{running} ns on a CPU");
}

#[test]
fn nested_calls_are_each_their_own() {
    let directory = directory("nested");
    let out = directory.join("wall.json");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    let span = format!("{program}:nested");
    let arguments = ["--span", &span, "--", program, "nested"];
    let output = wall(&[&["-o", out.to_str().unwrap()], &arguments[..]].concat());
    assert!(output.status.success(), "{}", text(&output.stderr));
    let profile = read(&out);
    let spans: Vec<_> = profile.tracks().iter().flat_map(Track::spans).collect();
    // the kernel follows the return of 64 nested calls, the outer ones.
    // the inner ones are left out, and then there is the single call.
    assert_eq!(spans.len(), 65);
    let outside = spans.iter().filter(|span| span.depth == 0);
    assert_eq!(outside.count(), 2);
    assert!(text(&output.stderr).contains("36 calls of a span function"));
}

#[test]
fn a_sleep_is_not_for_the_thread_that_ends_the_last_one() {
    let directory = directory("signal");
    let out = directory.join("wall.json");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    let output = wall(&["-o", out.to_str().unwrap(), "--", program, "signal"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let profile = read(&out);
    let causes = profile
        .tracks()
        .iter()
        .find(|track| track.name().contains("sleeper causes ["));
    let blamed = causes.map_or(0, |track| {
        weight(&profile, track, &["[later woken by cases]"])
    });
    assert_eq!(blamed, 0);
}

#[test]
fn a_file_that_is_replaced_while_it_runs_gives_the_old_names() {
    let directory = directory("rebuilt");
    let out = directory.join("wall.json");
    // at an address below 4 GiB, which /proc writes in two ways.
    let program = built_with(&directory, "cases", &["-no-pie"]);
    let other = built(&directory, "known");
    let script = format!(
        "{0} spin & sleep 0.1; mv {1} {0}; wait",
        program.display(),
        other.display()
    );
    let output = wall(&["-o", out.to_str().unwrap(), "--", "sh", "-c", &script]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let profile = read(&out);
    let samples = track(&profile, "cases cpu samples");
    let spinning = weight(&profile, samples, &["spin", "main"]);
    assert!(spinning > 250, "{spinning} samples in spin");
}

#[test]
fn a_program_may_map_more_files_than_are_open_by_default() {
    let directory = directory("files");
    let out = directory.join("wall.json");
    let cases = built(&directory, "cases");
    // 1,100 programs, each a file of its own, and then the one to name.
    let script = format!(
        "ulimit -n; for i in $(seq 1100); do cp /bin/true t$i; ./t$i; rm t$i; done; {} spin",
        cases.display()
    );
    let limit = Command::new("sh").args(["-c", "ulimit -n"]).output();
    let run = format!("cd {}; {script}", directory.display());
    let output = wall(&["-o", out.to_str().unwrap(), "--", "sh", "-c", &run]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), text(&limit.unwrap().stdout));
    let profile = read(&out);
    let samples = track(&profile, "cases cpu samples");
    let spinning = weight(&profile, samples, &["spin", "main"]);
    assert!(spinning > 250, "{spinning} samples in spin");
}

#[test]
fn a_wait_for_another_process_is_what_that_one_did() {
    let directory = directory("network");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    for how in ["pid", "follow", "alone"] {
        let out = directory.join(format!("{how}.json"));
        let mut server = Command::new(program)
            .arg("serve")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut port = String::new();
        let mut says = BufReader::new(server.stdout.take().unwrap());
        says.read_line(&mut port).unwrap();
        let pid = server.id().to_string();
        let mut arguments = vec!["-o", out.to_str().unwrap()];
        match how {
            "pid" => arguments.extend(["--pid", &pid]),
            "follow" => arguments.push("--follow"),
            _ => (),
        }
        arguments.extend(["--", program, "ask", port.trim()]);
        let output = wall(&arguments);
        let _ = server.kill();
        server.wait().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert!(!text(&output.stderr).contains("failed"));

        let profile = read(&out);
        let causes = track(&profile, "cases causes");
        let waker = match how {
            "pid" | "follow" => vec!["ask", "[woken by server]", "serve", "do_nanosleep"],
            _ => vec!["ask", "[woken by server, not recorded]"],
        };
        let blamed = weight(&profile, causes, &waker);
        assert!(
            (100_000_000..150_000_000).contains(&blamed),
            "{how}: {blamed} ns of 20 answers that take 5 ms, {waker:?}"
        );
        let told = format!("server ({pid})");
        assert_eq!(text(&output.stderr).contains(&told), how == "follow");
    }
}

#[test]
fn the_first_request_goes_through_all_threads_of_a_server() {
    let directory = directory("pool");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    for how in ["pid", "follow"] {
        let out = directory.join(format!("{how}.json"));
        let mut server = Command::new(program)
            .arg("pool")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut port = String::new();
        let mut says = BufReader::new(server.stdout.take().unwrap());
        says.read_line(&mut port).unwrap();
        let pid = server.id().to_string();
        let mut arguments = vec!["-o", out.to_str().unwrap()];
        match how {
            "pid" => arguments.extend(["--pid", &pid]),
            _ => arguments.push("--follow"),
        }
        arguments.extend(["--", program, "ask", port.trim(), "1"]);
        let output = wall(&arguments);
        let _ = server.kill();
        server.wait().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        let profile = read(&out);
        let causes = track(&profile, "cases causes");
        let first = ["ask", "[woken by worker]", "[woken by acceptor]"];
        near(how, weight(&profile, causes, &first), 20_000_000);
    }
}

#[test]
fn a_lock_of_the_kernel_is_no_reason_to_follow() {
    let directory = directory("share");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    let file = directory.join("shared");
    let file = file.to_str().unwrap();
    let turn = turn();
    // more than there are CPUs, as one that runs waits without a sleep.
    let others = [0; 8].map(|_| {
        let mut other = Command::new(program);
        other.args(["share", file, "1500"]).spawn().unwrap()
    });
    let out = directory.join("wall.json");
    let output = wall_in(
        &turn,
        &[
            "-o",
            out.to_str().unwrap(),
            "--follow",
            "--",
            program,
            "share",
            file,
            "300",
        ],
    );
    for mut other in others {
        assert!(other.wait().unwrap().success());
    }
    assert!(output.status.success(), "{}", text(&output.stderr));
    // the others did end waits of this one.
    let profile = read(&out);
    let causes = track(&profile, "cases causes");
    let blamed = weight(&profile, causes, &["[woken by cases, not recorded]"]);
    assert!(blamed > 10_000_000, "{blamed} ns");
    let says = text(&output.stderr);
    assert!(!says.contains("followed"), "{says}");
}

#[test]
fn a_timer_is_not_for_the_thread_that_serves_it() {
    let directory = directory("timeouts");
    let out = directory.join("wall.json");
    let program = built(&directory, "cases");
    let program = program.to_str().unwrap();
    let output = wall(&["-o", out.to_str().unwrap(), "--", program, "timeouts"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let profile = read(&out);
    let waited = weight(&profile, track(&profile, "listener wall"), &["listener"]);
    assert!(waited > 800_000_000, "{waited} ns of 300 waits of 3 ms");
    // the others send over the loopback device meanwhile, and serve the
    // timers that are due on their CPU as well.
    let of_listener = |track: &&Track| track.name().contains("listener");
    let tracks = profile.tracks().iter().filter(of_listener);
    let blamed: u64 = tracks
        .map(|track| weight(&profile, track, &["[woken by chatter]"]))
        .sum();
    assert_eq!(blamed, 0, "ns of {waited}");
}

#[test]
fn a_process_that_has_ended_does_not_keep_others_from_it() {
    let directory = directory("ended");
    let program = built(&directory, "cases");
    let mut ended = Command::new("true").spawn().unwrap();
    ended.wait().unwrap();
    let ended = ended.id().to_string();
    // it must not have to wait while the program runs.
    let turn = turn();
    let mut runs = Command::new(&program).arg("spin").spawn().unwrap();
    let pid = runs.id().to_string();
    let out = directory.join("wall.json");
    let both = wall_in(
        &turn,
        &["-o", out.to_str().unwrap(), "--pid", &ended, "--pid", &pid],
    );
    runs.wait().unwrap();
    assert!(both.status.success(), "{}", text(&both.stderr));
    assert!(text(&both.stderr).contains(&format!("there is no process {ended}")));
    let profile = read(&out);
    assert!(track(&profile, "cases wall").samples().len() > 1);

    let out = directory.join("none.json");
    let none = wall_in(&turn, &["-o", out.to_str().unwrap(), "--pid", &ended]);
    assert!(!none.status.success());
    assert!(!out.exists());
}

#[test]
fn a_thread_is_no_process() {
    let directory = directory("thread");
    let program = built(&directory, "cases");
    let turn = turn();
    let mut runs = Command::new(program).arg("signal").spawn().unwrap();
    let pid = runs.id().to_string();
    let threads = format!("/proc/{pid}/task");
    let thread = loop {
        let threads = fs::read_dir(&threads).unwrap();
        let mut names = threads.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        if let Some(thread) = names.find(|name| *name != pid) {
            break thread;
        }
    };
    let out = directory.join("wall.json");
    let output = wall_in(&turn, &["-o", out.to_str().unwrap(), "--pid", &thread]);
    runs.wait().unwrap();
    assert!(!output.status.success());
    let says = format!("{thread} is a thread. Its process is {pid}");
    assert!(
        text(&output.stderr).contains(&says),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn the_firefox_profiler_has_what_it_needs() {
    let directory = directory("firefox");
    let program = built(&directory, "known");
    let out = directory.join("wall.json");
    let output = wall(&["-o", out.to_str().unwrap(), "--", program.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let file = fs::read_to_string(&out).unwrap();
    // it goes by the version where ev-profiler goes by the members. from
    // 60 on the tables are shared, and it reads each of these.
    assert!(file.contains("\"preprocessedProfileVersion\":60,"));
    for table in ["sources", "nativeSymbols"] {
        assert!(
            file.contains(&format!("\"{table}\":{{\"length\":")),
            "{table}"
        );
    }
    let threads: Vec<&str> = file.split("{\"name\":\"").skip(1).collect();
    let threads: Vec<&str> = threads
        .into_iter()
        .filter(|thread| thread.contains("\"samples\":"))
        .collect();
    assert!(threads.len() > 4, "{} tracks", threads.len());
    for thread in &threads {
        for member in ["registerTime", "pausedRanges", "weight"] {
            assert!(thread.contains(&format!("\"{member}\":")), "{member}");
        }
    }
    // of several main threads in a process it shows the last one only.
    let main = threads
        .iter()
        .filter(|thread| thread.contains("\"isMainThread\":true"));
    let main: Vec<&&str> = main.collect();
    assert_eq!(main.len(), 1);
    assert!(main[0].starts_with("known wall\""));
    // it ends the time line here, and not where the last stretch begins.
    let number = |text: &str| -> f64 {
        let end = text.find([',', ']']).unwrap();
        text[..end].parse().unwrap()
    };
    let (_, end) = file.split_once("\"profilingEndTime\":").unwrap();
    let (_, from) = main[0].split_once("\"time\":[").unwrap();
    let (_, weights) = main[0].split_once("\"weight\":[").unwrap();
    let (weights, _) = weights.split_once(']').unwrap();
    let lived: f64 = weights
        .split(',')
        .map(|weight| weight.parse::<f64>().unwrap())
        .sum();
    assert!(number(end) + 0.001 > number(from) + lived);

    // the file of a function is in a table of its own.
    let profile = read(&out);
    let main = track(&profile, "known wall");
    let files = |path| {
        let leaf = profile.leaf(path).unwrap();
        let callers = profile.callers(path);
        let mut all = std::iter::once(leaf).chain(callers);
        all.any(|id| profile.symbol(id).file.ends_with("known.c"))
    };
    assert!(main.samples().iter().any(|sample| files(sample.path)));
}
