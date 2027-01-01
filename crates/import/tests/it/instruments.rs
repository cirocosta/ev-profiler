//! Instruments Time Profiler XML, written by hand in the layout that
//! `xctrace export` gives.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, PathId, Profile, Track, Unit};
use std::fmt::Write;
use std::time::{Duration, Instant};

/// One complete row, as `xctrace export` writes it.
const ROW: &str = r#"<row>
  <sample-time id="1" fmt="00:00.000.001">9007199254740993</sample-time>
  <thread id="2" fmt="Main (0x1) (demo, pid: 6)">
    <tid id="3">1</tid><process id="4" fmt="demo (6)"><pid id="5">6</pid></process>
  </thread>
  <process ref="4"/><core id="6">0</core><thread-state id="7">Running</thread-state>
  <weight id="8" fmt="1.00 ms">1000001</weight>
  <tagged-backtrace id="9">
    <frame id="10" name="paint&lt;T&gt;" addr="0x123">
      <binary id="11" name="demo" path="/private/bin/demo"/>
      <source line="8"><path id="12">/private/src/a&amp;b.rs</path></source>
    </frame>
    <frame ref="10"/>
    <frame id="13" name="start">
      <binary ref="11"/><source line="20"><path ref="12"/></source>
    </frame>
  </tagged-backtrace>
</row>"#;

/// Two more rows, which follow [`ROW`] and refer to what it defines. The
/// first has an earlier time, the second another thread.
const MORE: &str = r#"<row><sample-time>9007199254740992</sample-time><thread ref="2"/>
  <weight ref="8"/><tagged-backtrace ref="9"/></row>
<row><sample-time ref="1"/><thread fmt="渲染 &amp; UI"><process ref="4"/></thread>
  <weight>42</weight><tagged-backtrace ref="9"/></row>"#;

/// A frame that has only an address, and a row with a `sentinel` where
/// its backtrace would be.
const BARE: &str = r#"<row><sample-time>2</sample-time><thread id="23"><process fmt="demo"/><tid>5</tid></thread>
  <sentinel/><weight>2</weight>
  <tagged-backtrace><frame addr="0x123"/></tagged-backtrace></row>
<row><sample-time>4</sample-time><thread ref="23"/>
  <weight>3</weight><sentinel/></row>"#;

/// Every element that can be defined, and a reference to each.
const REFS: &str = r#"<row>
  <sample-time id="1">10</sample-time>
  <thread id="2" fmt="T"><tid id="3">7</tid><process id="4" fmt="P (9)"><pid id="5">9</pid></process></thread>
  <weight id="6">3</weight>
  <tagged-backtrace id="7"><backtrace id="8">
    <frame id="9" name="f"><binary id="10" name="bin"/><source id="11"><path id="12">/s/f.c</path></source></frame>
  </backtrace></tagged-backtrace>
</row>
<row>
  <sample-time ref="1"/>
  <thread id="20" fmt="U"><tid ref="3"/><process id="21" fmt="Q"><pid ref="5"/></process></thread>
  <weight ref="6"/>
  <tagged-backtrace><backtrace ref="8"/></tagged-backtrace>
</row>
<row>
  <sample-time ref="1"/><thread id="22" fmt="V"><process ref="4"/></thread><weight ref="6"/>
  <backtrace>
    <frame ref="9"/>
    <frame id="30" name="g"><binary ref="10"/><source ref="11"/></frame>
    <frame id="31" name="h"><source><path ref="12"/></source></frame>
  </backtrace>
</row>
<row><sample-time ref="1"/><thread ref="2"/><weight ref="6"/><tagged-backtrace ref="7"/></row>
<row><sample-time ref="1"/><thread ref="2"/><weight ref="6"/><sentinel id="40"/></row>
<row><sample-time ref="1"/><thread ref="2"/><weight ref="6"/><sentinel ref="40"/></row>"#;

fn document(nodes: &str) -> String {
    format!("<?xml version=\"1.0\"?>\n<trace-query-result>\n{nodes}\n</trace-query-result>\n")
}

/// One table as the export writes it: the schema with its columns and
/// then the rows.
fn node(schema: &str, rows: &str) -> String {
    format!(
        "<node xpath='//trace-toc[1]/run[1]/data[1]/table[17]'><schema name=\"{schema}\">\
         <col><mnemonic>time</mnemonic><name>Sample Time</name></col></schema>\n{rows}\n</node>"
    )
}

/// A Time Profiler table. Its first row starts on line 4.
fn table(rows: &str) -> String {
    document(&node("time-profile", rows))
}

/// A row with a time, a thread of its own and a weight of 1, then
/// `columns`.
fn row(columns: &str) -> String {
    format!("<row><sample-time>1</sample-time><thread fmt=\"t\"/><weight>1</weight>{columns}</row>")
}

/// A row whose stack is these frames.
fn stack(frames: &str) -> String {
    row(&format!("<backtrace>{frames}</backtrace>"))
}

fn read(text: &str) -> Result<Profile, ImportError> {
    decode_as(Format::Instruments, text.as_bytes(), Limits::default())
}

/// What a failed import says, without the format in front.
fn error(text: &str) -> String {
    let message = read(text).unwrap_err().to_string();
    message.strip_prefix("instruments: ").unwrap().to_owned()
}

fn names(p: &Profile, path: PathId) -> Vec<&str> {
    p.frames(path).iter().map(|&s| &*p.symbol(s).name).collect()
}

fn rows<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, Vec<&'a str>, u64)> {
    t.samples()
        .iter()
        .map(|s| (s.at, names(p, s.path), s.weight))
        .collect()
}

fn symbols(p: &Profile) -> Vec<(&str, &str, &str, u32)> {
    p.symbols()
        .iter()
        .map(|s| (&*s.name, &*s.module, &*s.file, s.line))
        .collect()
}

fn track_names(p: &Profile) -> Vec<&str> {
    p.tracks().iter().map(Track::name).collect()
}

/// `text` with one occurrence of `from` replaced.
fn change(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    text.replace(from, to)
}

const NOTE: &str = "Time Profiler assigns a statistical weight to each point sample.";
const UNRESOLVED: &str = "a ref to an id that is not defined, or that another element defined";
const CONFLICT: &str = "an element with a ref has other attributes or content";
const EXPORT: &str = "xcrun xctrace export --input FILE.trace --xpath \
     '/trace-toc/run[@number=\"1\"]/data/table[@schema=\"time-profile\"]' --output profile.xml";

// ---- a row becomes a record ----

#[test]
fn xml_the_complete_row_becomes_one_point() {
    let p = decode("capture.xml", table(ROW).as_bytes(), &Options::default()).unwrap();
    assert_eq!(p.format(), "instruments");
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        (t.name(), t.kind(), t.unit(), t.event()),
        ("Main (0x1) (demo, pid: 6)", Kind::Points, Unit::Time, None)
    );
    // 2^53 + 1 stays exact.
    assert_eq!((p.origin(), p.duration()), (9_007_199_254_740_993, 1));
    // outermost first, and the repeated frame stays.
    assert_eq!(
        rows(&p, t),
        [(0, vec!["start", "paint<T>", "paint<T>"], 1_000_001)]
    );
    // the binary is the module and the source is the file,
    // both without directories. the line is not part of the symbol.
    assert_eq!(
        symbols(&p),
        [
            ("paint<T>", "demo", "a&b.rs", 0),
            ("start", "demo", "a&b.rs", 0)
        ]
    );
    // every import of a time profile has this note.
    assert_eq!(p.notes(), [NOTE]);
    // the track says which thread it is. the `(6)` that ends the name
    // of the process is its id and is left out.
    let thread = t.thread();
    assert_eq!(
        (thread.pid, thread.tid, &*thread.process),
        (Some(6), Some(1), "demo")
    );
    assert!(p.preferred().is_none() && t.marks().is_empty() && t.cpu().is_none());
}

#[test]
fn xml_references_share_values_and_the_clock_starts_at_the_first_sample() {
    let p = read(&table(&format!("{ROW}\n{MORE}"))).unwrap();
    assert_eq!(p.origin(), 9_007_199_254_740_992);
    let [main, ui] = p.tracks() else { panic!() };
    let path = vec!["start", "paint<T>", "paint<T>"];
    // the second row of the file sorts first.
    assert_eq!(
        (main.name(), main.total(), rows(&p, main)),
        (
            "Main (0x1) (demo, pid: 6)",
            2_000_002,
            vec![(0, path.clone(), 1_000_001), (1, path.clone(), 1_000_001)]
        )
    );
    assert_eq!(
        (ui.name(), ui.total(), rows(&p, ui)),
        ("渲染 & UI \u{b7} demo (6)", 42, vec![(1, path, 42)])
    );
    // a referenced backtrace is the same path, not an equal one.
    let paths: Vec<_> = p
        .tracks()
        .iter()
        .flat_map(Track::samples)
        .map(|s| s.path)
        .collect();
    assert!(paths.iter().all(|&path| path == paths[0]));
    assert_eq!((p.symbols().len(), p.path_count()), (2, 4));
    // the process of the second thread came by reference.
    assert_eq!(
        (ui.thread().pid, ui.thread().tid, &*ui.thread().process),
        (Some(6), None, "demo")
    );
}

#[test]
fn xml_equal_times_keep_document_order() {
    let rows_in = r#"<row><sample-time id="1">5</sample-time><thread id="2" fmt="t"/><weight id="3">1</weight><backtrace><frame name="b"/></backtrace></row>
<row><sample-time ref="1"/><thread ref="2"/><weight ref="3"/><backtrace><frame name="a"/></backtrace></row>
<row><sample-time>3</sample-time><thread ref="2"/><weight ref="3"/><backtrace><frame name="c"/></backtrace></row>"#;
    let p = read(&table(rows_in)).unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(0, vec!["c"], 1), (2, vec!["b"], 1), (2, vec!["a"], 1)]
    );
}

#[test]
fn xml_a_sample_without_frames_is_no_stack() {
    let p = read(&table(BARE)).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!((t.name(), t.total()), ("Thread 5 \u{b7} demo", 5));
    assert_eq!(
        rows(&p, t),
        [(0, vec!["0x123"], 2), (2, vec!["[no stack]"], 3)]
    );
    assert_eq!(
        symbols(&p),
        [("0x123", "", "", 0), ("[no stack]", "", "", 0)]
    );
    assert_eq!(
        p.notes(),
        [
            NOTE,
            "Samples without a backtrace appear as [no stack] (1)."
        ]
    );
    assert_eq!((t.thread().pid, t.thread().tid), (None, Some(5)));

    // a stack element without frames, in each of its shapes, and
    // a sentinel wherever it stands in the row.
    let bare = [
        "<tagged-backtrace/>",
        "<tagged-backtrace id=\"9\">\n</tagged-backtrace>",
        "<backtrace/>",
        "<tagged-backtrace><backtrace/></tagged-backtrace>",
        "<sentinel/>",
        "<sentinel/><core>3</core>",
        "<sentinel/><process fmt=\"demo\"/>",
    ];
    let all: String = bare.iter().map(|columns| row(columns)).collect();
    let p = read(&table(&all)).unwrap();
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(
        p.notes()[1],
        "Samples without a backtrace appear as [no stack] (7)."
    );
    let front = "<row><sentinel/><sample-time>1</sample-time><thread fmt=\"t\"/>\
                 <weight>1</weight></row>";
    assert_eq!(read(&table(front)).unwrap().tracks()[0].total(), 1);
    // a sentinel does not stand for the stack that is there.
    let p = read(&table(&row(
        "<sentinel/><backtrace><frame name=\"f\"/></backtrace>",
    )))
    .unwrap();
    assert_eq!((symbols(&p), p.notes().len()), (vec![("f", "", "", 0)], 1));
}

#[test]
fn xml_what_a_row_must_hold() {
    let whole = "<row><sample-time>1</sample-time><thread fmt=\"t\"/><weight>1</weight>\
                 <backtrace><frame name=\"f\"/></backtrace></row>";
    assert!(read(&table(whole)).is_ok());
    let needs = "a sample without a sample-time, a weight or a thread at line 4, column 1";
    for column in [
        "<sample-time>1</sample-time>",
        "<thread fmt=\"t\"/>",
        "<weight>1</weight>",
    ] {
        assert_eq!(error(&table(&change(whole, column, ""))), needs, "{column}");
        // a sentinel stands for a missing stack and nothing else.
        let absent = change(whole, column, "<sentinel/>");
        assert_eq!(error(&table(&absent)), needs, "{column}");
        let twice = change(whole, column, &format!("{column}{column}"));
        assert!(
            error(&table(&twice)).starts_with("a sample with one field twice at line 4, column "),
            "{column}"
        );
    }
    // neither a backtrace nor a sentinel.
    let bare = change(whole, "<backtrace><frame name=\"f\"/></backtrace>", "");
    assert_eq!(
        error(&table(&format!("{whole}\n{bare}"))),
        "a sample without a backtrace at line 5, column 1"
    );
    // a second stack, whatever its element and content.
    for second in [
        "<backtrace/>",
        "<tagged-backtrace/>",
        "<tagged-backtrace><frame name=\"g\"/></tagged-backtrace>",
    ] {
        assert_eq!(
            error(&table(&change(whole, "</row>", &format!("{second}</row>")))),
            "a sample with one field twice at line 4, column 109",
            "{second}"
        );
    }
    // definitions and references count alike.
    let by_ref = "<row><sample-time id=\"1\">1</sample-time><thread fmt=\"t\"/><weight>1</weight>\
                  <sample-time ref=\"1\"/><sentinel/></row>";
    assert!(error(&table(by_ref)).starts_with("a sample with one field twice"));
    // a row without columns.
    assert_eq!(error(&table("<row/>")), needs);
}

