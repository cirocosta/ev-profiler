# Recording with xctrace and perf

This file describes how the old profiler recorded a program: which
subprocesses it started, with which arguments, what it wrote to disk, and
what it did when something failed. The charter keeps recording as a front
end over `xctrace` (macOS) and `perf` (Linux), so the command lines and
the failure rules below are behavior to carry over unless a rule is listed
under "Weaknesses and open questions".

Sources: `src/capture.rs`, `src/capture/tests.rs`, `src/open.rs`,
`src/import/instruments/export.rs` in the old crate. The command line
that leads here is described in `cli-old.md`.

In examples, `ID` stands for `NANOS-PID`: the wall-clock time in
nanoseconds since the Unix epoch when the recording was requested, a
hyphen, and the profiler's process id. Example:
`1766188800123456789-4242`.

## 1. What a recording request contains

| Input | Meaning |
| --- | --- |
| command | The target program and its arguments, as a list of native strings. |
| output | Optional path for the saved recording. |
| duration | Optional recording time limit in whole seconds. |
| view request | What to do with the result: window, summary, screenshot, report, with optional track, range and baseline. |

The recorder launches the target itself. It cannot attach to a process
that already runs.

## 2. Order of checks before anything is launched

**RECORD-1** The steps run in this order. A failure at any step ends the
request, and no later step runs.

| Step | Check | Rule |
| --- | --- | --- |
| 1 | The report directory or screenshot path of the view request does not exist. | `cli-old.md` CLI-70 |
| 2 | The baseline is read completely. | CLI-71 |
| 3 | The baseline track selection is resolved. | CLI-72 |
| 4 | The baseline can be compared with what this platform records. | RECORD-40 to RECORD-45 |
| 5 | The output path differs from the report or screenshot path. | CLI-75 |
| 6 | The command is present. | RECORD-2 |
| 7 | The platform supports recording and the duration. | RECORD-3 to RECORD-5 |
| 8 | The output path is acceptable. | RECORD-6 to RECORD-11 |
| 9 | The scratch directory is created. | RECORD-12 |

**RECORD-2** The command must have at least one argument and its first
argument must not be empty. Otherwise the error is
`record needs a command`.

**RECORD-3** Recording is available on macOS and Linux only. On any other
system the error is
`record requires macOS with Xcode or Linux with perf`. The choice is made
when the profiler is built.

**RECORD-4** A duration on Linux is refused before launch with
`--duration requires macOS. perf records until the command exits`.

**RECORD-5** A duration of zero is refused with
`--duration needs a positive number of seconds`.

Pinned by a test: an empty command, a command whose first argument is
empty, and a zero duration all fail without launching anything.

## 3. Output path

**RECORD-6** The recording's extension is fixed by the platform: `trace`
on macOS, `perf` on Linux.

**RECORD-7** Without an output path the recording is named
`profile-ID.EXT` in the current working directory. Pinned by a test: with
id `test-id` the path is the working directory joined with
`profile-test-id.trace` or `profile-test-id.perf`.

**RECORD-8** A given output path must end in exactly the platform's
extension. The comparison is case sensitive. Otherwise the error is
`--output needs a new .trace path` or `--output needs a new .perf path`.
Pinned: `perf.data` is refused on Linux.

**RECORD-9** The output path must not exist. The path is first made
absolute against the working directory without resolving symbolic links.
If anything is found at that path without following a final symbolic
link, the error is `PATH already exists`. This covers files, directories
and dangling symbolic links. The reasons given in the old code: an
existing directory makes `xctrace` pick a nested file name, and a
recorder must not follow a link to a new file.

**RECORD-10** The parent directory of the output path must exist and be a
directory. It is resolved to its canonical form. A parent that cannot be
resolved fails with `PARENT: SYSTEM ERROR`. A parent that is not a
directory fails with `DIR is not a directory`.

**RECORD-11** The path used from here on, and printed, is the canonical
parent directory joined with the file name.

Note: the path is checked but not reserved. See the weaknesses.

## 4. Scratch directory

