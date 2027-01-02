//! Read a recording in any supported format into a profile.
//!
//! [`open`] reads a path, [`read_from`] a stream and [`decode`] bytes.
//! All remove one layer of gzip, find the format and run its decoder. A
//! caller that knows the format can name it in [`Options`].

mod bpftrace;
mod budget;
mod chrome;
mod cpuprofile;
mod demangle;
mod detect;
mod error;
mod firefox;
mod folded;
mod index;
mod instruments;
mod json;
mod lanes;
mod perf;
mod position;
mod pprof;
mod proto;
mod sample;
mod source;
mod speedscope;
mod text;

pub use error::{ImportError, PERF_EXPORT};
pub use evp_model::Limits;
pub use source::{MAX_BYTES, MAX_PERF_BYTES};

use error::Flaw;
use evp_model::Profile;
use json::Json;
use source::{BLOCK, Blocks};
use std::io::Read;
use std::path::Path;

/// The formats that can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// The profile message of Go's `runtime/pprof` and of the pprof tool.
    Pprof,
    /// One call path and a weight per line.
    Folded,
    /// The call graph of a macOS `sample` report.
    Sample,
    /// The text that Linux `perf script` prints.
    PerfScript,
    /// Trace Event JSON, as an array of events or an object that holds
    /// one under `traceEvents`.
    ChromeTrace,
    /// A V8 `.cpuprofile`.
    CpuProfile,
    /// A processed profile of the Firefox Profiler, which Samply also
    /// writes.
    Firefox,
    /// A speedscope file.
    Speedscope,
    /// The XML that `xctrace export` writes for a Time Profiler table.
    Instruments,
    /// The maps that bpftrace prints, as text or as JSON.
    Bpftrace,
}

impl Format {
    pub const ALL: [Self; 10] = [
        Self::Pprof,
        Self::Folded,
        Self::Sample,
        Self::PerfScript,
        Self::ChromeTrace,
        Self::CpuProfile,
        Self::Firefox,
        Self::Speedscope,
        Self::Instruments,
        Self::Bpftrace,
    ];

    /// The name a profile reports as its format, and the name a caller
    /// uses to ask for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pprof => pprof::FORMAT,
            Self::Folded => folded::FORMAT,
            Self::Sample => sample::FORMAT,
            Self::PerfScript => perf::FORMAT,
            Self::ChromeTrace => chrome::FORMAT,
            Self::CpuProfile => cpuprofile::FORMAT,
            Self::Firefox => firefox::FORMAT,
            Self::Speedscope => speedscope::FORMAT,
            Self::Instruments => instruments::FORMAT,
            Self::Bpftrace => bpftrace::FORMAT,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.name() == name)
    }
}

pub use pprof::{
    LabelPredicate, NumericLabelInventory, NumericLabelPredicate, NumericLabelRow,
    NumericLabelsQuery, NumericWeight,
};

/// Inventory exact numeric label values in a pprof file without resolving stacks.
pub fn open_pprof_num_labels(
    path: &Path,
    query: NumericLabelsQuery<'_>,
    limits: Limits,
    max_bytes: u64,
) -> Result<NumericLabelInventory, ImportError> {
    let meta = path.metadata()?;
    let size = meta.is_file().then_some(meta.len());
    pprof_num_labels_stream(std::fs::File::open(path)?, size, query, limits, max_bytes)
}

/// Inventory a stream, possibly gzip compressed, without constructing a Profile.
pub fn read_pprof_num_labels(
    input: impl Read,
    query: NumericLabelsQuery<'_>,
    limits: Limits,
    max_bytes: u64,
) -> Result<NumericLabelInventory, ImportError> {
    pprof_num_labels_stream(input, None, query, limits, max_bytes)
}

fn pprof_num_labels_stream(
    mut input: impl Read,
    size: Option<u64>,
    query: NumericLabelsQuery<'_>,
    limits: Limits,
    max_bytes: u64,
) -> Result<NumericLabelInventory, ImportError> {
    if size.is_some_and(|size| size > max_bytes) {
        return Err(ImportError::TooLarge { limit: max_bytes });
    }
    let head_limit = BLOCK.min(usize::try_from(max_bytes.saturating_add(1)).unwrap_or(usize::MAX));
    let head = source::start(&mut input, size, head_limit)?;
    let bytes = source::rest(head, input, max_bytes, size)?;
    // The ordinary payload accepts one gzip layer and strips its BOM.
    let bytes = detect::strip_bom(&bytes);
    pprof::inventory(bytes, limits, query).map_err(|flaw| flaw.in_format(pprof::FORMAT))
}