#[test]
fn xml_a_weight_of_zero_fails_the_import() {
    let zero = change(&table(ROW), ">1000001</weight>", ">0</weight>");
    let failed = read(&zero).unwrap_err();
    assert_eq!(
        failed.to_string(),
        "instruments: a sample has no weight, at line 4"
    );
    assert!(matches!(
        failed,
        ImportError::Build {
            error: BuildError::NoWeight,
            line: Some(4),
            ..
        }
    ));
}

#[test]
fn xml_numbers_are_unsigned_integers_of_64_bits() {
    let sample = |time: &str, weight: &str, tid: &str, pid: &str| {
        table(&format!(
            "<row><sample-time>{time}</sample-time><thread fmt=\"t\"><tid>{tid}</tid>\
             <process><pid>{pid}</pid></process></thread><weight>{weight}</weight><sentinel/></row>"
        ))
    };
    let max = "18446744073709551615";
    let p = read(&sample(" \n\t18446744073709551614\r\n", max, max, "007")).unwrap();
    let t = &p.tracks()[0];
    assert_eq!(
        (p.origin(), t.total()),
        (i128::from(u64::MAX - 1), u64::MAX)
    );
    assert_eq!((t.thread().tid, t.thread().pid), (Some(u64::MAX), Some(7)));
    // text may come in pieces, around comments and in CDATA.
    let pieces = sample("12<!-- c -->3", "<![CDATA[4]]>5", "&#49;", "1<?pi?>");
    let p = read(&pieces).unwrap();
    assert_eq!((p.origin(), p.tracks()[0].total()), (123, 45));
    assert_eq!(p.tracks()[0].thread().tid, Some(1));

    for bad in [
        "18446744073709551616",
        "",
        " ",
        "-1",
        "+1",
        "1.0",
        "1e3",
        "0x10",
        "1 000",
        "1_000",
        "١",
        "<b>1</b>",
    ] {
        for (at, what) in ["sample-time", "weight", "tid", "pid"].iter().enumerate() {
            let mut fields = ["1"; 4];
            fields[at] = bad;
            let text = sample(fields[0], fields[1], fields[2], fields[3]);
            let message = error(&text);
            assert!(
                message.starts_with(&format!(
                    "a {what} that is not an unsigned 64-bit integer at line 4, column "
                )),
                "{what} {bad}: {message}"
            );
        }
    }
    assert_eq!(
        error(&change(
            &table(ROW),
            "9007199254740993",
            "18446744073709551616"
        )),
        "a sample-time that is not an unsigned 64-bit integer at line 5, column 3"
    );
}

// ---- threads become tracks ----

#[test]
fn xml_track_names_come_from_the_thread_and_its_process() {
    let thread = |fmt: Option<&str>, tid: Option<u64>, process: Option<&str>| {
        let mut text = String::from("<thread");
        if let Some(fmt) = fmt {
            write!(text, " fmt=\"{fmt}\"").unwrap();
        }
        text.push('>');
        if let Some(tid) = tid {
            write!(text, "<tid>{tid}</tid>").unwrap();
        }
        if let Some(process) = process {
            write!(text, "<process fmt=\"{process}\"><pid>6</pid></process>").unwrap();
        }
        format!(
            "<row><sample-time>1</sample-time>{text}</thread><weight>1</weight><sentinel/></row>"
        )
    };
    for (fmt, tid, process, name, process_name) in [
        (
            Some("Main (0x1) (demo, pid: 6)"),
            Some(1),
            Some("demo (6)"),
            "Main (0x1) (demo, pid: 6)",
            "demo",
        ),
        (
            Some("渲染 &amp; UI"),
            None,
            Some("demo (6)"),
            "渲染 & UI \u{b7} demo (6)",
            "demo",
        ),
        (None, Some(5), Some("demo"), "Thread 5 \u{b7} demo", "demo"),
        (
            Some(""),
            Some(5),
            Some("demo"),
            "Thread 5 \u{b7} demo",
            "demo",
        ),
        (Some("main"), None, None, "main", ""),
        (Some("main"), Some(9), Some(""), "main", ""),
        (None, Some(0), None, "Thread 0", ""),
        // only the pid that the export appended is cut from the name.
        (
            Some("w"),
            Some(2),
            Some("demo (7)"),
            "w \u{b7} demo (7)",
            "demo (7)",
        ),
    ] {
        let p = read(&table(&thread(fmt, tid, process))).unwrap();
        let [t] = p.tracks() else { panic!() };
        assert_eq!(t.name(), name);
        let known = t.thread();
        assert_eq!(
            (known.tid, known.pid, &*known.process),
            (tid, process.map(|_| 6), process_name),
            "{name}"
        );
    }
    for (fmt, process) in [(None, Some("demo")), (Some(""), None), (None, None)] {
        assert_eq!(
            error(&table(&thread(fmt, None, process))),
            "a thread without a name and without a tid at line 4, column 34"
        );
    }
}

#[test]
fn xml_each_thread_definition_is_a_track_in_document_order() {
    let sample = |thread: &str| {
        format!(
            "<row><sample-time>1</sample-time>{thread}<weight>1</weight>\
             <backtrace><frame name=\"f\"/></backtrace></row>"
        )
    };
    let text = [
        // defined inside a column that is not read: registered all the same.
        "<row><sample-time>9</sample-time><future><thread id=\"7\" fmt=\"early\"/></future>\
         <thread id=\"1\" fmt=\"a\"><tid>4</tid></thread><weight>1</weight><sentinel/></row>"
            .to_owned(),
        sample("<thread id=\"2\" fmt=\"b\"><tid>4</tid></thread>"),
        // the same name and tid again is another thread.
        sample("<thread id=\"3\" fmt=\"a\"><tid>4</tid></thread>"),
        // never sampled: dropped.
        "<row><sample-time>1</sample-time><thread ref=\"1\"/><weight>1</weight><sentinel/>\
         <thread-info><thread id=\"4\" fmt=\"idle\"/></thread-info></row>"
            .to_owned(),
        sample("<thread ref=\"7\"/>"),
        sample("<thread ref=\"2\"/>"),
    ]
    .join("\n");
    let p = read(&table(&text)).unwrap();
    assert_eq!(track_names(&p), ["early", "a", "b", "a"]);
    let totals: Vec<_> = p.tracks().iter().map(Track::total).collect();
    assert_eq!(totals, [1, 2, 2, 1]);
}

#[test]
fn xml_a_thread_has_one_tid_and_one_process() {
    let thread = |inside: &str| {
        table(&format!(
            "<row><sample-time>1</sample-time><thread fmt=\"t\">{inside}</thread>\
             <weight>1</weight><sentinel/></row>"
        ))
    };
    assert!(
        read(&thread(
            "<tid>1</tid><process fmt=\"p\"><pid>2</pid></process>"
        ))
        .is_ok()
    );
    for (inside, message) in [
        ("<tid>1</tid><tid>1</tid>", "a thread with two tids"),
        (
            "<tid id=\"1\">1</tid><tid ref=\"1\"/>",
            "a thread with two tids",
        ),
        (
            "<process fmt=\"p\"/><process fmt=\"p\"/>",
            "a thread with two processes",
        ),
        (
            "<process><pid>1</pid><pid>1</pid></process>",
            "a process with two pids",
        ),
    ] {
        let failed = error(&thread(inside));
        assert!(
            failed.starts_with(&format!("{message} at line 4, column ")),
            "{failed}"
        );
    }
    // the pinned rejection: a second process inside the thread.
    let second = change(
        &table(ROW),
        "</process>\n",
        "</process><process ref=\"4\"/>\n",
    );
    assert_eq!(
        error(&second),
        "a thread with two processes at line 7, column 84"
    );
}

// ---- frames become symbols ----

#[test]
fn xml_a_frame_is_named_by_its_name_or_its_address() {
    let frames = r#"<frame name="visit" addr="0x1"><binary name="demo"/></frame>
<frame name="" addr="0x123"><binary name="/usr/lib/libdemo.dylib" path="/elsewhere/other"/></frame>
<frame addr="0x456"/>
<frame name="0x102050198" addr="0x1020501d7"><binary name="C:\bin\awk.exe"/></frame>
<frame name="-[View draw:]" addr="0x9"><binary name="App Kit"/><source line="3"><path>
   /src/My Views/View.m
</path></source></frame>
<frame name="rel"><source><path>lib.rs</path></source></frame>"#;
    let p = read(&table(&stack(frames))).unwrap();
    assert_eq!(
        symbols(&p),
        [
            ("visit", "demo", "", 0),
            ("0x123", "libdemo.dylib", "", 0),
            ("0x456", "", "", 0),
            ("0x102050198", "awk.exe", "", 0),
            ("-[View draw:]", "App Kit", "View.m", 0),
            ("rel", "", "lib.rs", 0),
        ]
    );
    // a frame without a name and without an address: the model refuses.
    for nameless in [
        "<frame/>",
        "<frame name=\"\"/>",
        "<frame name=\" \" addr=\"0x1\"/>",
    ] {
        assert_eq!(
            read(&table(&stack(nameless))).unwrap_err().to_string(),
            "instruments: a symbol or track has no name, at line 4",
            "{nameless}"
        );
    }
}

#[test]
fn xml_full_paths_tell_files_apart_and_never_reach_the_profile() {
    let visit = |source: &str| {
        stack(&format!(
            "<frame name=\"visit\"><binary name=\"/opt/bin/demo\"/>\
             <source line=\"12\">{source}</source></frame>"
        ))
    };
    let text = table(
        &[
            visit("<path id=\"1\">/a/mod.c</path>"),
            visit("<path>/b/mod.c</path>"),
            visit("<path>/&#x61;/mod.c</path>"),
            visit("<path ref=\"1\"/>"),
            visit("<path><![CDATA[/a/]]>mod.c</path>"),
        ]
        .join("\n"),
    );
    let p = read(&text).unwrap();
    assert_eq!(
        symbols(&p),
        [("visit", "demo", "mod.c", 0), ("visit", "demo", "mod.c", 0)]
    );
    let leaves: Vec<_> = p
        .tracks()
        .iter()
        .map(|t| p.leaf(t.samples()[0].path).unwrap().index())
        .collect();
    assert_eq!(leaves, [0, 1, 0, 0, 0]);
    let printed = format!("{p:?}");
    for private in ["/a/", "/b/", "/opt", "/mod.c"] {
        assert!(!printed.contains(private), "{private}");
    }
    // a path without a file name is no source at all.
    let p = read(&table(
        &[
            visit("<path>/a/</path>"),
            visit("<path/>"),
            visit("<path>/b/</path>"),
        ]
        .join("\n"),
    ))
    .unwrap();
    assert_eq!(symbols(&p), [("visit", "demo", "", 0)]);
}

#[test]
fn xml_a_source_has_one_path_and_a_frame_one_binary_and_one_source() {
    let frame = |inside: &str| table(&stack(&format!("<frame name=\"f\">{inside}</frame>")));
    assert!(read(&frame("<source><path>/a.c</path></source>")).is_ok());
    // an element that is not read does not count.
    assert!(
        read(&frame(
            "<source><column>3</column><path>/a.c</path></source>"
        ))
        .is_ok()
    );
    for inside in [
        "<source/>",
        "<source line=\"3\"></source>",
        "<source><path>/a.c</path><path>/a.c</path></source>",
        "<source><path>/a.c</path><tid>1</tid></source>",
        "<source><sentinel/></source>",
        "<source><binary name=\"b\"/><path>/a.c</path></source>",
    ] {
        let failed = error(&frame(inside));
        assert!(
            failed.starts_with("a source that does not hold exactly one path at line 4, column "),
            "{inside}: {failed}"
        );
    }
    for (inside, message) in [
        (
            "<binary name=\"a\"/><binary name=\"a\"/>",
            "a frame with two binaries",
        ),
        (
            "<source><path>/a.c</path></source><source><path>/a.c</path></source>",
            "a frame with two sources",
        ),
    ] {
        let failed = error(&frame(inside));
        assert!(failed.starts_with(message), "{inside}: {failed}");
    }
}

#[test]
fn xml_equal_frames_are_one_symbol_and_names_are_demangled() {
    let frames = r#"<frame id="1" name="visit" addr="0x10"><binary id="5" name="demo"/><source line="3"><path id="6">/s/v.c</path></source></frame>
<frame id="2" name="visit" addr="0x20"><binary name="/bin/demo"/><source line="9"><path>/s/v.c</path></source></frame>
<frame id="3" name="_ZN3foo3bar17h0123456789abcdefE" addr="0x30"><binary ref="5"/></frame>
<frame id="4" name="_ZN3foo3bar17hfedcba9876543210E" addr="0x40"><binary ref="5"/></frame>
<frame name="_RNvCs1234_3foo3bar"><binary ref="5"/></frame>
<frame name="visit"><binary name="other"/><source><path ref="6"/></source></frame>"#;
    let p = read(&table(&stack(frames))).unwrap();
    assert_eq!(
        symbols(&p),
        [
            ("visit", "demo", "v.c", 0),
            ("foo::bar", "demo", "", 0),
            ("visit", "other", "v.c", 0),
        ]
    );
    let path = p.tracks()[0].samples()[0].path;
    assert_eq!(p.depth(path), 6);
    assert_eq!(p.frame_location(path), Some(("v.c", 3)));
    assert_eq!(p.frame_location(p.parent(path)), Some(("v.c", 9)));
}