**RECORD-12** Before launch the profiler creates a private scratch
directory beside the output: same parent directory, name `.profiler-ID`.
On Unix its permissions are 0700. Its parents are not created. A failure
gives `SCRATCH: SYSTEM ERROR`.

**RECORD-13** The scratch directory holds the recorder's configuration
(macOS) or the raw samples (Linux). It is placed beside the output so
that the final file can be published without crossing file systems.

**RECORD-14** When the recording ends, in success or failure, the
profiler removes the scratch directory only if it is empty. A directory
that still holds a kept raw recording stays (RECORD-33).

**RECORD-15** After the scratch directory exists and before the recorder
starts, one line goes to standard error: `recording to PATH`.

## 5. How the target command is passed

**RECORD-16** The target's arguments are appended to the recorder's
argument list one for one, after a literal `--`. No shell is involved.
Nothing is quoted, split, joined or expanded. Empty arguments, spaces,
`--help`, a nested `--` and `;` reach the target unchanged.

Pinned by a test. For the command

```text
"./a program"  "--help"  "--"  "hello world"  ""  "a;b"
```

the `xctrace` argument list ends with

```text
--time-limit 3s --launch -- "./a program" --help -- "hello world" "" "a;b"
```

and the `perf record` argument list ends with

```text
-o "raw data" -- "./a program" --help -- "hello world" "" "a;b"
```

(quotes mark argument boundaries here; they are not part of the
arguments).

**RECORD-17** The recorder and the target run in the profiler's working
directory with the profiler's environment, except for RECORD-20. They
inherit the profiler's standard input, standard output and standard
error.

## 6. macOS: xctrace

**RECORD-18** The profiler writes `SCRATCH/options.json` with exactly
this content, no trailing newline:

```json
{"Points of Interest":{"excludeOSLogs":true}}
```

The stock template also collects OS logs, which are never imported. A
write failure gives `SCRATCH/options.json: SYSTEM ERROR` and nothing is
launched.

**RECORD-19** The profiler runs one subprocess and waits for it. The
program is `/usr/bin/xcrun`. The arguments are, in order:

```text
xctrace record --no-prompt --template "Time Profiler"
  --output OUTPUT
  --recording-options SCRATCH/options.json
  --target-stdin - --target-stdout -
  [--time-limit Ns]
  --launch -- COMMAND [ARGS...]
```

`--time-limit` is present only when a duration was given. `N` is the
whole number of seconds followed by the letter `s`, for example `3s`.
Pinned by a test: without a duration the argument list has no
`--time-limit`.

**RECORD-20** If the environment variable `DEVELOPER_DIR` is not set and
`/Applications/Xcode.app/Contents/Developer/usr/bin/xctrace` is a file,
the subprocess gets
`DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`. A
`DEVELOPER_DIR` the user set is left alone. The same rule applies to the
export subprocess of RECORD-25.

**RECORD-21** `options.json` is removed as soon as `xctrace` returns,
whatever the result.

**RECORD-22** If `/usr/bin/xcrun` cannot be started the error is
`cannot launch xcrun xctrace (SYSTEM ERROR)`.

**RECORD-23** If `xctrace` exits with a failure status and a directory
exists at the output path, the recording is kept and the error is

```text
xctrace record failed (STATUS). Try profiler load 'OUTPUT' --summary
```

Each single quote inside OUTPUT is written as `'\''` so that the hint can
be pasted into a shell. The trace may be incomplete. The profiler does
not open it in this run. Pinned by a test: with exit status 54 and output
`.` the message contains the status text and
`profiler load '.' --summary`.

**RECORD-24** If `xctrace` exits with a failure status and no directory
exists at the output path, the error is
`xctrace record failed (STATUS). Check the command, Xcode and profiling permissions`.
If `xctrace` exits with success and no directory exists at the output
path, the error is `xctrace did not save OUTPUT`.

**RECORD-25** After a successful recording the profiler imports the trace
by running a second subprocess, `/usr/bin/xcrun` with the arguments