#[cfg(feature = "pprof-weights")]
pub use pprof::{WeightInventory, WeightPeriod, WeightRow, WeightTotals};

/// Inventory exact raw signed pprof measurements, without resolving stack references.
#[cfg(feature = "pprof-weights")]
#[cold]
#[inline(never)]
pub fn open_pprof_weights(
    path: &Path,
    limits: Limits,
    max_bytes: u64,
) -> Result<WeightInventory, ImportError> {
    let meta = path.metadata()?;
    let size = meta.is_file().then_some(meta.len());
    pprof_weights_stream(std::fs::File::open(path)?, size, limits, max_bytes)
}

/// Inventory a saved stream, possibly gzip compressed, without constructing a Profile.
#[cfg(feature = "pprof-weights")]
#[cold]
#[inline(never)]
pub fn read_pprof_weights(
    input: impl Read,
    limits: Limits,
    max_bytes: u64,
) -> Result<WeightInventory, ImportError> {
    pprof_weights_stream(input, None, limits, max_bytes)
}

#[cfg(feature = "pprof-weights")]
fn pprof_weights_stream(
    mut input: impl Read,
    size: Option<u64>,
    limits: Limits,
    max_bytes: u64,
) -> Result<WeightInventory, ImportError> {
    if size.is_some_and(|size| size > max_bytes) {
        return Err(ImportError::TooLarge { limit: max_bytes });
    }
    let head_limit = BLOCK.min(usize::try_from(max_bytes.saturating_add(1)).unwrap_or(usize::MAX));
    let head = source::start(&mut input, size, head_limit)?;
    let bytes = source::rest(head, input, max_bytes, size)?;
    pprof::weights(detect::strip_bom(&bytes), limits).map_err(|flaw| flaw.in_format(pprof::FORMAT))
}

/// How to read a recording.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// What the profile may hold.
    pub limits: Limits,
    /// the bound on input bytes, before and after
    /// decompression.
    pub max_bytes: u64,
    /// the bound on the text of `perf script` that is not compressed.
    /// A long recording has much of it. [`open`] and [`read_from`] read
    /// it in blocks, so that memory does not grow with it.
    pub max_perf_bytes: u64,
    /// read the input as this format, whatever it looks like.
    pub format: Option<Format>,
    /// Explicit input-scope string label filter for pprof only.
    pub pprof_label: Option<LabelPredicate<'a>>,
    /// Exact raw signed numeric pprof label with no recorded nonempty unit.
    pub pprof_numeric_label: Option<NumericLabelPredicate<'a>>,
}

impl<'a> Options<'a> {
    fn predicate(&self) -> Result<Option<pprof::Predicate<'a>>, Flaw> {
        match (self.pprof_label, self.pprof_numeric_label) {
            (Some(_), Some(_)) => {
                Err("pprof string and numeric label predicates are mutually exclusive".into())
            }
            (Some(p), None) => Ok(Some(pprof::Predicate::String(p))),
            (None, Some(p)) => Ok(Some(pprof::Predicate::Number(p))),
            (None, None) => Ok(None),
        }
    }
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            max_bytes: MAX_BYTES,
            max_perf_bytes: MAX_PERF_BYTES,
            format: None,
            pprof_label: None,
            pprof_numeric_label: None,
        }
    }
}

/// Read the recording at `path`.
pub fn open(path: &Path, options: &Options) -> Result<Profile, ImportError> {
    let meta = path.metadata()?;
    let size = meta.is_file().then_some(meta.len());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    stream(&name, std::fs::File::open(path)?, size, options)
}

/// Read a recording from a stream to its end, or to a limit. `name` is
/// as for [`decode`].
pub fn read_from(name: &str, input: impl Read, options: &Options) -> Result<Profile, ImportError> {
    stream(name, input, None, options)
}