#[test]
fn xml_a_backtrace_holds_1024_frames() {
    let deep = |frames: usize| {
        let more = "<frame ref=\"1\"/>".repeat(frames - 1);
        read(&table(&stack(&format!(
            "<frame id=\"1\" name=\"f\"/>{more}"
        ))))
    };
    let p = deep(1024).unwrap();
    assert_eq!(p.depth(p.tracks()[0].samples()[0].path), 1024);
    assert_eq!(
        deep(1025).unwrap_err().to_string(),
        "instruments: the recording exceeds 1024 frames in one call path, at line 4"
    );
    // the pinned rejection: 1,026 frames in the complete row.
    let pinned = change(
        &table(ROW),
        "<frame ref=\"10\"/>",
        &"<frame ref=\"10\"/>".repeat(1024),
    );
    assert!(matches!(
        read(&pinned),
        Err(ImportError::Build {
            error: BuildError::Limit {
                limit: Limit::Depth,
                max: 1024
            },
            ..
        })
    ));
    // the same through a backtrace inside a tagged-backtrace.
    let nested = |frames: usize| {
        let more = "<frame ref=\"1\"/>".repeat(frames - 1);
        read(&table(&row(&format!(
            "<tagged-backtrace><backtrace><frame id=\"1\" name=\"f\"/>{more}</backtrace>\
             </tagged-backtrace>"
        ))))
    };
    assert!(nested(1024).is_ok() && nested(1025).is_err());
}

#[test]
fn xml_the_stack_is_a_backtrace_a_tagged_backtrace_or_one_in_the_other() {
    let frames = "<frame name=\"leaf\"/><frame name=\"root\"/>";
    for shape in [
        format!("<tagged-backtrace id=\"9\">{frames}</tagged-backtrace>"),
        format!("<backtrace id=\"9\" fmt=\"leaf &#8592; root\">{frames}</backtrace>"),
        format!(
            "<tagged-backtrace id=\"8\" fmt=\"x\"><backtrace id=\"9\">{frames}</backtrace>\
             </tagged-backtrace>"
        ),
    ] {
        let p = read(&table(&row(&shape))).unwrap();
        assert_eq!(
            rows(&p, &p.tracks()[0]),
            [(0, vec!["root", "leaf"], 1)],
            "{shape}"
        );
    }
    for (shape, message) in [
        (
            format!("<tagged-backtrace>{frames}<backtrace>{frames}</backtrace></tagged-backtrace>"),
            "a tagged-backtrace with frames beside its backtrace at line 4, column 69",
        ),
        (
            format!("<tagged-backtrace><backtrace/>{frames}</tagged-backtrace>"),
            "a tagged-backtrace with frames beside its backtrace at line 4, column 69",
        ),
        (
            "<tagged-backtrace><backtrace/><backtrace/></tagged-backtrace>".to_owned(),
            "a tagged-backtrace with two backtraces at line 4, column 99",
        ),
    ] {
        assert_eq!(error(&table(&row(&shape))), message, "{shape}");
    }
    // a backtrace inside a backtrace is not a stack: it is not used.
    let p = read(&table(&row(&format!(
        "<backtrace><backtrace>{frames}</backtrace><frame name=\"only\"/></backtrace>"
    ))))
    .unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["only"], 1)]);
}

// ---- ids and references ----

#[test]
fn xml_every_element_can_be_defined_once_and_referenced() {
    let p = read(&table(REFS)).unwrap();
    assert_eq!(
        track_names(&p),
        ["T \u{b7} P (9)", "U \u{b7} Q", "V \u{b7} P (9)"]
    );
    let [t, u, v] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, t),
        [
            (0, vec!["f"], 3),
            (0, vec!["f"], 3),
            (0, vec!["[no stack]"], 3),
            (0, vec!["[no stack]"], 3)
        ]
    );
    assert_eq!(rows(&p, u), [(0, vec!["f"], 3)]);
    assert_eq!(rows(&p, v), [(0, vec!["h", "g", "f"], 3)]);
    assert_eq!(p.origin(), 10);
    assert_eq!(
        symbols(&p),
        [
            ("f", "bin", "f.c", 0),
            ("g", "bin", "f.c", 0),
            ("h", "", "f.c", 0),
            ("[no stack]", "", "", 0),
        ]
    );
    let known = |t: &Track| {
        (
            t.thread().pid,
            t.thread().tid,
            t.thread().process.to_string(),
        )
    };
    assert_eq!(known(t), (Some(9), Some(7), "P".to_owned()));
    assert_eq!(known(u), (Some(9), Some(7), "Q".to_owned()));
    assert_eq!(known(v), (Some(9), None, "P".to_owned()));
    assert_eq!(p.notes().len(), 2);
}

#[test]
fn xml_a_reference_that_is_used_must_resolve_to_its_own_element() {
    let sample = "<sample-time ref=\"1\"/><thread ref=\"2\"/><weight ref=\"6\"/>";
    let used = |element: &str, id: u32| {
        let reference = format!("<{element} ref=\"{id}\"/>");
        let columns = match element {
            "sample-time" => {
                format!("{reference}<thread ref=\"2\"/><weight ref=\"6\"/><sentinel/>")
            }
            "weight" => {
                format!("<sample-time ref=\"1\"/><thread ref=\"2\"/>{reference}<sentinel/>")
            }
            "thread" => {
                format!("<sample-time ref=\"1\"/>{reference}<weight ref=\"6\"/><sentinel/>")
            }
            "tid" | "process" => format!(
                "<sample-time ref=\"1\"/><thread fmt=\"x\">{reference}</thread><weight ref=\"6\"/>\
                 <sentinel/>"
            ),
            "pid" => format!(
                "<sample-time ref=\"1\"/><thread fmt=\"x\"><process>{reference}</process></thread>\
                 <weight ref=\"6\"/><sentinel/>"
            ),
            "binary" | "source" => {
                format!("{sample}<backtrace><frame name=\"x\">{reference}</frame></backtrace>")
            }
            "path" => format!(
                "{sample}<backtrace><frame name=\"x\"><source>{reference}</source></frame>\
                 </backtrace>"
            ),
            "frame" => format!("{sample}<backtrace>{reference}</backtrace>"),
            "backtrace" => format!("{sample}<tagged-backtrace>{reference}</tagged-backtrace>"),
            "tagged-backtrace" => format!("{sample}{reference}"),
            _ => unreachable!(),
        };
        table(&format!("{REFS}\n<row>{columns}</row>"))
    };
    let ids = [
        ("sample-time", 1),
        ("thread", 2),
        ("tid", 3),
        ("process", 4),
        ("pid", 5),
        ("weight", 6),
        ("tagged-backtrace", 7),
        ("backtrace", 8),
        ("frame", 9),
        ("binary", 10),
        ("source", 11),
        ("path", 12),
    ];
    for (element, own) in ids {
        assert!(read(&used(element, own)).is_ok(), "{element}");
        // every other id belongs to another element. 99 is not defined,
        // and 4294967295 neither.
        let others = ids.iter().map(|&(_, id)| id).filter(|&id| id != own);
        for id in others.chain([40, 99, u32::MAX]) {
            let failed = error(&used(element, id));
            assert!(
                failed.starts_with(&format!("{UNRESOLVED} at line 29, column ")),
                "{element} {id}: {failed}"
            );
        }
    }
    // an id that is defined further down is not defined yet.
    let forward = "<row><sample-time>1</sample-time><thread fmt=\"t\"/><weight ref=\"5\"/><sentinel/></row>\n\
                   <row><sample-time>1</sample-time><thread fmt=\"t\"/><weight id=\"5\">1</weight><sentinel/></row>";
    assert_eq!(
        error(&table(forward)),
        format!("{UNRESOLVED} at line 4, column 51")
    );
    // an element does not see its own id.
    let own = stack("<frame id=\"1\" name=\"f\"><binary ref=\"1\"/></frame>");
    assert!(error(&table(&own)).starts_with(UNRESOLVED));
}

#[test]
fn xml_a_reference_has_one_attribute_and_no_content() {
    let base = table(ROW);
    for reference in [
        "<frame ref=\"10\" id=\"14\"/>",
        "<frame ref=\"10\" name=\"other\"/>",
        "<frame id=\"14\" ref=\"10\"/>",
        "<frame ref=\"10\" unknown=\"1\"/>",
        "<frame ref=\"10\"><binary ref=\"11\"/></frame>",
        "<frame ref=\"10\"><unknown/></frame>",
        "<frame ref=\"10\">text</frame>",
        "<frame ref=\"10\"> <![CDATA[ ]]></frame>",
    ] {
        let failed = error(&change(&base, "<frame ref=\"10\"/>", reference));
        assert!(
            failed.starts_with(&format!("{CONFLICT} at line 16, column ")),
            "{reference}: {failed}"
        );
    }
    for reference in [
        "<frame ref=\"10\"></frame>",
        "<frame ref=\"10\">\n  <!-- the same frame --> <?pi?>\n</frame>",
        "<frame\n ref = '10' />",
        "<frame ref=\"&#49;0\"/>",
        "<frame ref=\"0010\"/>",
    ] {
        let p = read(&change(&base, "<frame ref=\"10\"/>", reference)).unwrap();
        assert_eq!(p.depth(p.tracks()[0].samples()[0].path), 3, "{reference}");
    }
}

#[test]
fn xml_ids_are_32_bit_numbers_that_are_defined_once() {
    let base = table(ROW);
    // ids may be sparse.
    for id in ["4294967295", "0", "500000000", "0013"] {
        let p = read(&change(
            &base,
            "<frame id=\"13\"",
            &format!("<frame id=\"{id}\""),
        ))
        .unwrap();
        assert_eq!(p.tracks()[0].total(), 1_000_001, "{id}");
    }
    // one namespace for all elements.
    for taken in ["10", "1", "2", "3", "4", "5", "8", "11", "12", "011"] {
        assert_eq!(
            error(&change(
                &base,
                "<frame id=\"13\"",
                &format!("<frame id=\"{taken}\"")
            )),
            "an id that is defined twice at line 17, column 5",
            "{taken}"
        );
    }
    // an id is registered when its element closes: here the backtrace
    // around the frame.
    assert_eq!(
        error(&change(&base, "<frame id=\"13\"", "<frame id=\"9\"")),
        "an id that is defined twice at line 11, column 3"
    );
    for (attribute, bad) in [
        ("id", "4294967296"),
        ("id", ""),
        ("id", "-1"),
        ("id", "1.0"),
        ("id", "x"),
        ("id", " 13"),
        ("id", "&unknown;"),
        ("ref", "4294967296"),
        ("ref", "ten"),
        ("ref", ""),
    ] {
        let text = change(
            &base,
            "<frame id=\"13\"",
            &format!("<frame {attribute}=\"{bad}\""),
        );
        assert_eq!(
            error(&text),
            format!(
                "an id or a ref that is not an unsigned 32-bit integer at line 17, column {}",
                attribute.len() + 14
            ),
            "{attribute} {bad}"
        );
    }
    // an attribute that is read stands once.
    for twice in ["id=\"13\" id=\"14\"", "name=\"a\" id=\"13\" name=\"a\""] {
        let text = change(&base, "<frame id=\"13\"", &format!("<frame {twice}"));
        assert!(
            error(&text).starts_with("invalid XML at line 17, column "),
            "{twice}"
        );
    }
}

#[test]
fn xml_what_is_not_used_cannot_fail_the_import() {
    // the ids of unknown elements repeat, collide and dangle.
    let columns = r#"<core id="1" fmt="CPU 1">1</core><core id="1">1</core><core ref="1"/>
<core ref="777"/><thread-state ref="2" id="2" fmt="x">Running</thread-state>
<new-column id="not a number" ref="neither">text &unknown; <deep ref="5"><deeper/></deep></new-column>
<device-session ref="4294967296"/>
<process ref="777"/><process ref="1"/><tid ref="778"/><pid ref="779"/><frame ref="780"/>
<binary ref="781"/><path ref="782"/><source ref="783"/><sentinel ref="784"/>"#;
    let text = table(&format!(
        "<row><sample-time id=\"1\">5</sample-time><thread id=\"2\" fmt=\"t\"/>\
         <weight id=\"3\">1</weight>{columns}<backtrace id=\"4\"><frame id=\"5\" name=\"f\">\
         <weight ref=\"900\"/><frame ref=\"901\"/></frame></backtrace></row>\n\
         <row><sample-time ref=\"1\"/><thread ref=\"2\"/><weight ref=\"3\"/><backtrace ref=\"4\"/>\
         <core ref=\"1\"/></row>"
    ));
    let p = read(&text).unwrap();
    assert_eq!(track_names(&p), ["t"]);
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(0, vec!["f"], 1), (0, vec!["f"], 1)]
    );
    // what an unknown element holds is still read and
    // registered, so a later reference to it resolves.
    let wrapped = "<row><sample-time>5</sample-time><thread fmt=\"t\"/><weight>1</weight>\
                   <other-stack id=\"1\"><frame id=\"77\" name=\"shared\"><binary id=\"78\" name=\"b\"/>\
                   </frame></other-stack><backtrace><frame ref=\"77\"/>\
                   <frame name=\"g\"><binary ref=\"78\"/></frame></backtrace></row>";
    let p = read(&table(wrapped)).unwrap();
    assert_eq!(symbols(&p), [("shared", "b", "", 0), ("g", "b", "", 0)]);
    // and what it holds is still checked.
    let broken = change(
        wrapped,
        "<frame id=\"77\"",
        "<weight>x</weight><frame id=\"77\"",
    );
    assert!(error(&table(&broken)).starts_with("a weight that is not"));
    // a definition is read where it is not used, and can be used later.
    let later = "<row><sample-time>5</sample-time><process id=\"9\" fmt=\"late (3)\"><pid>3</pid></process>\
                 <thread fmt=\"t\"><process ref=\"9\"/></thread><weight>1</weight><sentinel/></row>";
    let p = read(&table(later)).unwrap();
    assert_eq!(&*p.tracks()[0].thread().process, "late");
}