```text
xctrace export --input OUTPUT --xpath '/trace-toc/run/data/table[@schema="time-profile"]'
```

(the xpath is one argument; the quotes are not part of it). Standard
input is closed, standard output is captured, standard error is
discarded. The captured XML is limited to 256 MiB. The export must finish
within 120 seconds, or the subprocess is killed and the error is
`Instruments export timed out after 120 seconds`. A failure status gives
`xctrace export failed (STATUS), check Xcode and try ...` followed by a
manual export command. Every import error is prefixed with `OUTPUT: `.

**RECORD-26** An import failure after a successful recording leaves the
`.trace` on disk and returns the import error. The error does not repeat
the `profiler load` hint of RECORD-23.

**RECORD-27** Only the profiler's view of `xctrace` decides the outcome.
The target program's own exit status is not read and not reported.

## 7. Linux: perf

**RECORD-28** The profiler runs `perf record` and waits for it. The
program `perf` is found through `PATH`. The arguments are, in order:

```text
perf record -e cpu-clock:u -F 99 --call-graph dwarf -o SCRATCH/perf.data -- COMMAND [ARGS...]
```

The event is the software clock in user space only. The frequency is
fixed at 99 samples per second. Stacks are unwound from DWARF
information. `perf` records until the command exits.

**RECORD-29** If `perf` cannot be started the error is
`cannot launch perf record (SYSTEM ERROR). Install Linux perf`.

**RECORD-30** When `perf record` returns, with any status, the profiler
looks at `SCRATCH/perf.data`. If it is not a regular file of non-zero
size, the profiler removes it if present and fails with
`perf record produced no data (STATUS). Check the command and profiling permissions`.

**RECORD-31** Otherwise the profiler exports the samples as text with a
second subprocess, whatever the status of `perf record` was:

```text
perf script --ns -i SCRATCH/perf.data -F comm,pid,tid,cpu,time,event,ip,sym,dso
```

Standard input is closed, standard output is captured, standard error is
inherited. The field list is `comm,pid,tid,cpu,time,event,ip,sym,dso` and
timestamps have nanosecond digits (`--ns`). Pinned by a test: this
command, with `perf.data` as the input and ` > perf.txt` appended, is
character for character the export hint the importer prints for a raw
`perf.data` file:
`perf script --ns -i perf.data -F comm,pid,tid,cpu,time,event,ip,sym,dso > perf.txt`.

**RECORD-32** The export is accepted only if all of these hold. The first
failure gives the listed message.

| Condition | Message |
| --- | --- |
| `perf script` could be started | `cannot launch perf script (SYSTEM ERROR)` |
| its output could be read and is at most 256 MiB | `cannot read profile (...)` or `profile exceeds 268435456 bytes`; the subprocess is killed |
| it exited with success | `perf script failed (STATUS)` |
| its output is not empty | `no perf samples. Try a longer workload` |
| the output parses as perf script text with at least one sample | the importer's message, for example `expected a UTF-8 recording or gzip export`, `no perf samples. Export with ...`, or `expected a timestamped perf event and IP, symbol, image on line N. Export with ...` |

**RECORD-33** If the export is not accepted, nothing is published at the
output path, the raw recording is kept, and the error is the message of
RECORD-32 followed by

```text
. perf record returned STATUS. Raw recording at SCRATCH/perf.data
```

Pinned by a test with three bad exports (invalid UTF-8, a comment line
only, a malformed stack line reported as `line 2`): each error names the
raw recording, the raw file is untouched and the output path does not
exist.

**RECORD-34** An accepted export is published as the output file with
the exact bytes `perf script` printed. The profiler first writes the
complete text to a new file `SCRATCH/perf.perf` with permissions 0600 and
flushes it to disk. It then creates the output path as a hard link to
that file and removes the scratch name. The output therefore appears
complete or not at all, and has permissions 0600.

**RECORD-35** Publishing never replaces a file. If something exists at
the output path at that moment, the link fails, the error is
`OUTPUT: SYSTEM ERROR` wrapped as in RECORD-33, the existing file is
unchanged and the raw recording is kept. Pinned by a test.