fn stream(
    name: &str,
    mut input: impl Read,
    size: Option<u64>,
    options: &Options,
) -> Result<Profile, ImportError> {
    let head = source::start(&mut input, size, BLOCK)?;
    let blocks = if !matches!(source::is_gzip(&head), Ok(false)) {
        None
    } else if let Some(format) = options.format {
        matches!(format, Format::PerfScript | Format::Folded).then_some(format)
    } else {
        // A short first block has reached EOF, including its final
        // line even if there is no trailing newline.
        detect::in_blocks(name, detect::strip_bom(&head), head.len() < BLOCK)
    };
    let limit = if blocks == Some(Format::PerfScript) {
        options.max_perf_bytes
    } else {
        options.max_bytes
    };
    if size.is_some_and(|size| size > limit) {
        return Err(ImportError::TooLarge { limit });
    }
    if let Some(format) = blocks {
        if options
            .predicate()
            .map_err(|e| e.in_format(format.name()))?
            .is_some()
        {
            return Err(
                Flaw::from("pprof label filter requires pprof input").in_format(format.name())
            );
        }
        let blocks = Blocks {
            size: BLOCK,
            held: options.max_bytes,
            limit,
        };
        return if format == Format::Folded {
            folded_blocks(head, input, blocks, options.limits)
        } else {
            perf_blocks(head, input, blocks, options.limits)
        };
    }
    let bytes = source::rest(head, input, options.max_bytes, size)?;
    payload(name, &bytes, options)
}

/// The text of `perf script` that starts with `head`, in blocks.
fn perf_blocks(
    head: Vec<u8>,
    input: impl Read,
    blocks: Blocks,
    limits: Limits,
) -> Result<Profile, ImportError> {
    let format = Format::PerfScript.name();
    let mut reader = perf::Reader::new(limits);
    text_blocks(format, head, input, blocks, |text, last| {
        reader.block(text, last)
    })?;
    reader.finish().map_err(|flaw| flaw.in_format(format))
}

/// Folded stacks that start with `head`, in blocks.
fn folded_blocks(
    head: Vec<u8>,
    input: impl Read,
    blocks: Blocks,
    limits: Limits,
) -> Result<Profile, ImportError> {
    let format = Format::Folded.name();
    let mut reader = folded::Reader::new(limits).map_err(|flaw| flaw.in_format(format))?;
    text_blocks(format, head, input, blocks, |text, _| {
        reader.block(text).map(|()| text.len())
    })?;
    reader.finish().map_err(|flaw| flaw.in_format(format))
}

/// Hands text to `read` as [`Blocks::read`] does, without the byte order
/// mark it may start with.
fn text_blocks(
    format: &'static str,
    head: Vec<u8>,
    input: impl Read,
    blocks: Blocks,
    mut read: impl FnMut(&str, bool) -> Result<usize, Flaw>,
) -> Result<(), ImportError> {
    let mut mark = head.len() - detect::strip_bom(&head).len();
    blocks.read(head, input, |block, last| {
        // the first line is longer than the first block.
        if block.len() < mark {
            return Ok(0);
        }
        let skipped = std::mem::take(&mut mark);
        let text = std::str::from_utf8(&block[skipped..]).map_err(|_| ImportError::NotText {
            format: Some(format),
        })?;
        let used = read(text, last).map_err(|flaw| flaw.in_format(format))?;
        Ok(skipped + used)
    })
}

/// Read a recording that is already in memory. `name` is the file name
/// it came from, or an empty string; only its extension is used.
pub fn decode(name: &str, bytes: &[u8], options: &Options) -> Result<Profile, ImportError> {
    let bytes = source::from_slice(bytes, options.max_bytes)?;
    payload(name, &bytes, options)
}

fn payload(name: &str, bytes: &[u8], options: &Options) -> Result<Profile, ImportError> {
    // one layer of gzip was removed. a second is not text and is no
    // profile message, and "not text" would not say what to do.
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(ImportError::Compressed("gzip twice"));
    }
    let bytes = detect::strip_bom(bytes);
    let (format, checked) = match options.format {
        Some(format) => (format, false),
        None => (detect::detect(name, bytes)?, detect::checked(bytes)),
    };
    let label = options
        .predicate()
        .map_err(|e| e.in_format(format.name()))?;
    if label.is_some() && format != Format::Pprof {
        return Err(Flaw::from("pprof label filter requires pprof input").in_format(format.name()));
    }
    read(format, bytes, checked, options.limits, label)
}

/// Read bytes that are known to be in `format`. The bytes are the
/// content itself: not compressed, and without a byte order mark.
pub fn decode_as(format: Format, bytes: &[u8], limits: Limits) -> Result<Profile, ImportError> {
    read(format, bytes, false, limits, None)
}