// ---- the document ----

#[test]
fn xml_messages_name_the_export_command() {
    let expected = format!(
        "expected an xctrace XML export of a Time Profiler table. Export one with: {EXPORT}"
    );
    let none = format!(
        "no symbolicated Time Profiler table (schema time-profile). A raw time-sample table is \
         the usual cause. Export one with: {EXPORT}"
    );
    let multiple = format!(
        "multiple Time Profiler tables (schema time-profile). Export one run with: {EXPORT}"
    );
    for (text, message) in [
        // the root is not `trace-query-result`, or it is not alone.
        ("<trace-toc/>".to_owned(), &expected),
        (
            "<trace-toc><run number=\"1\"/></trace-toc>".to_owned(),
            &expected,
        ),
        ("<node/>".to_owned(), &expected),
        ("<Trace-Query-Result/>".to_owned(), &expected),
        (
            "<?xml version=\"1.0\"?>\n<!-- nothing -->\n".to_owned(),
            &expected,
        ),
        (String::new(), &expected),
        (format!("{}<other/>", table(ROW)), &expected),
        // not exactly one table of time profiles.
        ("<trace-query-result/>".to_owned(), &none),
        (document(&node("time-sample", ROW)), &none),
        (change(&table(ROW), "time-profile", "time-sample"), &none),
        (document("<node/>"), &none),
        (document("<node><schema/></node>"), &none),
        (
            document("<node><schema name=\"Time-Profile\"/></node>"),
            &none,
        ),
        // the name as written.
        (
            document("<node><schema name=\"time&#45;profile\"/></node>"),
            &none,
        ),
        (
            document(&format!(
                "{}{}",
                node("time-profile", ROW),
                node("time-profile", "")
            )),
            &multiple,
        ),
        (
            document(&format!(
                "{}{}{}",
                node("time-profile", ""),
                node("other", ""),
                node("time-profile", ROW)
            )),
            &multiple,
        ),
    ] {
        let failed = error(&text);
        assert_eq!(&failed, message, "{text}");
        assert!(failed.contains("xcrun xctrace export") && failed.contains("time-profile"));
    }
}

#[test]
fn xml_only_rows_after_a_time_profile_schema_are_read() {
    // the rows of other tables are passed over: nothing in them
    // is registered or checked.
    let other = r#"<row><sample-time id="1">x</sample-time><frame ref="99" id="1"/><thread/>
<weight id="8">0</weight><frame id="10" name="&unknown;"/><frame id="10"/></row>"#;
    let text = document(&format!(
        "{}\n{}\n{}",
        node("time-sample", other),
        node("time-profile", ROW),
        node("os-log", other)
    ));
    let p = read(&text).unwrap();
    assert_eq!(p.tracks()[0].total(), 1_000_001);

    // the nearest schema before a row decides. a node with two
    // time-profile schemas is one table.
    let several = document(&format!(
        "<node><schema name=\"x\"/>{other}<schema name=\"time-profile\"/>{ROW}\
         <schema name=\"other\"/>{other}\
         <schema name='time-profile' documentation=\"again\"/>{MORE}<info><name>x</name></info></node>"
    ));
    let p = read(&several).unwrap();
    assert_eq!(track_names(&p).len(), 2);
    assert_eq!(p.tracks()[0].total(), 2_000_002);

    // a child of the root that is not a `node`.
    for child in [
        "<row/>",
        "<schema name=\"time-profile\"/>",
        "<other/>",
        "<Node/>",
    ] {
        let text = format!("<trace-query-result>\n {child}</trace-query-result>");
        assert_eq!(error(&text), "invalid XML at line 2, column 2", "{child}");
    }
    // a schema or a row anywhere else.
    for (rows_in, column) in [
        ("<info><row/></info>", 7),
        ("<info><schema/></info>", 7),
        ("<node><node><row/></node></node>", 13),
        ("<row><row/></row>", 6),
        ("<row><sample-time>1<schema/></sample-time></row>", 20),
        ("<row><frame><row/></frame></row>", 13),
    ] {
        for schema in ["time-profile", "other"] {
            assert_eq!(
                error(&document(&node(schema, rows_in))),
                format!("invalid XML at line 4, column {column}"),
                "{rows_in}"
            );
        }
    }
    let inside = document("<node><schema name=\"x\"><col><row/></col></schema></node>");
    assert_eq!(error(&inside), "invalid XML at line 3, column 29");
    // other elements are allowed anywhere below a node.
    let around = document(&format!(
        "<node><info><name>x</name><frame ref=\"5\"/></info>{}<node><thread/></node></node>",
        node("time-profile", ROW)
            .trim_start_matches("<node xpath='//trace-toc[1]/run[1]/data[1]/table[17]'>")
            .trim_end_matches("</node>")
    ));
    assert_eq!(read(&around).unwrap().tracks()[0].total(), 1_000_001);
}

#[test]
fn xml_what_the_document_may_hold() {
    let base = table(ROW);
    // byte order marks in front, also when the caller left them.
    let marked = format!("\u{feff}\u{feff}{base}");
    assert_eq!(read(&marked).unwrap().tracks()[0].total(), 1_000_001);
    assert!(
        decode(
            "x.xml",
            format!("\u{feff} \n{base}").as_bytes(),
            &Options::default()
        )
        .is_ok()
    );
    assert!(matches!(
        decode_as(
            Format::Instruments,
            b"<trace-query-result>\xff",
            Limits::default()
        ),
        Err(ImportError::NotText { .. })
    ));
    // comments and processing instructions anywhere, and an
    // empty-element tag for an element with an end tag.
    let dressed = base
        .replace("<row>", "<!-- a row --><row><?pi <row> ?>")
        .replace(
            "<frame ref=\"10\"/>",
            "<frame ref=\"10\"><!-- <frame> --></frame>",
        )
        .replace("<binary ref=\"11\"/>", "<binary ref=\"11\"></binary>")
        .replace(
            "</trace-query-result>",
            "</trace-query-result\n><!-- end -->",
        );
    let p = read(&dressed).unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(0, vec!["start", "paint<T>", "paint<T>"], 1_000_001)]
    );

    for (text, message) in [
        // XML that is not well formed.
        (
            change(&base, "</node>", ""),
            "invalid XML at line 23, column 1",
        ),
        (
            change(&base, "</thread>", "</Thread>"),
            "invalid XML at line 8, column 3",
        ),
        (
            change(&base, "<weight id=\"8\"", "<weight id=8"),
            "invalid XML at line 10, column 14",
        ),
        (format!("{base}tail"), "invalid XML at line 24, column 1"),
        (
            change(&base, "<row>", "</row><row>"),
            "invalid XML at line 4, column 1",
        ),
        // the document ends while elements are open.
        (
            change(&base, "</trace-query-result>", ""),
            "truncated XML at line 24, column 1",
        ),
        (
            base[..base.find("<frame ref").unwrap() + 9].to_owned(),
            "truncated XML at line 16, column 14",
        ),
        // a document type declaration, or an entity that only one could
        // define.
        (
            format!("<!DOCTYPE example>{base}"),
            "a document type declaration is not allowed at line 1, column 1",
        ),
        (
            change(&base, "<row>", "<!DOCTYPE x [<!ENTITY a \"aaaa\">]><row>"),
            "a document type declaration is not allowed at line 4, column 1",
        ),
        (
            change(&base, "a&amp;b.rs", "a&unknown;b.rs"),
            "an entity that XML does not predefine, or a malformed character reference at line 14, column 52",
        ),
        (
            change(&base, "paint&lt;T&gt;", "paint&lt;T&nbsp;"),
            "an entity that XML does not predefine, or a malformed character reference at line 12, column 36",
        ),
        (
            change(&base, "fmt=\"demo (6)\"", "fmt=\"demo &#0;\""),
            "an entity that XML does not predefine, or a malformed character reference at line 7, column 50",
        ),
    ] {
        assert_eq!(error(&text), message, "{message}");
    }
    // what is not read is not unescaped, so it cannot fail.
    let unread = base
        .replace("path=\"/private/bin/demo\"", "path=\"&unknown; &\"")
        .replace(">Running<", ">&unknown; & running<")
        .replace("fmt=\"1.00 ms\"", "fmt=\"&nbsp;\"");
    assert!(read(&unread).is_ok());
    // references in what is read.
    let escaped = base
        .replace("name=\"start\"", "name='&#115;t&#x61;rt&quot;&apos;'")
        .replace("name=\"demo\"", "name=\"/&#x62;in/d&#101;mo\"");
    let p = read(&escaped).unwrap();
    assert_eq!(symbols(&p)[1], ("start\"'", "demo", "a&b.rs", 0));
}

#[test]
fn xml_at_most_32_elements_are_open() {
    // the root, the node, the row and 29 more.
    let nested = |depth: usize| {
        table(&row(&format!(
            "{}{}<sentinel/>",
            "<x>".repeat(depth),
            "</x>".repeat(depth)
        )))
    };
    assert_eq!(read(&nested(29)).unwrap().tracks()[0].total(), 1);
    assert_eq!(
        error(&nested(30)),
        "more than 32 nested elements at line 4, column 156"
    );
    // the pinned rejection: 40 unclosed elements inside the node are
    // too deep before they are truncated.
    let open = change(
        &table(ROW),
        "<row>",
        &format!("{}<row>", "<unknown>".repeat(40)),
    );
    assert_eq!(
        error(&open[..open.find("<row>").unwrap()]),
        "more than 32 nested elements at line 4, column 271"
    );
    assert_eq!(
        error(&open),
        "more than 32 nested elements at line 4, column 271"
    );
}

#[test]
fn xml_rows_that_no_schema_describes_are_refused() {
    let unnamed = format!(
        "a table without a schema. Only the first table of an export says what it holds, so \
         export one table of one run with: {EXPORT}"
    );
    // what xctrace writes for a second run: a node without a schema,
    // whose rows refer to the ids of the first.
    let second = format!("<node xpath='//trace-toc[1]/run[2]/data[1]/table[17]'>{MORE}</node>");
    let first = node("time-profile", ROW);
    for text in [
        document(&format!("{first}\n{second}")),
        document(&format!("{second}\n{first}")),
        document(&second),
        document("<node><row/></node>"),
        document("<node><info/><row/><schema name=\"time-profile\"/></node>"),
    ] {
        assert_eq!(error(&text), unnamed, "{text}");
    }
    // a node without rows has nothing to describe.
    let empty = document(&format!(
        "<node/>{first}<node><info><name>x</name></info></node>"
    ));
    assert_eq!(read(&empty).unwrap().tracks()[0].total(), 1_000_001);
}

// ---- limits ----

#[test]
fn xml_what_one_element_may_hold() {
    let attributes = |count: usize| {
        (0..count).fold(String::new(), |mut all, n| {
            write!(all, " a{n}=\"{n}\"").unwrap();
            all
        })
    };
    for element in ["frame name=\"f\"", "core fmt=\"x\"", "unknown id=\"x\""] {
        let frames = |count| {
            table(&stack(&format!(
                "<frame name=\"g\"/><{element}{}/>",
                attributes(count)
            )))
        };
        assert!(read(&frames(31)).is_ok(), "{element}");
        let failed = error(&frames(32));
        assert!(
            failed.starts_with("more than 32 attributes on one element at line 4, column "),
            "{element}: {failed}"
        );
    }
    let long = |len: usize| "v".repeat(len);
    for (attribute, limit) in [
        ("<frame name=\"f\" other=\"{}\"/>", 65_536),
        ("<frame name=\"{}\"/>", 65_536),
        ("<core fmt=\"{}\"/><frame name=\"f\"/>", 65_536),
        (
            "<frame name=\"f\"><binary name=\"/{}/b\" path=\"x\"/></frame>",
            65_533,
        ),
        ("<frame name=\"f\"><binary name=\"/d/{}\"/></frame>", 4096),
        (
            "<frame name=\"f\"><source><path>/d/{}/d/f.c</path></source></frame>",
            65_536 - 9,
        ),
        (
            "<frame name=\"f\"><source><path>/a/{}</path></source></frame>",
            4096,
        ),
        (
            "<frame name=\"f\"><source><path>&#x2f;a&#x2f;{}</path></source></frame>",
            4096,
        ),
    ] {
        let frames = |len| table(&stack(&attribute.replace("{}", &long(len))));
        assert!(read(&frames(limit)).is_ok(), "{attribute}");
        let failed = error(&frames(limit + 1));
        assert!(
            failed.starts_with("an attribute value of more than 65536 bytes at line 4, column ")
                || failed.starts_with("more than 65536 bytes of text in one element at line 4, ")
                || failed.starts_with("a binary name of more than 4096 bytes at line 4, column ")
                || failed.starts_with("a source file name of more than 4096 bytes at line 4, "),
            "{attribute}: {failed}"
        );
    }
    let process = |len| {
        table(&format!(
            "<row><sample-time>1</sample-time><thread fmt=\"t\"><process fmt=\"{}\"/></thread>\
             <weight>{}1</weight><sentinel/></row>",
            long(len),
            " ".repeat(60_000)
        ))
    };
    assert!(read(&process(4096)).is_ok());
    assert_eq!(
        error(&process(4097)),
        "a process label of more than 4096 bytes at line 4, column 50"
    );
    // the text of a number is bounded like any text that is read.
    let padded = |len| table(&row(&format!("<tid>{}7</tid><sentinel/>", " ".repeat(len))));
    assert!(read(&padded(65_535)).is_ok());
    assert!(error(&padded(65_536)).starts_with("more than 65536 bytes of text in one element"));
    // outside a row nothing is kept, so nothing is bounded.
    let schema = document(&format!(
        "<node><schema name=\"time-profile\" documentation=\"{}\"{}><col>{}</col></schema>{ROW}</node>",
        long(100_000),
        attributes(100),
        long(100_000)
    ));
    assert!(read(&schema).is_ok());
}