**RECORD-36** After a successful publish the raw `perf.data` is removed.

**RECORD-37** If the export was published but `perf record` had exited
with a failure status, the recording is kept and the error is
`perf record failed (STATUS). Try profiler load OUTPUT`. This is the case
of a workload that fails after producing useful samples. Pinned by a
test: the saved file loads as a valid profile and the raw file is gone.
Unlike RECORD-23, OUTPUT is not quoted for a shell here.

**RECORD-38** If both subprocesses succeed, the parsed profile is the
result. It is the same profile that loading the published file gives.
Pinned by a test that compares the two.

Each sample counts as one, whatever period `perf` reports. The saved
tracks have the unit "samples" and carry the event name as `perf script`
printed it.

## 8. After the recording

**RECORD-39** A successful recording is handed to the same view code as
an opened file, with the saved path as its name: window on macOS, text
summary on Linux by default, or the summary, screenshot or report that
was asked for. A stack comparison then runs its full checks against the
baseline, including the choice of baseline track by thread name
(`cli-old.md` CLI-40).

## 9. Baseline compatibility check before recording

This check exists so that a long workload is not run when its result
could never be compared with the given baseline.

**RECORD-40** The baseline must be a stack profile. A frame log fails
with `cannot compare a stack profile with a frame log`.

**RECORD-41** The view request must be a report. Otherwise the error is
`compare stack profiles with --report DIR --compare BEFORE`.

**RECORD-42** A baseline track is a candidate when it matches what the
platform's recorder produces:

| Platform | A candidate track is |
| --- | --- |
| macOS | sampled at instants, weighted in time, with no perf event |
| Linux | sampled at instants, weighted in samples, with perf event `cpu-clock:u` or `cpu-clock` |
| other | never a candidate |

**RECORD-43** With a baseline track selection, only that track is
examined. A selection outside the baseline's tracks fails with
`--baseline-track must be in 1..=COUNT`. Without a selection all tracks
are examined. If no track is a candidate the error is
`comparison needs the same track kind and weight unit, and the same event for perf`.

Pinned by a test, with a folded-stacks baseline and with a perf baseline
whose event is `cycles:u`, each having one track: no selection and
selection 1 give the `same track kind` message; selection 2 and the list
`1,2` give `--baseline-track must be in 1..=1`. The target is never run
and no report directory is created.

**RECORD-44** On Linux a baseline event of `cpu-clock` without modifiers
passes this check, while `cpu-clock:k` and `cycles:u` do not. The exact
match of event and modifiers is left to the comparison after recording,
which requires equal event names. Pinned by a test: of four baseline
tracks with events `cpu-clock:u`, `cpu-clock`, `cpu-clock:k`, `cycles:u`,
the first two are candidates; and after recording, a `cpu-clock:u` track
does not compare with the `cpu-clock` track. This is surprising: such a
baseline lets the workload run and can still fail afterwards.

**RECORD-45** Several candidate tracks are accepted at this point. The
thread is chosen after recording. A requested time range is checked
against the first candidate, since all candidates share the recording
clock: a range that clips to nothing fails with
`--range-ms is outside the recording`. Pinned by a test: a baseline with
two candidate tracks and one byte-weighted track passes with no
selection, passes with a candidate selected and a range that overlaps
the recording (the end is clipped), fails when the byte-weighted track
is selected, and fails with a `--range-ms` message for a range that
starts at the end of the recording.

## 10. Interruption and signals

**RECORD-46** The old profiler installs no signal handlers and has no
code for interruption. What happens on Ctrl-C follows from the defaults
of the operating system: the profiler, the recorder and the target are in
one foreground process group and all receive the signal. The profiler
ends at once. It does not wait for the recorder, does not import, does
not print the saved path again, and does not remove the scratch
directory or `options.json`. Whether a usable recording is saved depends
on the recorder alone. No test covers this.

## 11. What is printed