/// Strictly decode the two hitch tables of an explicitly selected run.
/// Unlike generic format detection, never fall back to CPU or signpost data.
pub fn decode_hitches(bytes: &[u8], limits: Limits, run: u32) -> Result<Profile, ImportError> {
    let xml = std::str::from_utf8(bytes).map_err(|_| ImportError::NotText {
        format: Some(Format::Instruments.name()),
    })?;
    instruments::hitches::read_for_run(xml, limits, run)
        .map_err(|flaw| flaw.in_format(Format::Instruments.name()))
}

/// `checked` says that JSON was read to its end before and is JSON.
fn read(
    format: Format,
    bytes: &[u8],
    checked: bool,
    limits: Limits,
    label: Option<pprof::Predicate<'_>>,
) -> Result<Profile, ImportError> {
    // every format but pprof is text.
    let text = || {
        std::str::from_utf8(bytes).map_err(|_| ImportError::NotText {
            format: Some(format.name()),
        })
    };
    let json = || {
        let json = Json::new(text()?);
        Ok::<_, ImportError>(if checked { json.known() } else { json })
    };
    match format {
        Format::Pprof => pprof::read(bytes, limits, label),
        Format::Folded => folded::read(text()?, limits),
        Format::Sample => sample::read(text()?, limits),
        Format::PerfScript => perf::read(text()?, limits),
        Format::ChromeTrace => chrome::read(json()?, limits),
        Format::CpuProfile => cpuprofile::read(json()?, limits),
        Format::Firefox => firefox::read(json()?, limits),
        Format::Speedscope => speedscope::read(json()?, limits),
        Format::Bpftrace => bpftrace::read(text()?, limits),
        Format::Instruments => {
            let xml = text()?;
            if instruments::hitches::recognizes(xml) {
                // A supported mixed CPU/signpost export can start with
                // a hitch table that the existing decoder skips.
                instruments::hitches::read(xml, limits)
                    .or_else(|hitch_error| instruments::read(xml, limits).map_err(|_| hitch_error))
            } else {
                instruments::read(xml, limits)
            }
        }
    }
    .map_err(|flaw| flaw.in_format(format.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formats, written once more. The `match` does not compile
    /// when a format is missing here, and then the comparison below
    /// fails until `Format::ALL` has it too.
    macro_rules! every_format {
        ($($variant:ident),* $(,)?) => {{
            let _ = |format: Format| match format {
                $(Format::$variant => ()),*
            };
            [$(Format::$variant),*]
        }};
    }

    #[test]
    fn all_holds_every_format_once_and_each_is_found_by_its_name() {
        let every = every_format!(
            Pprof,
            Folded,
            Sample,
            PerfScript,
            ChromeTrace,
            CpuProfile,
            Firefox,
            Speedscope,
            Instruments,
            Bpftrace,
        );
        assert_eq!(Format::ALL, every);
        // a name that two formats share would hide the second one.
        for format in Format::ALL {
            assert_eq!(Format::from_name(format.name()), Some(format));
        }
    }

    #[test]
    fn a_gzip_of_a_gzip_is_named_as_that() {
        use std::io::Write;
        let gzip = |content: &[u8]| {
            let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            writer.write_all(content).unwrap();
            writer.finish().unwrap()
        };
        let once = gzip(b"main;work 3\n");
        assert!(decode("", &once, &Options::default()).is_ok());
        let twice = gzip(&once);
        // with a format and without: no decoder reads a gzip.
        for format in [None, Some(Format::Folded), Some(Format::Pprof)] {
            let options = Options {
                format,
                ..Options::default()
            };
            let error = decode("", &twice, &options).unwrap_err();
            assert_eq!(
                error.to_string(),
                "the recording is compressed with gzip twice. Decompress it first; one layer \
                 of gzip is read"
            );
        }
    }

    /// Every shape of a sample: with and without an image, a source line,
    /// a frame in the header, a blank line after it and a stack at all.
    const PERF: &str = "\u{feff}\
# comment

one 1/2 [000] 1.000000001: 10 cpu-clock:u:
\t1 leaf (/lib/a)
\t2 _RNvCs1234_3foo3bar (inlined)
\t2 café::été (/lib/a)
\t3 main (/bin/app)

one 1/3 [001] 1.000000002: cpu-clock:u:

swapper 0 [001] 1.000000003: cpu-clock:u:
\t4 idle ([kernel.kallsyms])
  file.c:7
\t5 inlined
  other.c:8 (inlined)
\t6 [unknown] ([unknown])
# comment
one 1/2 [000] 1.000000004: cpu-clock:u: 3 main (/bin/app)
one 1/2 [000] 1.000000005: cpu-clock:u: 3 main (/bin/app)\r


swapper 0 [000] 1.000000006: cpu-clock:u:
\t9 idle ([kernel.kallsyms])";

    /// Every cut of `text` reads as it does whole, in blocks of any size:
    /// an error is at the same line, and a cut that reads gives the same
    /// profile.
    fn reads_the_same_in_blocks(format: Format, text: &str) {
        let shown = |profile: Result<Profile, ImportError>| match profile {
            Ok(profile) => format!("{profile:?}"),
            Err(error) => error.to_string(),
        };
        let options = Options {
            format: Some(format),
            ..Options::default()
        };
        let read = |text: &str, size| {
            let mut input = text.as_bytes();
            let head = source::start(&mut input, None, size).unwrap();
            let blocks = Blocks {
                size,
                held: MAX_BYTES,
                limit: MAX_BYTES,
            };
            shown(if format == Format::Folded {
                folded_blocks(head, input, blocks, options.limits)
            } else {
                perf_blocks(head, input, blocks, options.limits)
            })
        };
        let whole = |text: &str| shown(decode("", text.as_bytes(), &options));
        // a block has room for the byte order mark.
        for cut in (4..=text.len()).filter(|&cut| text.is_char_boundary(cut)) {
            let text = &text[..cut];
            let expected = whole(text);
            for size in [3, 4, 7, 40, 41, 100, 300, cut - 1, cut, cut + 1] {
                assert_eq!(read(text, size), expected, "{cut} {size}");
            }
        }
        assert!(whole(text).starts_with("Profile {"));
        for size in 3..text.len() {
            assert_eq!(read(text, size), whole(text), "{size}");
        }
    }

    #[test]
    fn perf_reads_the_same_in_blocks_of_any_size() {
        reads_the_same_in_blocks(Format::PerfScript, PERF);
    }

    #[test]
    fn folded_stacks_read_the_same_in_blocks_of_any_size() {
        let text = "\u{feff}# comment\n\nmain;caf\u{e9};_RNvCs1234_3foo3bar 3\n\
             main;caf\u{e9};_RNvCs1234_3foo3bar;leaf 4\r\n  main ; work  5\n\
             main;work 2\n\n#\nidle 1\nmain;caf\u{e9};_RNvCs1234_3foo3bar 12";
        reads_the_same_in_blocks(Format::Folded, text);
        // and a flaw in a later block is at its line in the file.
        let options = Options::default();
        let long = format!("{}main;work x\n", "main;work 3\n".repeat(800_000));
        let error = read_from("", long.as_bytes(), &options).unwrap_err();
        assert!(error.to_string().contains("line 800001 "), "{error}");
    }

    #[test]
    fn only_perf_text_may_be_longer_than_what_is_held() {
        let dir = std::env::temp_dir().join(format!("ev-profile-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let options = Options {
            max_bytes: 64,
            max_perf_bytes: 128,
            ..Options::default()
        };
        let sample = "app 1 1.0: cpu:\n 1 main (app)\n\n";
        for (name, text, limit) in [
            // told by its content or by its name.
            ("export", sample.repeat(4), None),
            ("a.perf", sample.repeat(4), None),
            ("export", sample.repeat(5), Some(128)),
            ("export", "main;work 3\n".repeat(5), None),
            ("export", "main;work 3\n".repeat(6), Some(64)),
            // the name says what the content does not.
            ("a.folded", sample.repeat(4), Some(64)),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, &text).unwrap();
            for read in [
                open(&path, &options),
                read_from(name, text.as_bytes(), &options),
            ] {
                match (read, limit) {
                    (Ok(_), None) => {}
                    (Err(ImportError::TooLarge { limit }), Some(expected)) => {
                        assert_eq!(limit, expected, "{name}");
                    }
                    (read, _) => panic!("{name}: {:?}", read.err()),
                }
            }
        }
        assert!(matches!(
            open(&dir.join("missing"), &options),
            Err(ImportError::Io(_))
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