#[test]
fn xml_half_a_million_binaries_and_no_more() {
    // the id and byte budgets are pinned beside the decoder, on
    // smaller sizes: a document that fills them takes seconds to read.
    let binaries = |count: u32| {
        let all = (0..count).fold(String::new(), |mut all, n| {
            write!(all, "<x><binary name=\"b{n}\"/></x>").unwrap();
            all
        });
        table(&row(&format!("<sentinel/><frame name=\"f\">{all}</frame>")))
    };
    assert_eq!(read(&binaries(500_000)).unwrap().tracks()[0].total(), 1);
    let failed = error(&binaries(500_001));
    assert!(
        failed.starts_with("more than 500000 processes, binaries and source files at line 4, "),
        "{failed}"
    );
}

#[test]
fn xml_the_limits_of_the_model_apply() {
    let text = table(&format!("{ROW}\n{MORE}"));
    for (limits, message) in [
        (
            Limits {
                tracks: 1,
                ..Limits::default()
            },
            "instruments: the recording exceeds 1 tracks, at line 24",
        ),
        (
            Limits {
                symbols: 1,
                ..Limits::default()
            },
            // The first observed frame consumes the physical-site budget.
            "instruments: the recording exceeds 1 symbols, at line 12",
        ),
        (
            Limits {
                records: 2,
                ..Limits::default()
            },
            "instruments: the recording exceeds 2 samples and marks, at line 24",
        ),
        (
            Limits {
                paths: 2,
                ..Limits::default()
            },
            "instruments: the recording exceeds 2 call paths, at line 11",
        ),
        (
            Limits {
                depth: 2,
                ..Limits::default()
            },
            "instruments: the recording exceeds 2 frames in one call path, at line 17",
        ),
        (
            Limits {
                label_bytes: 12,
                ..Limits::default()
            },
            "instruments: the recording exceeds 12 bytes in one name, at line 6",
        ),
        (
            Limits {
                text_bytes: 40,
                ..Limits::default()
            },
            "instruments: the recording exceeds 40 bytes of names, at line 12",
        ),
    ] {
        let failed = decode_as(Format::Instruments, text.as_bytes(), limits).unwrap_err();
        assert_eq!(failed.to_string(), message);
    }
    // a table without rows is a profile without samples.
    assert_eq!(
        read(&table("")).unwrap_err().to_string(),
        "instruments: no samples, intervals or marks that can be used"
    );
}

// ---- trust ----

#[test]
fn xml_messages_hold_no_text_of_the_input() {
    let long = "s3cret".repeat(60_000);
    let mut inputs = Vec::new();
    for secret in ["s3cret", &long] {
        let rows_in = [
            format!("<row><{secret}></row>"),
            format!("<row></{secret}>"),
            format!("<row {secret}>"),
            format!("<row><sample-time>{secret}</sample-time></row>"),
            format!("<row><sample-time>1</sample-time><thread fmt=\"{secret}\"/></row>"),
            format!("<row><thread><process fmt=\"{secret}\"/></thread></row>"),
            format!("<row><thread fmt=\"t\"><tid>{secret}</tid></thread></row>"),
            format!("<row><frame ref=\"{secret}\"/></row>"),
            format!("<row><frame id=\"{secret}\"/></row>"),
            format!(
                "<row><frame id=\"1\" name=\"{secret}\"/><frame id=\"1\" name=\"{secret}\"/></row>"
            ),
            format!("<row><frame ref=\"1\" {secret}=\"{secret}\"/></row>"),
            format!("<row><frame ref=\"1\">{secret}</frame></row>"),
            format!("<row><backtrace><frame ref=\"7\" /></backtrace><!-- {secret} --></row>"),
            format!("<row><frame name=\"&{secret};\"/></row>"),
            format!(
                "<row><frame addr=\"{secret}\"><source><binary name=\"{secret}\"/></source></frame></row>"
            ),
            format!(
                "<row><frame name=\"f\"><source><path>/{secret}/&{secret};</path></source></frame></row>"
            ),
            format!(
                "<row><frame name=\"f\"><binary name=\"{secret}\"/><binary name=\"{secret}\"/></frame></row>"
            ),
            format!("<row><frame name=\"{secret}\" name=\"{secret}\"/></row>"),
            format!("<row><frame name=\"{secret}\"{secret}=\"\"/></row>"),
            format!("<row><frame name=\"{secret}</row>"),
            format!("<row><![CDATA[{secret}"),
            format!("<row><?{secret}"),
            format!("<row><!{secret}></row>"),
            format!("<{secret}><row/></{secret}>"),
            row(&format!(
                "<backtrace><frame name=\"{secret}\"/></backtrace><backtrace/>"
            )),
            row(&format!(
                "<tagged-backtrace fmt=\"{secret}\"><backtrace/><backtrace/></tagged-backtrace>"
            )),
            row(&format!("<thread-state>{secret}</thread-state>")),
            row(&format!(
                "<sentinel/><weight>0</weight><frame name=\"{secret}\"/>"
            ))
            .replacen("<weight>1</weight>", "", 1),
            row(&format!(
                "<backtrace><frame name=\" \" addr=\"{secret}\"><binary name=\"{secret}\"/></frame></backtrace>"
            )),
            row(&"<x>".repeat(40)).replace("<x>", &format!("<{secret}>")),
        ];
        inputs.extend(rows_in.iter().map(|rows_in| table(rows_in)));
        inputs.extend([
            format!("<{secret}/>"),
            format!("<trace-query-result><{secret}/></trace-query-result>"),
            format!("<trace-query-result {secret}=\"{secret}\">{secret}"),
            format!("{secret}<trace-query-result/>"),
            format!("<trace-query-result/>{secret}"),
            format!("<!DOCTYPE {secret}>"),
            document(&node(secret, ROW)),
            document(
                &format!("{0}{0}", node("time-profile", ""))
                    .replace("xpath='", &format!("xpath='{secret}")),
            ),
            change(&table(ROW), "demo (6)", &format!("{secret}\" bad")),
        ]);
    }
    assert_eq!(inputs.len(), 78);
    for text in &inputs {
        let message = read(text).unwrap_err().to_string();
        let shown = &text[..text.len().min(300)];
        assert!(!message.contains("s3cret"), "{shown}");
        assert!(message.len() < 400, "{shown}: {}", message.len());
    }
    // the model's own limits name no input either.
    let limits = Limits {
        label_bytes: 5,
        ..Limits::default()
    };
    let text = table(&stack("<frame name=\"s3cret\"/>"));
    let message = decode_as(Format::Instruments, text.as_bytes(), limits)
        .unwrap_err()
        .to_string();
    assert_eq!(
        message,
        "instruments: the recording exceeds 5 bytes in one name, at line 4"
    );
}

/// Every valid document of this file.
fn valid() -> Vec<String> {
    let escaped = table(ROW)
        .replace("name=\"start\"", "name='&#115;t&#x61;rt&quot;&apos;'")
        .replace(
            "<frame ref=\"10\"/>",
            "<frame ref=\"10\"><!-- c --></frame>",
        )
        .replace("1000001", "<![CDATA[1000]]>001");
    let tables = document(&format!(
        "{}\n{}",
        node("time-sample", "<row><frame ref=\"99\"/></row>"),
        node("time-profile", &format!("{ROW}\n{MORE}"))
    ));
    vec![
        table(ROW),
        table(&format!("{ROW}\n{MORE}")),
        table(BARE),
        table(REFS),
        escaped,
        tables,
    ]
}

/// xorshift64: the same mutations on every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }
}

#[test]
fn xml_cut_and_damaged_documents_fail_without_a_panic() {
    // the bytes that markup is made of, and a few that are not text.
    const MARKUP: &[u8] = b"<>/=\"'&;!?-[] \n#x019aefrt\0\xff\xc3";
    let started = Instant::now();
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let (mut read_ok, mut failed) = (0usize, 0usize);
    for text in valid() {
        assert!(read(&text).is_ok());
        let bytes = text.as_bytes();
        // every cut. only one that loses nothing but trailing
        // whitespace is still a document.
        let whole = text.trim_end().len();
        for cut in 0..bytes.len() {
            let result = decode_as(Format::Instruments, &bytes[..cut], Limits::default());
            assert_eq!(result.is_ok(), cut >= whole, "cut at {cut}");
        }
        let mut damaged = bytes.to_vec();
        for round in 0..3000 {
            let at = random.below(damaged.len());
            let was = damaged[at];
            damaged[at] = if round % 3 == 0 {
                random.next().to_le_bytes()[0]
            } else {
                MARKUP[random.below(MARKUP.len())]
            };
            match decode_as(Format::Instruments, &damaged, Limits::default()) {
                Ok(_) => read_ok += 1,
                Err(error) => {
                    failed += 1;
                    assert!(error.to_string().len() < 400);
                }
            }
            damaged[at] = was;
        }
    }
    // most damage is noticed, and some lands where nothing is read.
    assert_eq!(read_ok + failed, 18_000);
    assert!(
        failed > 9_000 && read_ok > 100,
        "{failed} failed, {read_ok} read"
    );
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn xml_a_long_table_is_read_row_by_row() {
    // the shape of a real export: each row defines its sample time and
    // refers to the rest. every 16th row defines a new backtrace.
    let mut text = table(ROW);
    text.truncate(text.find("\n</node>").unwrap());
    let rows_in = 60_000u64;
    let first = 9_007_199_254_740_993;
    let (mut id, mut stack_id) = (13, 9);
    for n in 1..rows_in {
        id += 1;
        write!(
            text,
            "\n<row><sample-time id=\"{id}\" fmt=\"00:00.000.000\">{}</sample-time>\
             <thread ref=\"2\"/><process ref=\"4\"/><core ref=\"6\"/><thread-state ref=\"7\"/>\
             <weight ref=\"8\"/>",
            first + n * 1_000_000
        )
        .unwrap();
        if n % 16 == 0 {
            stack_id = id + 1;
            write!(
                text,
                "<tagged-backtrace id=\"{stack_id}\"><frame id=\"{}\" name=\"f{}\" addr=\"0x{n:x}\">\
                 <binary ref=\"11\"/></frame><frame ref=\"13\"/></tagged-backtrace></row>",
                id + 2,
                n % 1000
            )
            .unwrap();
            id += 2;
        } else {
            write!(text, "<tagged-backtrace ref=\"{stack_id}\"/></row>").unwrap();
        }
    }
    text.push_str("\n</node>\n</trace-query-result>\n");
    let started = Instant::now();
    let p = read(&text).unwrap();
    let elapsed = started.elapsed();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.samples().len() as u64, rows_in);
    assert_eq!(t.total(), rows_in * 1_000_001);
    assert_eq!(
        (p.origin(), p.duration()),
        (i128::from(first), (rows_in - 1) * 1_000_000 + 1)
    );
    // the two of the first row, and f0 to f992 in steps of 8.
    assert_eq!((p.symbols().len(), p.path_count()), (127, 129));
    // a guard against quadratic work, far above what the read takes.
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
}

// ---- signposts ----

const MAIN: &str =
    r#"<thread fmt="Main"><tid>1</tid><process fmt="demo (6)"><pid>6</pid></process></thread>"#;
const WORKER: &str =
    r#"<thread fmt="Worker"><tid>2</tid><process fmt="demo (6)"><pid>6</pid></process></thread>"#;
const SIGNPOSTS: &str = "signposts \u{b7} Main \u{b7} demo (6)";

/// One row of a signpost table. An empty message is the sentinel that
/// the export writes for a signpost that says nothing.
fn post(time: u64, thread: &str, kind: &str, id: u64, name: &str, message: &str) -> String {
    let message = if message.is_empty() {
        "<sentinel/>".to_owned()
    } else {
        format!(
            "<os-log-metadata fmt=\"{message}\"><narrative-text>x</narrative-text>\
             <uint64>1</uint64></os-log-metadata>"
        )
    };
    format!(
        "<row><event-time>{time}</event-time>{thread}<process fmt=\"demo (6)\"/>\
         <event-type>{kind}</event-type><string>Process</string>\
         <os-signpost-identifier>{id}</os-signpost-identifier>\
         <signpost-name>{name}</signpost-name><format-string>f</format-string>\
         <sentinel/><subsystem>dev.demo</subsystem><category>PointsOfInterest</category>\
         {message}<return-location><uuid>U</uuid></return-location></row>"
    )
}

fn signposts(rows: &[String]) -> String {
    document(&node("os-signpost", &rows.join("\n")))
}

fn marks<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, &'a str)> {
    t.marks()
        .iter()
        .map(|m| (m.at, &*p.symbol(m.label).name))
        .collect()
}

/// the spans of a track: where each starts, its name and
/// what its begin said.
fn labels<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, &'a str, Option<&'a str>)> {
    t.spans()
        .iter()
        .map(|span| {
            let label = span.label.map(|label| p.label(label));
            (span.start, &*p.symbol(span.symbol).name, label)
        })
        .collect()
}

/// A frame of two phases on the main thread.
fn frame() -> Vec<String> {
    vec![
        post(100, MAIN, "Begin", 1, "frame", "serial=1"),
        post(110, MAIN, "Begin", 1, "build", ""),
        post(140, MAIN, "End", 1, "build", ""),
        post(140, MAIN, "Begin", 1, "paint", ""),
        post(190, MAIN, "End", 1, "paint", ""),
        post(200, MAIN, "End", 1, "frame", ""),
    ]
}