| When | Stream | Text |
| --- | --- | --- |
| before launch | standard error | `recording to PATH` |
| during recording | both, inherited | whatever the recorder and the target print |
| after success, Linux default | standard output | the text summary of the recording |
| after success, macOS default | - | a window opens |
| on failure | standard error | `Error: "MESSAGE"`, exit status 1 |

## Weaknesses and open questions

Missing capabilities:

1. No attach to a running process. `xctrace record --attach` and
   `perf record -p` are not reachable. The charter's milestone 2 lists
   attach.
2. No control of the sampling rate. Linux is fixed at 99 Hz. macOS uses
   the template's default.
3. No choice of what is recorded. Linux is fixed to `cpu-clock:u`: user
   space only, no kernel frames, no hardware events, no off-CPU time.
   macOS is fixed to the Time Profiler template.
4. No choice of threads or processes. Both recorders record the whole
   launched process tree as they see fit, and selection happens only
   afterwards by track number. There is no system-wide recording.
5. No duration on Linux, although `perf record` can be stopped by a
   signal after a time. `--duration` is refused instead of implemented.
6. No choice of stack unwinding on Linux. `--call-graph dwarf` makes
   large raw files and needs debug information; frame pointers and LBR
   are not offered.
7. No environment or working directory options for the target, and no
   way to keep the target's output apart from the profiler's.
8. The raw `perf.data` is deleted after a good export. A user who wants
   to run other `perf` tools on it cannot keep it.

Unsafe or surprising behavior:

9. The output path is checked but not reserved (RECORD-9). On macOS
   `xctrace` creates the bundle itself, so a path that appears between
   the check and the launch is handled by `xctrace`, not by the profiler.
   Linux is safe at publish time (RECORD-35) but only finds out after the
   whole workload ran.
10. Interruption is not handled (RECORD-46). Ctrl-C is the normal way to
    stop a long-running target, and it is exactly the case in which the
    profiler leaves a scratch directory behind and gives no hint about
    the saved recording.
11. The exit status is 1 for every failure, and a failed recorder with a
    saved recording looks the same to a caller as one with nothing saved
    (RECORD-23, RECORD-37). The target's exit status is lost on both
    platforms.
12. The recovery hints differ: RECORD-23 quotes the path for a shell and
    adds `--summary`, RECORD-37 does neither, and RECORD-26 gives no hint.
13. The `.trace` bundle is created by `xctrace` with its own default
    permissions, while the Linux output is 0600. The private scratch
    directory does not protect the result on macOS.
14. `options.json` is written with default permissions inside the 0700
    directory. This is harmless but inconsistent with the 0600 used on
    Linux.
15. The Linux baseline check accepts a `cpu-clock` baseline that can
    still fail after the recording (RECORD-44).
16. `DEVELOPER_DIR` is forced to `/Applications/Xcode.app` when unset
    (RECORD-20). A user who selected another Xcode with `xcode-select`
    gets the one in `/Applications` instead.
17. The macOS import has a fixed 120 second limit and a 256 MiB limit on
    the exported XML. A long recording can be saved and then fail to
    open, with no way to raise either limit.
18. The xpath of RECORD-25 selects the time-profile table of every run in
    the trace. The old importer then refuses more than one table. A
    `.trace` with several runs cannot be opened.
19. On Linux, samples are counted once each and the event period is
    ignored. This is correct for a fixed-frequency clock event and wrong
    for anything else, which matters as soon as the event becomes a
    choice.

Open questions:

20. What `xctrace` does with the target when `--time-limit` expires. The
    old help text says the limit does not bound the program's run time.
    The old code does not check, and no test covers it.
21. Whether `xctrace` exit status reflects the target's exit status. The
    old code treats any failure status the same way.
22. Whether `--target-stdin -` and `--target-stdout -` behave the same
    when the profiler's own standard streams are pipes rather than a
    terminal.
23. Whether the recorder should be told to stop, and the profiler wait
    and import, when the user interrupts. This is the behavior the
    charter's "failures that keep the saved recording" suggests.