#[test]
fn signpost_intervals_become_spans_that_nest() {
    let p = read(&signposts(&frame())).unwrap();
    // the threads that the rows define hold no samples and are dropped.
    assert_eq!(track_names(&p), [SIGNPOSTS]);
    let t = &p.tracks()[0];
    assert_eq!((t.kind(), t.unit()), (Kind::Intervals, Unit::Time));
    assert_eq!((t.thread().pid, t.thread().tid), (Some(6), Some(1)));
    assert_eq!(&*t.thread().process, "demo");
    // each stretch belongs to the innermost interval. the
    // clock starts at the first signpost.
    assert_eq!(
        rows(&p, t),
        [
            (0, vec!["frame"], 10),
            (10, vec!["frame", "build"], 30),
            (40, vec!["frame", "paint"], 50),
            (90, vec!["frame"], 10),
        ]
    );
    // what the begin says is the label of its span, and of
    // no other span that starts with it.
    assert_eq!(
        labels(&p, t),
        [
            (0, "frame", Some("serial=1")),
            (10, "build", None),
            (40, "paint", None)
        ]
    );
    assert_eq!(marks(&p, t), []);
    // no time profile, no note about one.
    assert_eq!(
        p.notes(),
        ["Signposts appear as spans on the tracks named signposts (3 intervals)."]
    );
    assert_eq!(p.preferred(), None);
}

#[test]
fn signposts_that_are_all_events_are_noted_as_marks() {
    let rows = [
        post(5, MAIN, "Event", 0, "tick", ""),
        post(9, MAIN, "Event", 0, "tick", ""),
    ];
    let p = read(&signposts(&rows)).unwrap();
    assert_eq!(marks(&p, &p.tracks()[0]), [(0, "tick"), (4, "tick")]);
    // no interval was read, so no span is promised.
    assert_eq!(
        p.notes(),
        ["Signposts appear as marks on the tracks named signposts (2 events)."]
    );
}

#[test]
fn signposts_prefer_the_most_point_rows_not_weight_or_distinct_paths() {
    // Main has two repeated observations of the same stack at the same
    // tick. Worker has two different stacks and much greater weight.
    // The first track wins the raw row-count tie, not the heavier track.
    const SAMPLES: &str = r#"<row><sample-time>5</sample-time><thread id="1" fmt="Main"/>
  <weight>1</weight><backtrace id="2"><frame name="work"/></backtrace></row>
<row><sample-time>5</sample-time><thread ref="1"/>
  <weight>1</weight><backtrace ref="2"/></row>
<row><sample-time>6</sample-time><thread id="3" fmt="Worker"/>
  <weight>100</weight><backtrace><frame name="first"/></backtrace></row>
<row><sample-time>7</sample-time><thread ref="3"/>
  <weight>100</weight><backtrace><frame name="second"/></backtrace></row>"#;
    const EXTRA: &str = r#"<row><sample-time>8</sample-time><thread ref="3"/>
  <weight>100</weight><backtrace><frame name="second"/></backtrace></row>"#;
    // This export defines only an emitting thread, without any point
    // samples. Its marks cannot compete for the preferred point track.
    let events = signposts(&[
        post(1, MAIN, "Event", 0, "start", ""),
        post(2, MAIN, "Event", 0, "tick", ""),
        post(3, MAIN, "Event", 0, "end", ""),
    ]);
    for (extra, expected, worker_count) in [("", "Main", 2), (EXTRA, "Worker", 3)] {
        let samples = table(&format!("{SAMPLES}{extra}"));
        let plain = read(&samples).unwrap();
        assert_eq!(plain.preferred(), None);
        for text in [format!("{samples}{events}"), format!("{events}{samples}")] {
            let profile = read(&text).unwrap();
            assert_eq!(track_names(&profile), ["Main", "Worker", SIGNPOSTS]);
            let [main, worker, events] = profile.tracks() else {
                panic!();
            };
            assert_eq!((main.samples().len(), main.total()), (2, 2));
            assert_eq!(main.samples()[0], main.samples()[1]);
            assert_eq!(worker.samples().len(), worker_count);
            assert_eq!(worker.total(), worker_count as u64 * 100);
            assert_eq!(events.marks().len(), 3);
            let preferred = profile.preferred().map(|id| profile.track(id).name());
            assert_eq!(preferred, Some(expected));
        }
    }
}

#[test]
fn signpost_two_exports_of_one_run_in_one_file() {
    // the second table of an export has no schema, and here it repeats
    // the first by reference, as the export of a real run does.
    let numbered: Vec<String> = frame()
        .iter()
        .enumerate()
        .map(|(i, row)| row.replacen("<row>", &format!("<row id=\"{}\">", i + 1), 1))
        .collect();
    let again: String = frame().concat();
    let both = document(&format!(
        "{}<node xpath='//trace-toc[1]/run[1]/data[1]/table[11]'>{again}</node>",
        node("os-signpost", &numbered.join("\n"))
    ));
    // ROW defines ids 1 to 13, and so may the signposts.
    let samples = format!(
        "<row><sample-time id=\"1\">150</sample-time>{}<weight>7</weight>\
         <backtrace><frame id=\"2\" name=\"f\"/></backtrace></row>\
         <row><sample-time>160</sample-time>{}<weight>7</weight><backtrace><frame ref=\"2\"/>\
         </backtrace></row>",
        MAIN.replacen("<thread ", "<thread id=\"3\" ", 1),
        "<thread ref=\"3\"/>"
    );
    let events = both.replacen("<event-time>", "<event-time id=\"1\">", 1);
    for text in [
        format!("{}{events}", table(&samples)),
        format!("{events}{}", table(&samples)),
    ] {
        let p = read(&text).unwrap();
        let mut names = track_names(&p);
        names.sort_unstable();
        assert_eq!(names, ["Main \u{b7} demo (6)", SIGNPOSTS], "{text}");
        let spans = p.tracks().iter().find(|t| t.name() == SIGNPOSTS).unwrap();
        let points = p.tracks().iter().find(|t| t.name() != SIGNPOSTS).unwrap();
        // every signpost is there twice and counts once.
        assert_eq!(spans.samples().len(), 4);
        assert_eq!(spans.total(), 100);
        // the spans and the samples are of one thread, on
        // one clock.
        assert_eq!(spans.thread(), points.thread());
        assert_eq!(rows(&p, points), [(50, vec!["f"], 7), (60, vec!["f"], 7)]);
        // the stacks are what a question is asked of.
        let preferred = p.preferred().map(|id| p.track(id).name());
        assert_eq!(preferred, Some("Main \u{b7} demo (6)"));
        assert_eq!(p.notes().len(), 2);
    }
    // an export after the first may be empty, and two time
    // profiles are still one too many.
    let p = read(&format!("{}<trace-query-result/>", table(ROW))).unwrap();
    assert_eq!(p.tracks().len(), 1);
    let twice = error(&format!("{}{}", table(ROW), table(ROW)));
    assert!(
        twice.starts_with("multiple Time Profiler tables"),
        "{twice}"
    );
    // what is not an export still ends the import.
    let other = error(&format!("{}<other/>", table(ROW)));
    assert!(
        other.starts_with("expected an xctrace XML export"),
        "{other}"
    );
    // in an export of time profiles a table without a schema is still
    // refused: it is not taken for signposts.
    let unnamed = error(&document(&format!(
        "{}<node>{}</node>",
        node("time-profile", ROW),
        frame().concat()
    )));
    assert!(unnamed.starts_with("a table without a schema"), "{unnamed}");
}

#[test]
fn signpost_begins_and_ends_pair_by_identifier_and_name() {
    // the same name twice on one identifier: the last to begin ends
    // first.
    let nested = [
        post(0, MAIN, "Begin", 1, "b", ""),
        post(10, MAIN, "Begin", 1, "b", ""),
        post(20, MAIN, "End", 1, "b", ""),
        post(30, MAIN, "End", 1, "b", ""),
    ];
    let p = read(&signposts(&nested)).unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [
            (0, vec!["b"], 10),
            (10, vec!["b", "b"], 10),
            (20, vec!["b"], 10)
        ]
    );
    // two identifiers whose intervals cross: the later one has a track
    // of its own, and both keep their whole length.
    let crossing = [
        post(0, MAIN, "Begin", 1, "a", "one"),
        post(50, MAIN, "Begin", 2, "a", "two"),
        post(100, MAIN, "End", 1, "a", ""),
        post(150, MAIN, "End", 2, "a", ""),
        post(160, MAIN, "Begin", 1, "a", ""),
        post(170, MAIN, "End", 1, "a", ""),
    ];
    let p = read(&signposts(&crossing)).unwrap();
    assert_eq!(
        track_names(&p),
        [SIGNPOSTS, "signposts 2 \u{b7} Main \u{b7} demo (6)"]
    );
    let [first, second] = p.tracks() else {
        panic!("two tracks")
    };
    assert_eq!(rows(&p, first), [(0, vec!["a"], 100), (160, vec!["a"], 10)]);
    assert_eq!(rows(&p, second), [(50, vec!["a"], 100)]);
    assert_eq!(labels(&p, first), [(0, "a", Some("one")), (160, "a", None)]);
    assert_eq!(labels(&p, second), [(50, "a", Some("two"))]);
    assert_eq!(second.thread(), first.thread());
    assert_eq!(
        p.notes()[1],
        "Signpost intervals that cross another on their thread are on a track of their own (1)."
    );
    // an interval belongs to the thread that began it, and two that
    // start together nest by length whatever their order.
    let threads = [
        post(0, WORKER, "Begin", 7, "inner", ""),
        post(0, WORKER, "Begin", 7, "outer", ""),
        post(40, MAIN, "End", 7, "inner", ""),
        post(90, MAIN, "End", 7, "outer", ""),
    ];
    let p = read(&signposts(&threads)).unwrap();
    assert_eq!(track_names(&p), ["signposts \u{b7} Worker \u{b7} demo (6)"]);
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(0, vec!["outer", "inner"], 40), (40, vec!["outer"], 50)]
    );
    // the same identifier and name in two processes are two intervals.
    let other = MAIN
        .replace("demo (6)", "other (9)")
        .replace("<pid>6", "<pid>9");
    let processes = [
        post(0, MAIN, "Begin", 1, "a", ""),
        post(10, &other, "Begin", 1, "a", ""),
        post(20, MAIN, "End", 1, "a", ""),
        post(50, &other, "End", 1, "a", ""),
    ];
    let p = read(&signposts(&processes)).unwrap();
    let totals: Vec<u64> = p.tracks().iter().map(Track::total).collect();
    assert_eq!(totals, [20, 40]);
}

#[test]
fn signpost_names_messages_and_events() {
    let rows = [
        post(5, MAIN, "Event", 0, "clock", "uptime_ns=94,977"),
        post(10, MAIN, "Begin", 1, " ", "a &lt;b&gt;"),
        post(15, MAIN, "Event", 0, "tick", ""),
        post(20, MAIN, "End", 1, " ", "ignored"),
        post(30, WORKER, "Event", 0, "tick", ""),
    ];
    let p = read(&signposts(&rows)).unwrap();
    assert_eq!(
        track_names(&p),
        [SIGNPOSTS, "signposts \u{b7} Worker \u{b7} demo (6)"]
    );
    let [main, worker] = p.tracks() else {
        panic!("two tracks")
    };
    // an interval without a name has one.
    assert_eq!(self::rows(&p, main), [(5, vec!["[no name]"], 10)]);
    // an event is a mark, with what it says after its name.
    assert_eq!(
        marks(&p, main),
        [(0, "clock: uptime_ns=94,977"), (10, "tick")]
    );
    assert_eq!(labels(&p, main), [(5, "[no name]", Some("a <b>"))]);
    // what a begin or an end says is not a function of the recording.
    let mut symbols: Vec<&str> = p.symbols().iter().map(|s| &*s.name).collect();
    symbols.sort_unstable();
    assert_eq!(symbols, ["[no name]", "clock: uptime_ns=94,977", "tick"]);
    // a thread with events only has a track for them.
    assert_eq!(worker.samples().len(), 0);
    assert_eq!(marks(&p, worker), [(25, "tick")]);
}

#[test]
fn signpost_intervals_that_touch_are_two_whatever_the_order_of_the_instant() {
    // two frames back to back on one identifier: the second begins at
    // the tick where the first ends. the export writes the two rows of
    // that tick in either order.
    let begin = post(200, MAIN, "Begin", 1, "frame", "serial=2");
    let end = post(200, MAIN, "End", 1, "frame", "");
    for instant in [[&end, &begin], [&begin, &end]] {
        let mut rows = vec![post(100, MAIN, "Begin", 1, "frame", "serial=1")];
        rows.extend(instant.map(String::clone));
        rows.push(post(300, MAIN, "End", 1, "frame", ""));
        let p = read(&signposts(&rows)).unwrap();
        let t = &p.tracks()[0];
        assert_eq!(
            labels(&p, t),
            [
                (0, "frame", Some("serial=1")),
                (100, "frame", Some("serial=2"))
            ]
        );
        assert_eq!(
            self::rows(&p, t),
            [(0, vec!["frame"], 100), (100, vec!["frame"], 100)]
        );
        assert_eq!(
            p.notes(),
            ["Signposts appear as spans on the tracks named signposts (2 intervals)."]
        );
    }
    // a phase ends and the next begins in one tick, inside a frame
    // that began in the tick of its first phase.
    let rows = [
        post(100, MAIN, "Begin", 1, "build", ""),
        post(100, MAIN, "Begin", 1, "frame", "serial=1"),
        post(150, MAIN, "Begin", 1, "paint", ""),
        post(150, MAIN, "End", 1, "build", ""),
        post(200, MAIN, "End", 1, "frame", ""),
        post(200, MAIN, "End", 1, "paint", ""),
    ];
    let p = read(&signposts(&rows)).unwrap();
    assert_eq!(track_names(&p), [SIGNPOSTS]);
    assert_eq!(
        self::rows(&p, &p.tracks()[0]),
        [
            (0, vec!["frame", "build"], 50),
            (50, vec!["frame", "paint"], 50)
        ]
    );
}

#[test]
fn signpost_an_end_closes_the_begin_of_its_own_thread() {
    // two threads use one identifier and one name, and their intervals
    // cross.
    let rows = [
        post(100, MAIN, "Begin", 7, "work", "main"),
        post(105, WORKER, "Begin", 7, "work", "worker"),
        post(110, MAIN, "End", 7, "work", ""),
        post(115, WORKER, "End", 7, "work", ""),
    ];
    let p = read(&signposts(&rows)).unwrap();
    let [main, worker] = p.tracks() else {
        panic!("two tracks")
    };
    assert_eq!(labels(&p, main), [(0, "work", Some("main"))]);
    assert_eq!(self::rows(&p, main), [(0, vec!["work"], 10)]);
    assert_eq!(labels(&p, worker), [(5, "work", Some("worker"))]);
    assert_eq!(self::rows(&p, worker), [(5, vec!["work"], 10)]);
    // an end on a thread that began nothing closes the last begin of
    // the others, and the interval stays on the thread of its begin.
    let rows = [
        post(100, MAIN, "Begin", 7, "work", "first"),
        post(105, MAIN, "Begin", 7, "work", "second"),
        post(110, WORKER, "End", 7, "work", ""),
        post(120, MAIN, "End", 7, "work", ""),
    ];
    let p = read(&signposts(&rows)).unwrap();
    assert_eq!(track_names(&p), [SIGNPOSTS]);
    assert_eq!(
        labels(&p, &p.tracks()[0]),
        [(0, "work", Some("first")), (5, "work", Some("second"))]
    );
    assert_eq!(
        self::rows(&p, &p.tracks()[0]),
        [
            (0, vec!["work"], 5),
            (5, vec!["work", "work"], 5),
            (10, vec!["work"], 10)
        ]
    );
}

#[test]
fn signpost_tables_are_told_apart_by_their_schema_wherever_they_stand() {
    let frame = frame().join("\n");
    let other = node("os-log", "<row><time>1</time></row>");
    for text in [
        format!("{}{other}", node("os-signpost", &frame)),
        format!("{other}{}", node("os-signpost", &frame)),
        format!("{other}{}{other}", node("os-signpost", &frame)),
    ] {
        let p = read(&document(&text)).unwrap();
        assert_eq!(track_names(&p), [SIGNPOSTS], "{text}");
        assert_eq!(p.tracks()[0].spans().len(), 3);
    }
}

#[test]
fn signpost_what_is_not_shown_is_not_kept_as_a_function() {
    let mut rows = Vec::new();
    for i in 0..20u64 {
        rows.push(post(100 + i * 10, MAIN, "Begin", 1, "frame", ""));
        let took = format!("took {i}");
        rows.push(post(105 + i * 10, MAIN, "End", 1, "frame", &took));
    }
    let text = signposts(&rows);
    let p = read(&text).unwrap();
    let names: Vec<&str> = p.symbols().iter().map(|s| &*s.name).collect();
    assert_eq!(names, ["frame"]);
    // and takes nothing from the symbols that the model allows.
    let limits = Limits {
        symbols: 1,
        ..Limits::default()
    };
    decode_as(Format::Instruments, text.as_bytes(), limits).unwrap();
    // the text of all signposts together is bounded like the names.
    let limits = Limits {
        text_bytes: 64,
        ..Limits::default()
    };
    let error = decode_as(Format::Instruments, text.as_bytes(), limits).unwrap_err();
    assert!(error.to_string().contains("bytes of names"), "{error}");
}

#[test]
fn signpost_any_order_of_rows_gives_the_intervals_that_were_made() {
    let mut random = Random(0x0BAD_5EED_1234_5678);
    for round in 0..500 {
        let count = 1 + random.below(14);
        // (thread, name, start, end)
        let mut made = Vec::new();
        let mut rows = Vec::new();
        for id in 0..count {
            let (thread, tid) = [(MAIN, 1), (WORKER, 2)][random.below(2)];
            let start = 1000 + u64::try_from(random.below(30)).unwrap();
            let end = start + u64::try_from(random.below(12)).unwrap();
            let name = ["a", "b", "c"][random.below(3)];
            let message = if random.below(3) == 0 { "m" } else { "" };
            // one identifier for each: nothing is ambiguous.
            let id = u64::try_from(id).unwrap();
            rows.push(post(start, thread, "Begin", id, name, message));
            rows.push(post(end, thread, "End", id, name, ""));
            made.push((tid, name, start, end));
        }
        for i in (1..rows.len()).rev() {
            rows.swap(i, random.below(i + 1));
        }
        let long = made.iter().filter(|made| made.2 != made.3).count();
        let Ok(p) = read(&signposts(&rows)) else {
            // nothing but intervals of no length is no recording.
            assert_eq!(long, 0, "round {round}: {rows:#?}");
            continue;
        };
        let origin = u64::try_from(p.origin()).unwrap();
        let spans: usize = p.tracks().iter().map(|t| t.spans().len()).sum();
        let left_out = p.notes().iter().any(|note| note.contains("deep are"));
        if left_out {
            continue;
        }
        assert_eq!(spans, long, "round {round}: {rows:#?}");
        let mut got = Vec::new();
        for t in p.tracks() {
            let tid = t.thread().tid.unwrap();
            for span in t.spans() {
                let name = &*p.symbol(span.symbol).name;
                got.push((tid, name, span.start + origin, span.end + origin));
            }
        }
        got.sort_unstable();
        made.retain(|made| made.2 != made.3);
        made.sort_unstable();
        assert_eq!(got, made, "round {round}");
    }
}

#[test]
fn signpost_what_does_not_pair_is_left_out_and_counted() {
    let rows = [
        post(0, MAIN, "Begin", 1, "open", ""),
        post(10, MAIN, "End", 1, "never began", ""),
        post(20, MAIN, "Begin", 2, "instant", ""),
        post(20, MAIN, "End", 2, "instant", ""),
        post(30, MAIN, "Begin", 3, "kept", ""),
        post(40, MAIN, "End", 3, "kept", ""),
        // an end before its begin in the document pairs all the same.
        post(60, MAIN, "End", 4, "late", ""),
        post(50, MAIN, "Begin", 4, "late", ""),
    ];
    let p = read(&signposts(&rows)).unwrap();
    assert_eq!(
        self::rows(&p, &p.tracks()[0]),
        [(30, vec!["kept"], 10), (50, vec!["late"], 10)]
    );
    assert_eq!(
        p.notes(),
        [
            "Signposts appear as spans on the tracks named signposts (2 intervals).",
            "Signposts that have a begin without an end, or an end without a begin are left out (2).",
            "Signposts that begin and end at the same instant are left out (1).",
        ]
    );
}

#[test]
fn signpost_intervals_cross_eight_deep_and_no_deeper() {
    let mut rows = Vec::new();
    for i in 0..10 {
        rows.push(post(i, MAIN, "Begin", i, "a", ""));
    }
    for i in 0..10 {
        rows.push(post(100 + i, MAIN, "End", i, "a", ""));
    }
    let p = read(&signposts(&rows)).unwrap();
    assert_eq!(p.tracks().len(), 8);
    assert_eq!(
        p.tracks()[7].name(),
        "signposts 8 \u{b7} Main \u{b7} demo (6)"
    );
    assert!(p.tracks().iter().all(|t| t.total() == 100));
    assert_eq!(
        p.notes(),
        [
            "Signposts appear as spans on the tracks named signposts (8 intervals).",
            "Signpost intervals that cross another on their thread are on a track of their own (7).",
            "Signpost intervals that cross one another more than 8 deep are left out (2).",
        ]
    );
}

#[test]
fn signpost_what_a_row_must_hold() {
    let good = post(1, MAIN, "Begin", 1, "a", "");
    let missing = "a signpost without an event-time, a thread, an event-type or a name";
    for (from, to, message) in [
        ("<event-time>1</event-time>", "", missing),
        (MAIN, "", missing),
        ("<event-type>Begin</event-type>", "", missing),
        ("<signpost-name>a</signpost-name>", "", missing),
        (
            "<event-type>Begin</event-type>",
            "<event-type>Start</event-type>",
            "an event-type that is not Begin, End or Event",
        ),
        (
            "<event-time>1</event-time>",
            "<event-time>-1</event-time>",
            "a event-time that is not an unsigned 64-bit integer",
        ),
        (
            "<signpost-name>a</signpost-name>",
            "<signpost-name ref=\"99\"/>",
            UNRESOLVED,
        ),
        (
            "<event-type>Begin</event-type>",
            "<event-type>Begin</event-type><event-type>End</event-type>",
            "a sample with one field twice",
        ),
    ] {
        let text = signposts(&[change(&good, from, to), post(2, MAIN, "End", 1, "a", "")]);
        let failed = error(&text);
        assert!(failed.contains(message), "{from} -> {to}: {failed}");
    }
    // the identifier may be missing, and what a signpost holds besides
    // is not read.
    let bare = change(
        &good,
        "<os-signpost-identifier>1</os-signpost-identifier>",
        "",
    );
    let end = change(
        &post(2, MAIN, "End", 0, "a", ""),
        "<os-signpost-identifier>0</os-signpost-identifier>",
        "",
    );
    let p = read(&signposts(&[bare, end])).unwrap();
    assert_eq!(p.tracks()[0].total(), 1);
}

#[test]
fn signpost_damaged_documents_fail_without_a_panic() {
    const MARKUP: &[u8] = b"<>/=\"'&;!?-[] \n#x019aefrt\0\xff\xc3";
    let started = Instant::now();
    let mut random = Random(0x51_6E_70_6F_73_74);
    let crossing = [
        post(0, MAIN, "Begin", 1, "a", "one"),
        post(50, WORKER, "Begin", 2, "a", "two"),
        post(60, MAIN, "Event", 0, "clock", "t=1"),
        post(100, MAIN, "End", 1, "a", ""),
        post(150, MAIN, "End", 2, "a", ""),
    ];
    let (mut read_ok, mut failed) = (0usize, 0usize);
    for text in [
        signposts(&frame()),
        signposts(&crossing),
        format!("{}{}", table(ROW), signposts(&frame())),
    ] {
        assert!(read(&text).is_ok());
        let bytes = text.as_bytes();
        for cut in 0..bytes.len() {
            let _ = decode_as(Format::Instruments, &bytes[..cut], Limits::default());
        }
        let mut damaged = bytes.to_vec();
        for round in 0..3000 {
            let at = random.below(damaged.len());
            let was = damaged[at];
            damaged[at] = if round % 3 == 0 {
                random.next().to_le_bytes()[0]
            } else {
                MARKUP[random.below(MARKUP.len())]
            };
            match decode_as(Format::Instruments, &damaged, Limits::default()) {
                Ok(_) => read_ok += 1,
                Err(error) => {
                    failed += 1;
                    assert!(error.to_string().len() < 400);
                }
            }
            damaged[at] = was;
        }
    }
    assert_eq!(read_ok + failed, 9_000);
    assert!(
        failed > 3_000 && read_ok > 100,
        "{failed} failed, {read_ok} read"
    );
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn existing_mixed_cpu_export_with_hitch_table_prefix_stays_a_cpu_profile() {
    let hitch = include_str!("../fixtures/instruments/hitches.xml");
    let cpu = table(&format!("{ROW}{MORE}"));
    let expected = decode_as(Format::Instruments, cpu.as_bytes(), Limits::default()).unwrap();
    let mixed = format!("{hitch}{cpu}");
    let actual = decode_as(Format::Instruments, mixed.as_bytes(), Limits::default()).unwrap();
    assert_eq!(actual.tracks().len(), expected.tracks().len());
    assert_eq!(actual.origin(), expected.origin());
    assert_eq!(actual.tracks()[0].samples(), expected.tracks()[0].samples());
}

#[test]
fn malformed_hitch_only_exports_cannot_fall_back_to_empty_success() {
    let h = include_str!("../fixtures/instruments/hitches.xml");
    let u = include_str!("../fixtures/instruments/hitches-updates.xml");
    let no_hitches = format!(
        "{}</node></trace-query-result>",
        h.split_once("<row>").unwrap().0
    );
    let missing_outer = u.replace("<uint32 id=\"8\" fmt=\"92\">92</uint32>", "<sentinel/>");
    let unknown_system = h.replace(
        "<boolean id=\"6\" fmt=\"No\">0</boolean>",
        "<sentinel id=\"6\"/>",
    );
    for (xml, expected) in [
        (
            format!("{no_hitches}{u}"),
            "valid hitch exports, no matched app updates",
        ),
        (
            format!("{h}{missing_outer}"),
            "missing numeric hitch column",
        ),
        (
            format!("{unknown_system}{u}"),
            "missing numeric hitch column",
        ),
        (
            h.to_owned(),
            "one hitches and one hitches-updates export are required",
        ),
    ] {
        let error = decode_as(Format::Instruments, xml.as_bytes(), Limits::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn explicit_hitch_run_uses_strict_pair_not_generic_cpu_fallback() {
    let h = include_str!("../fixtures/instruments/hitches.xml");
    let u = include_str!("../fixtures/instruments/hitches-updates.xml");
    let pair = format!("{h}\n{u}");
    let expected = decode_as(Format::Instruments, pair.as_bytes(), Limits::default()).unwrap();
    let actual = evp_import::decode_hitches(pair.as_bytes(), Limits::default(), 1).unwrap();
    assert_eq!(format!("{expected:?}"), format!("{actual:?}"));
    assert!(
        evp_import::decode_hitches(pair.as_bytes(), Limits::default(), 2)
            .unwrap_err()
            .to_string()
            .contains("requested run")
    );
    let mixed = format!("{h}{}", table(&format!("{ROW}{MORE}")));
    assert!(decode_as(Format::Instruments, mixed.as_bytes(), Limits::default()).is_ok());
    assert!(evp_import::decode_hitches(mixed.as_bytes(), Limits::default(), 1).is_err());
    let mismatched = format!("{h}{}", u.replace("run[1]", "run[2]"));
    assert!(evp_import::decode_hitches(mismatched.as_bytes(), Limits::default(), 1).is_err());
}

#[test]
fn recorded_images_keep_distinct_identities_and_refs_do_not_add_rows() {
    let frames = r#"<frame name="f"><binary id="41" name="/private/work/app" UUID="bad79f53-22d5-3a4a-93c9-19a4ed747996" arch="arm64" path="/private/bin/app" load-addr="0x1"/></frame>
    <frame name="g"><binary ref="41"/></frame>
    <frame name="h"><binary name="app" UUID="CCB18673-AC70-3323-9B11-731D4EA8BFFA" arch="arm64e.x1"/></frame>
    <frame name="i"><binary name="app"/></frame>
    <frame name="j"><binary name="app" UUID="00000000-0000-0000-0000-000000000000" arch="arm64 &amp; x86"/></frame>
    <frame name="k"><binary name="app" UUID="BAD79F53-22D5-3A4A-93C9-19A4ED747996" UUID="CCB18673-AC70-3323-9B11-731D4EA8BFFA" arch="arm64" arch="x86_64"/></frame>
    <frame name="l"><binary name="app" UUID="not-a-uuid" arch="x86_64"/></frame>"#;
    let profile = read(&table(&stack(frames))).unwrap();
    let catalog = profile.images().unwrap();
    let entries = catalog.entries();
    assert_eq!(catalog.omitted(), 0);
    assert_eq!(entries.len(), 6);
    assert!(entries.iter().all(|image| &*image.module == "app"));
    let identity = |i: usize| {
        (
            entries[i].mach_o_uuid.as_deref(),
            entries[i].architecture.as_deref(),
        )
    };
    assert_eq!(
        identity(0),
        (Some("BAD79F53-22D5-3A4A-93C9-19A4ED747996"), Some("arm64"))
    );
    assert_eq!(
        identity(1),
        (
            Some("CCB18673-AC70-3323-9B11-731D4EA8BFFA"),
            Some("arm64e.x1")
        )
    );
    for i in 2..5 {
        assert_eq!(identity(i), (None, None));
    }
    assert_eq!(identity(5), (None, Some("x86_64")));
    assert_eq!(profile.tracks()[0].total(), 1);
    assert_eq!(profile.symbols().len(), 7);
}

#[test]
fn recorded_image_metadata_count_and_byte_caps_do_not_drop_samples() {
    for (name, expected, total) in [("app".to_owned(), 1024, 1030), ("x".repeat(4096), 253, 270)] {
        let one = stack(&format!(
            "<frame name=\"f\"><binary name=\"{name}\" UUID=\"BAD79F53-22D5-3A4A-93C9-19A4ED747996\" arch=\"arm64\"/></frame>"
        ));
        let profile = read(&table(&one.repeat(total))).unwrap();
        let catalog = profile.images().unwrap();
        assert_eq!(catalog.entries().len(), expected);
        assert_eq!(catalog.omitted(), total - expected);
        assert_eq!(
            profile.tracks().iter().map(Track::total).sum::<u64>(),
            total as u64
        );
        assert_eq!(
            profile
                .tracks()
                .iter()
                .map(|t| t.samples().len())
                .sum::<usize>(),
            total
        );
    }
}

#[test]
fn recorded_image_identity_validation_does_not_guess() {
    let good = "BAD79F53-22D5-3A4A-93C9-19A4ED747996";
    let cases = [
        (
            format!(
                "UUID=\"{good}\" UUID=\"{good}\" UUID=\"{good}\" arch=\"arm64\" arch=\"arm64\" arch=\"arm64\""
            ),
            None,
            None,
        ),
        (
            format!(
                "UUID=\"{}\" arch=\"12345678901234567890123456789012\"",
                good.replace('-', "_")
            ),
            None,
            Some("12345678901234567890123456789012"),
        ),
        (
            format!("UUID=\"{good}\" arch=\"123456789012345678901234567890123\""),
            Some(good),
            None,
        ),
        (
            format!("UUID=\"{}\" arch=\"arm64\"", good.replace("BAD", "BAX")),
            None,
            Some("arm64"),
        ),
    ];
    for (attrs, uuid, arch) in cases {
        let profile = read(&table(&stack(&format!(
            "<frame name=\"f\"><binary name=\"app\" {attrs}/></frame>"
        ))))
        .unwrap();
        let entry = &profile.images().unwrap().entries()[0];
        assert_eq!(
            (entry.mach_o_uuid.as_deref(), entry.architecture.as_deref()),
            (uuid, arch)
        );
    }
    assert!(read(&table(BARE)).unwrap().images().is_none());
}

#[test]
fn recorded_image_identity_stops_at_its_own_opening_tag() {
    let p = read(&table(&stack(
        r#"<frame name="f"><binary name="outer" path="folder>a&amp;b" UUID="BAD79F53-22D5-3A4A-93C9-19A4ED747996" arch="arm64">
           <binary name="inner" UUID="CCB18673-AC70-3323-9B11-731D4EA8BFFA" arch="x86_64"/>
           <other UUID="00000000-0000-0000-0000-000000000000" arch="wrong"/></binary></frame>"#,
    )))
    .unwrap();
    let images = p.images().unwrap().entries();
    assert_eq!(images.len(), 2);
    assert_eq!(
        (
            &*images[0].module,
            images[0].mach_o_uuid.as_deref(),
            images[0].architecture.as_deref()
        ),
        (
            "inner",
            Some("CCB18673-AC70-3323-9B11-731D4EA8BFFA"),
            Some("x86_64")
        )
    );
    assert_eq!(
        (
            &*images[1].module,
            images[1].mach_o_uuid.as_deref(),
            images[1].architecture.as_deref()
        ),
        (
            "outer",
            Some("BAD79F53-22D5-3A4A-93C9-19A4ED747996"),
            Some("arm64")
        )
    );
    assert_eq!(&*p.symbols()[0].module, "outer");
    assert_eq!(p.tracks()[0].total(), 1);
}

#[test]
fn observed_source_lines_survive_references_and_lazy_site_activation() {
    let frames = [
        r#"<frame id="10" name="f"><source><path id="21">/private/one/v.c</path></source></frame>"#,
        r#"<frame id="12" name="f"><source id="13" line="7"><path ref="21"/></source></frame>"#,
        r#"<frame ref="12"/>"#,
        r#"<frame name="f"><source ref="13"/></frame>"#,
        r#"<frame name="f"><source line="9"><path ref="21"/></source></frame>"#,
        r#"<frame name="f"><source line="7"><path>/private/two/v.c</path></source></frame>"#,
        r#"<frame ref="10"/>"#,
        r#"<frame id="14" name="unlocated"/>"#,
        r#"<frame ref="14"/>"#,
    ];
    let text = frames.iter().map(|f| stack(f)).collect::<String>();
    let p = read(&table(&text)).unwrap();
    let paths: Vec<_> = p.tracks().iter().map(|t| t.samples()[0].path).collect();
    assert_eq!(p.symbols().len(), 3);
    assert_eq!(paths.len(), 9);
    for (path, line) in paths.iter().zip([0, 7, 7, 7, 9, 7, 0]) {
        assert_eq!(p.frame_location(*path), Some(("v.c", line)));
        assert_eq!(p.symbol(p.leaf(*path).unwrap()).line, 0);
    }
    assert_eq!(p.logical_path(paths[0]), p.logical_path(paths[1]));
    assert_eq!(p.logical_path(paths[1]), p.logical_path(paths[4]));
    assert_ne!(p.logical_path(paths[1]), p.logical_path(paths[5]));
    assert_eq!(paths[0], paths[6]);
    assert_eq!(paths[1], paths[2]);
    assert_eq!(paths[1], paths[3]);
    assert_ne!(paths[1], paths[4]);
    assert_ne!(paths[1], paths[5]);
    assert_eq!(paths[7], paths[8]);
    assert_eq!(p.frame_location(paths[7]), Some(("", 0)));
    assert_eq!(
        p.symbol(p.leaf(paths[7]).unwrap()).name.as_ref(),
        "unlocated"
    );
    assert_eq!(p.tracks().iter().map(Track::total).sum::<u64>(), 9);
}

#[test]
fn invalid_or_missing_observed_lines_stay_unknown() {
    for attrs in [
        "",
        "line='0'",
        "line=''",
        "line='-1'",
        "line='4294967296'",
        "line='1' line='1'",
        "line='1' line='2'",
        "line='&#49;'",
        "line=' 3'",
        "line='00000000001'",
    ] {
        let text = table(&stack(&format!(
            "<frame name=\"f\"><source {attrs}><path>/private/v.c</path></source></frame>"
        )));
        let p = read(&text).unwrap();
        let path = p.tracks()[0].samples()[0].path;
        assert_eq!(p.frame_location(path), Some(("v.c", 0)), "{attrs}");
        assert!(!p.has_sampled_sites(), "{attrs}");
    }
    let p = read(&table(&stack(
        "<frame name='f'><source line='3'><path>/private/</path></source></frame>",
    )))
    .unwrap();
    assert_eq!(
        p.frame_location(p.tracks()[0].samples()[0].path),
        Some(("", 0))
    );
    let p = read(&table(&stack(
        "<frame name='f'><source line='4294967295'><path>/v.c</path></source></frame>",
    )))
    .unwrap();
    assert_eq!(
        p.frame_location(p.tracks()[0].samples()[0].path),
        Some(("v.c", u32::MAX))
    );
}

#[test]
fn observed_line_reread_stays_inside_its_own_source_tag() {
    let p = read(&table(&stack(
        r#"<frame name="f"><source fmt="quoted > &amp;" line="37"><path>/private/v.c</path></source></frame>"#,
    ))).unwrap();
    assert_eq!(
        p.frame_location(p.tracks()[0].samples()[0].path),
        Some(("v.c", 37))
    );
}

#[test]
fn recorded_inline_evidence_is_physical_and_survives_refs() {
    let frames = [
        r#"<frame id="21" name="f" inlined="true"><source id="22" line="7"><path>/private/f.rs</path></source></frame>"#,
        r#"<frame id="23" name="f"><source ref="22"/></frame>"#,
        r#"<frame ref="21"/>"#,
        r#"<frame name="f" inlined="false"><source ref="22"/></frame>"#,
        r#"<frame name="f" inlined="true"><source ref="22"/></frame>"#,
        r#"<frame id="24" name="g" inlined="true"/>"#,
        r#"<frame name="g"/>"#,
        r#"<frame ref="24"/>"#,
    ];
    let p = read(&table(&frames.iter().map(|f| stack(f)).collect::<String>())).unwrap();
    let paths: Vec<_> = p.tracks().iter().map(|t| t.samples()[0].path).collect();
    assert_eq!(p.symbols().len(), 2);
    assert_eq!(paths.len(), 8);
    for (&path, expected) in paths
        .iter()
        .zip([true, false, true, false, true, true, false, true])
    {
        let site = p.site(p.frame_site(path).unwrap());
        assert_eq!(site.recorded_inlined, expected);
        assert_eq!(p.symbol(site.symbol).line, 0);
    }
    assert_eq!(paths[0], paths[2]);
    assert_eq!(paths[0], paths[4]);
    assert_eq!(paths[1], paths[3]);
    assert_ne!(paths[0], paths[1]);
    assert_eq!(p.logical_path(paths[0]), p.logical_path(paths[1]));
    assert_eq!(paths[5], paths[7]);
    assert_ne!(paths[5], paths[6]);
    assert_eq!(p.logical_path(paths[5]), p.logical_path(paths[6]));
    assert_eq!(p.frame_location(paths[0]), Some(("f.rs", 7)));
    assert_eq!(p.frame_location(paths[5]), Some(("", 0)));
    assert_eq!(p.tracks().iter().map(Track::total).sum::<u64>(), 8);
}

#[test]
fn invalid_or_duplicate_inline_evidence_is_unknown() {
    for attrs in [
        "",
        "inlined='false'",
        "inlined='1'",
        "inlined='TRUE'",
        "inlined=''",
        "inlined='tr&#117;e'",
        "inlined='true' inlined='false'",
        "inlined='true' inlined='true'",
        "note='inlined=&quot;true&quot;'",
    ] {
        let p = read(&table(&stack(&format!("<frame name='f' {attrs}/>")))).unwrap();
        let site = p.site(p.frame_site(p.tracks()[0].samples()[0].path).unwrap());
        assert!(!site.recorded_inlined, "{attrs}");
        assert!(!p.has_sampled_sites(), "{attrs}");
    }
    let p = read(&table(&stack(
        "<frame name='f' note='>'><binary name='bin' inlined='true'/></frame>",
    )))
    .unwrap();
    let site = p.site(p.frame_site(p.tracks()[0].samples()[0].path).unwrap());
    assert!(!site.recorded_inlined);
}
