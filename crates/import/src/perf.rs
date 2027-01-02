//! The text that `perf script` prints for a capture. A sample is a header
//! line, `COMM ID [CPU] TIME: [PERIOD] EVENT:`, and below it the frames of
//! its call chain, the leaf first. A sample whose stack perf could not
//! read is a header line alone.

use crate::PERF_EXPORT;
use crate::demangle::demangle;
use crate::error::{AtLine, Flaw};
use crate::text::{count, file_name, lines};
use evp_model::{
    BuildError, Builder, FrameId, Kind, Limits, PathId, Profile, SymbolId, SymbolOrigin, SymbolRef,
    TrackId, TrackSpec, Unit,
};
use std::borrow::Cow;
use std::collections::HashMap;

pub(crate) const FORMAT: &str = "perf-script";

/// The most bytes that the command, the id and the event of a header may
/// have together. A longer line is not a header.
const MAX_HEADER_TEXT: usize = 128 * 1024;
const MAX_DEPTH: usize = 1024;
const MAX_CACHED: usize = 4096;

struct Header<'a> {
    comm: &'a str,
    id: &'a str,
    pid: Option<u64>,
    tid: u64,
    cpu: Option<u64>,
    time: u64,
    period: bool,
    event: &'a str,
    inline: Option<&'a str>,
}

/// `SECONDS.FRACTION:` as nanoseconds, in integers only.
fn timestamp(token: &str) -> Option<u64> {
    let (seconds, fraction) = token.strip_suffix(':')?.split_once('.')?;
    if fraction.len() > 9 {
        return None;
    }
    let scale = 10u64.pow(9 - u32::try_from(fraction.len()).ok()?);
    count(seconds)?
        .checked_mul(1_000_000_000)?
        .checked_add(count(fraction)? * scale)
}

/// whether a line can hold a timestamp: a digit, a colon, and
/// then whitespace or the end. Every header does, and few frames do, so
/// a frame is told from a header without reading its tokens.
#[allow(clippy::needless_bitwise_bool)] // a lazy operator is a branch per byte.
fn stamped(line: &str) -> bool {
    let bytes = line.as_bytes();
    if let [.., digit, b':'] = bytes
        && digit.is_ascii_digit()
    {
        return true;
    }
    // without an early exit the compiler takes many bytes at once, and
    // nearly every line is read to its end anyway.
    let after = |next: u8| matches!(next, 0x09..=0x0d | b' ') | (next >= 0x80);
    bytes
        .iter()
        .zip(bytes.iter().skip(1))
        .zip(bytes.iter().skip(2))
        .fold(false, |found, ((&digit, &colon), &next)| {
            found | (digit.is_ascii_digit() & (colon == b':') & after(next))
        })
}

/// A sample header: `COMM ID [CPU] TIME: [PERIOD] EVENT: [FRAME]`. The time
/// is the first token that reads as a timestamp, and the other parts are
/// found around it. `None` when the line is not a header.
fn header(line: &str) -> Option<Header<'_>> {
    let offset = |token: &str| token.as_ptr() as usize - line.as_ptr() as usize;
    let (stamp, time) = line
        .split_whitespace()
        .find_map(|token| Some((token, timestamp(token)?)))?;
    let mut thread = line[..offset(stamp)].trim_end();
    let mut cpu = None;
    if thread.ends_with(']') {
        let open = thread.rfind('[')?;
        cpu = Some(count(thread[open + 1..thread.len() - 1].trim())?);
        thread = thread[..open].trim_end();
    }
    let (comm, id) = thread.rsplit_once(char::is_whitespace)?;
    let comm = comm.trim_end();
    if comm.is_empty() {
        return None;
    }
    let (pid, tid) = match id.split_once('/') {
        Some((pid, tid)) => (Some(count(pid)?), count(tid)?),
        None => (None, count(id)?),
    };
    let after = &line[offset(stamp) + stamp.len()..];
    let mut tokens = after.split_whitespace();
    let mut event = tokens.next()?;
    let period = count(event).is_some();
    if period {
        event = tokens.next()?;
    }
    let inline = line[offset(event) + event.len()..].trim();
    let event = event.strip_suffix(':').filter(|event| !event.is_empty())?;
    if comm.len() + id.len() + event.len() > MAX_HEADER_TEXT {
        return None;
    }
    Some(Header {
        comm,
        id,
        pid,
        tid,
        cpu,
        time,
        period,
        event,
        inline: (!inline.is_empty()).then_some(inline),
    })
}

#[derive(Clone, Copy, Eq)]
struct Frame<'a> {
    symbol: &'a str,
    digits: &'a str,
    /// `None` for a frame that perf marks as inlined.
    image: Option<&'a str>,
    source: Option<(&'a str, u32)>,
}

/// Equal frames with the same caller are the same symbol. The address
/// counts only where it is the name: a function calls from many places.
impl PartialEq for Frame<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.symbol == other.symbol
            && (self.digits == other.digits || !self.uses_address())
            && self.image == other.image
            && self.source == other.source
    }
}

/// Names that were interned before, by the text of the symbol and its
/// image. Demangling and hashing a long name costs several times what
/// comparing it does. A name has one place, and the last one that asked
/// for it has it.
struct Names<'a> {
    places: Vec<Option<(&'a str, &'a str, SymbolId)>>,
    /// how many bits of a hash are a place.
    bits: u32,
}

impl Names<'_> {
    const MAX_BITS: u32 = 14;

    /// Places for the names in so many bytes of text: a short one has no
    /// use for all of them.
    fn new(text: usize) -> Self {
        let bits = (text / 64).max(2).ilog2().min(Self::MAX_BITS);
        Self {
            places: vec![None; 1 << bits],
            bits,
        }
    }

    /// The place of a symbol, from its length and three words of it.
    /// Mangled names start alike, and those of one crate end alike.
    /// `None` for a name that is quick to hash.
    fn place(&self, symbol: &str) -> Option<usize> {
        let bytes = symbol.as_bytes();
        let word = |at: usize| Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
        let len = bytes.len();
        let mixed = word(len.checked_sub(8)?)?
            ^ word(len / 2)?.rotate_left(23)
            ^ word(len / 4)?.rotate_left(43)
            ^ len as u64;
        usize::try_from(mixed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - self.bits)).ok()
    }

    fn get(&self, place: usize, symbol: &str, image: &str) -> Option<SymbolId> {
        let (known, module, id) = self.places[place]?;
        (known == symbol && module == image).then_some(id)
    }
}

/// Experimental physical-site cache. Each raw name/image/source key has
/// independent unmarked and inline frame slots. A high-cardinality recording
/// that rarely repeats exact locations stops probing once the bounded cache fills.
struct SiteCache<'a> {
    ids: HashMap<SymbolRef<'a>, [Option<FrameId>; 2]>,
    hits: usize,
    enabled: bool,
}
impl<'a> SiteCache<'a> {
    fn new() -> Self {
        Self {
            ids: HashMap::new(),
            hits: 0,
            enabled: true,
        }
    }
    fn get(&mut self, key: &SymbolRef<'a>, recorded_inline: bool) -> Option<FrameId> {
        let id = self
            .ids
            .get(key)
            .and_then(|ids| ids[usize::from(recorded_inline)]);
        if id.is_some() {
            self.hits += 1;
        }
        id
    }
    fn put(&mut self, key: SymbolRef<'a>, recorded_inline: bool, id: FrameId) {
        let slot = usize::from(recorded_inline);
        if self.ids.len() < MAX_CACHED {
            self.ids.entry(key).or_default()[slot] = Some(id);
        } else if let Some(ids) = self.ids.get_mut(&key) {
            ids[slot] = Some(id);
        } else if self.hits < MAX_CACHED / 16 {
            self.enabled = false;
            self.ids = HashMap::new();
        }
    }
}

impl<'a> Frame<'a> {
    /// The symbol of this frame in `image`. Its logical identity leaves
    /// out the sampled instruction or call site.
    fn intern(
        &self,
        builder: &mut Builder,
        image: &'a str,
        names: &mut Names<'a>,
    ) -> Result<SymbolId, BuildError> {
        // an address is a name by itself.
        let place = names.place(self.symbol).filter(|_| !self.uses_address());
        if let Some(id) = place.and_then(|place| names.get(place, self.symbol, image)) {
            return Ok(id);
        }
        let (name, origin) = self.name();
        let id = builder.symbol(SymbolRef {
            origin,
            ..SymbolRef::new(&name).module(image)
        })?;
        if let Some(place) = place {
            names.places[place] = Some((self.symbol, image, id));
        }
        Ok(id)
    }

    /// Only a validated explicit marker selects the positive inline site.
    #[inline]
    fn physical_site(
        &self,
        builder: &mut Builder,
        symbol: SymbolId,
        file: &str,
        line: u32,
    ) -> Result<FrameId, BuildError> {
        if self.image.is_none() {
            builder.frame_id_with_inline(symbol, file, line, true)
        } else {
            builder.frame_id(symbol, file, line)
        }
    }

    fn uses_address(&self) -> bool {
        matches!(self.symbol, "[unknown]" | "??" | "???")
    }

    fn name(&self) -> (Cow<'a, str>, SymbolOrigin) {
        if self.uses_address() {
            (format!("0x{}", self.digits).into(), SymbolOrigin::Absolute)
        } else {
            (demangle(self.symbol), SymbolOrigin::Named)
        }
    }
}

/// `perf script -F +srcline` prints a separate indented line after
/// each resolved PC. without debug info it prints perf's short name of
/// the image and the address in brackets, which is no location: the
/// short name is not always the name in the frame (`[kernel]` for
/// `[kernel.kallsyms]`). neither form adds a frame to the stack.
fn source(text: &str) -> Option<(&str, u32)> {
    if text == "??:0" {
        return Some(("", 0));
    }
    if let Some((file, line)) = text.rsplit_once(':')
        && !file.is_empty()
        && let Some(number) = count(line)
    {
        return Some((file, u32::try_from(number).ok()?));
    }
    let (name, address) = text.strip_suffix(']')?.rsplit_once('[')?;
    (!name.is_empty() && hex(address)).then_some(("", 0))
}

/// one to sixteen hexadecimal digits.
fn hex(digits: &str) -> bool {
    (1..=16).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `PC` without `0x`, and what follows it on the row.
fn pc(line: &str) -> Option<(&str, &str)> {
    let pc = line.strip_prefix("0x").unwrap_or(line);
    let len = pc.bytes().take_while(u8::is_ascii_hexdigit).count();
    let (digits, rest) = pc.split_at(len);
    let mut after = rest.chars();
    let apart = after.next().is_some_and(char::is_whitespace);
    (apart && (1..=16).contains(&len)).then_some((digits, after.as_str()))
}

/// a symbol without the offset `+0x..` at its end.
fn without_offset(symbol: &str) -> &str {
    // from the end, and no further than the digits: a name without an
    // offset is not searched.
    let name = symbol.trim_end_matches(|c: char| c.is_ascii_hexdigit());
    match name.strip_suffix("+0x") {
        Some(named) if name.len() < symbol.len() => named.trim_end(),
        _ => symbol,
    }
}

/// A frame without an image: `PC SYMBOL`. With source lines, perf
/// writes an inlined frame so, and `(inlined)` after the source line
/// below it.
fn bare(line: &str) -> Option<Frame<'_>> {
    let (digits, rest) = pc(line)?;
    let symbol = rest.trim();
    (!symbol.is_empty()).then(|| Frame {
        symbol: without_offset(symbol),
        digits,
        image: None,
        source: None,
    })
}

/// A frame: `PC SYMBOL (IMAGE)`. The image is in the last pair of
/// parentheses, with those inside it balanced. An offset `+0x..` at the end
/// of the symbol is dropped, and a symbol that perf could not name is named
/// by its address.
fn frame(line: &str) -> Option<Frame<'_>> {
    let (digits, rest) = pc(line)?;
    let inner = rest.strip_suffix(')')?;
    let mut depth = 1usize;
    let open = inner.bytes().rposition(|byte| {
        match byte {
            b')' => depth += 1,
            b'(' => depth -= 1,
            _ => {}
        }
        depth == 0
    })?;
    let image = inner[open + 1..].trim();
    let before = &inner[..open];
    let symbol = before.trim();
    if image.is_empty() || symbol.is_empty() || !before.ends_with(char::is_whitespace) {
        return None;
    }
    Some(Frame {
        symbol: without_offset(symbol),
        digits,
        // perf prints `(inlined)` where the image would be.
        image: (image != "inlined").then_some(image),
        source: None,
    })
}

/// The frame on line `at`, and `at` again when the frame has no image:
/// it then waits for the source line that says it is inlined.
fn row(text: &str, at: usize) -> Result<(Frame<'_>, Option<usize>), Flaw> {
    match frame(text) {
        // of the image only the name counts, and it is found once here.
        Some(frame) => Ok((
            Frame {
                image: frame.image.map(module),
                ..frame
            },
            None,
        )),
        None => Ok((bare(text).ok_or_else(|| not_an_event(at))?, Some(at))),
    }
}

/// the image without its directories. perf appends
/// ` (deleted)` when the file was unlinked; it is still the same module.
/// `[unknown]` is what perf writes for an address in no mapped file:
/// that is no module, not a module of that name.
fn module(image: &str) -> &str {
    let name = file_name(image);
    match name.strip_suffix(" (deleted)").unwrap_or(name) {
        "[unknown]" => "",
        name => name,
    }
}

/// Frames that were read before, by their whole line. A capture says
/// the same few thousand lines over and over, and comparing a line is
/// a fraction of taking it apart. A line has one place, and the last
/// one that asked for it has it.
struct Seen<'a>(Vec<Option<(&'a str, Frame<'a>)>>);

impl<'a> Seen<'a> {
    const BITS: u32 = 12;

    fn new() -> Self {
        Self(vec![None; 1 << Self::BITS])
    }

    /// The place of a line, from its length and two words of it: the
    /// end of the address is in one and the symbol in the other. What
    /// is inlined at one address differs in the symbol alone.
    fn place(line: &str) -> Option<usize> {
        let word = |at| {
            let bytes = line.as_bytes().get(at..)?.first_chunk()?;
            Some(u64::from_le_bytes(*bytes))
        };
        let mixed = word(4)? ^ word(line.len() / 2)?.rotate_left(29) ^ line.len() as u64;
        usize::try_from(mixed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - Self::BITS)).ok()
    }

    fn get(&self, line: &str) -> Option<Frame<'a>> {
        let (known, frame) = self.0[Self::place(line)?]?;
        (known == line).then_some(frame)
    }

    fn insert(&mut self, line: &'a str, frame: Frame<'a>) {
        if let Some(place) = Self::place(line) {
            self.0[place] = Some((line, frame));
        }
    }
}

/// The first line that is not blank and not a comment is a sample header.
pub(crate) fn looks_like(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .is_some_and(|line| header(line).is_some())
}

/// every structural failure reads the same.
fn not_an_event(line_number: usize) -> Flaw {
    format!(
        "expected a timestamped perf event with IP, symbol and image on line {line_number}. \
         Export with: {PERF_EXPORT}"
    )
    .into()
}

/// Reads the call chain of the sample with header `head` on line
/// `line_number` into `frames`: the frame on the header line, if there
/// is one, and every line up to a blank line, a comment or a header.
/// Says whether a frame has a source file.
fn call_chain<'a>(
    rows: &mut std::iter::Peekable<impl Iterator<Item = (usize, &'a str)>>,
    head: &Header<'a>,
    line_number: usize,
    frames: &mut Vec<Frame<'a>>,
    seen: &mut Seen<'a>,
) -> Result<bool, Flaw> {
    let mut sources = false;
    frames.clear();
    // the line of a frame without an image, until the source line
    // below it says that it is inlined.
    let mut waiting = None;
    if let Some(inline) = head.inline {
        let (frame, waits) = row(inline, line_number)?;
        frames.push(frame);
        waiting = waits;
    }
    while let Some(&(at, raw)) = rows.peek() {
        let next = raw.trim();
        // a line that was a frame with an image is no header and no
        // source line, unless a frame waits for one.
        if waiting.is_none()
            && frames.len() < MAX_DEPTH
            && let Some(frame) = seen.get(next)
        {
            frames.push(frame);
            rows.next();
            continue;
        }
        if next.is_empty() || next.starts_with('#') || (stamped(next) && header(next).is_some()) {
            break;
        }
        // a source line is indented by two spaces and follows its
        // frame. a frame ends with its image in parentheses, and
        // the source line of a frame without one with `(inlined)`.
        let site = match waiting {
            Some(_) => next.strip_suffix(" (inlined)").map(str::trim_end),
            None => Some(next).filter(|next| !next.ends_with(')')),
        };
        if raw.starts_with("  ")
            && let Some(last) = frames.last_mut()
            && last.source.is_none()
            && let Some(site) = site.and_then(source)
        {
            last.source = Some(site);
            sources |= !site.0.is_empty();
            waiting = None;
            rows.next();
            continue;
        }
        if let Some(at) = waiting {
            return Err(not_an_event(at));
        }
        if frames.len() == MAX_DEPTH {
            return Err(format!("the call chain is deeper than {MAX_DEPTH} on line {at}").into());
        }
        let (frame, waits) = row(next, at)?;
        if waits.is_none() {
            seen.insert(next, frame);
        }
        frames.push(frame);
        waiting = waits;
        rows.next();
    }
    match waiting {
        Some(at) => Err(not_an_event(at)),
        None => Ok(sources),
    }
}

/// The samples whose stack perf could not read. They were taken, so they
/// keep their weight, on a path of their own.
#[derive(Default)]
struct Stackless {
    /// the line of the first one.
    first: usize,
    samples: u64,
}

impl Stackless {
    /// The path of the sample with its header on line `at` and `below`
    /// under it. perf ends every sample with a blank line. anything else
    /// is an export that was cut, or a line that is no frame.
    fn path(
        &mut self,
        builder: &mut Builder,
        at: usize,
        below: Option<&str>,
    ) -> Result<PathId, Flaw> {
        if !below.is_some_and(|line| line.trim().is_empty()) {
            return Err(not_an_event(at));
        }
        if self.samples == 0 {
            self.first = at;
        }
        self.samples += 1;
        builder
            .symbol(SymbolRef::new("[no stack]"))
            .and_then(|symbol| builder.push(PathId::ROOT, symbol))
            .at(at)
    }

    /// Says how many of `samples` there are. Where it is every one, the
    /// export was made without the fields of a frame.
    fn note(&self, builder: &mut Builder, samples: u64) -> Result<(), Flaw> {
        if self.samples == 0 {
            return Ok(());
        }
        if self.samples == samples {
            return Err(not_an_event(self.first));
        }
        builder.note(format!(
            "Samples without a stack appear as [no stack] ({}).",
            self.samples
        ));
        Ok(())
    }
}

/// One command, id, idle CPU and event, compared as written: `52` and
/// `51/52` are two tracks.
type TrackKey<S> = (S, S, Option<u64>, S);

/// Reads an export in blocks, so that a long one is never held whole.
/// What is kept between two blocks is the profile that is being built
/// and the name of every track. The caches borrow from the text and are
/// filled again in every block.
pub(crate) struct Reader {
    builder: Builder,
    tracks: HashMap<TrackKey<String>, TrackId>,
    /// the lines of the blocks before.
    lines: usize,
    samples: u64,
    stackless: Stackless,
    periods: bool,
    sources: bool,
}

impl Reader {
    pub fn new(limits: Limits) -> Self {
        Self {
            builder: Builder::with_limits(FORMAT, limits),
            tracks: HashMap::new(),
            lines: 0,
            samples: 0,
            stackless: Stackless::default(),
            periods: false,
            sources: false,
        }
    }

    /// Reads the samples in `text`, which are whole lines, and gives how
    /// many bytes they are. Unless this is the `last` block, a sample
    /// that `text` ends in may go on after it: it is left, and the next
    /// block has to begin with it.
    pub fn block(&mut self, text: &str, last: bool) -> Result<usize, Flaw> {
        let Self {
            builder,
            tracks: known,
            lines: before,
            samples,
            stackless,
            periods,
            sources,
        } = self;
        let mut tracks: HashMap<TrackKey<&str>, TrackId> = known
            .iter()
            .map(|((comm, id, idle, event), &track)| ((&**comm, &**id, *idle, &**event), track))
            .collect();
        let mut added = Vec::new();
        let mut read = text.len();
        let mut frames = Vec::new();
        let mut seen = Seen::new();
        let mut names = Names::new(text.len());
        let mut site_cache = SiteCache::new();
        // like folded stacks, reuse a common caller prefix. store the raw
        // frames so even Rust formatting is skipped on a hit. a changed
        // caller invalidates its whole suffix, including inherited images.
        let mut chain = Vec::new();
        let first = *before;
        let mut rows = lines(text).map(|(i, line)| (first + i, line)).peekable();
        while let Some((line_number, raw)) = rows.next() {
            let line = raw.trim();
            // blank lines and comments are passed over between samples.
            // inside a sample they end its call chain.
            if line.is_empty() || line.starts_with('#') {
                *before = line_number;
                continue;
            }
            let head = header(line).ok_or_else(|| not_an_event(line_number))?;
            let chained = call_chain(&mut rows, &head, line_number, &mut frames, &mut seen);
            if !last && rows.peek().is_none() {
                *before = line_number - 1;
                read = raw.as_ptr() as usize - text.as_ptr() as usize;
                break;
            }
            *sources |= chained?;
            *periods |= head.period;
            // perf prints the leaf first. an inlined frame belongs
            // to the image of the frame it was inlined into, its caller.
            let mut path = if frames.is_empty() {
                let below = rows.peek().map(|&(_, line)| line);
                stackless.path(builder, line_number, below)?
            } else {
                PathId::ROOT
            };
            let mut image = "";
            for (depth, &frame) in frames.iter().rev().enumerate() {
                image = frame.image.unwrap_or(image);
                if let Some(&(previous, known)) = chain.get(depth)
                    && previous == frame
                {
                    path = known;
                    continue;
                }
                chain.truncate(depth);
                let (file, line) = frame.source.unwrap_or_default();
                // None can only occur for a validated, explicit inline marker.
                // Unknown images are Some(""). The cache must retain the
                // marker independently of the inherited module and source.
                let recorded_inline = frame.image.is_none();
                let has_site = !file.is_empty() || recorded_inline;
                if has_site {
                    builder.sampled_sites();
                }
                let key = (has_site && site_cache.enabled && !frame.uses_address())
                    .then(|| SymbolRef::new(frame.symbol).module(image).file(file, line));
                if let Some(id) = key
                    .as_ref()
                    .and_then(|key| site_cache.get(key, recorded_inline))
                {
                    path = builder.push_frame(path, id).at(line_number)?;
                } else {
                    let symbol = frame.intern(builder, image, &mut names).at(line_number)?;
                    path = if has_site {
                        let id = frame
                            .physical_site(builder, symbol, file, line)
                            .at(line_number)?;
                        if let Some(key) = key {
                            site_cache.put(key, recorded_inline, id);
                        }
                        builder.push_frame(path, id)
                    } else {
                        builder.push(path, symbol)
                    }
                    .at(line_number)?;
                }
                chain.push((frame, path));
            }
            // the idle threads share tid 0, one per CPU.
            let idle = head.cpu.filter(|_| head.tid == 0);
            let key = (head.comm, head.id, idle, head.event);
            let track = if let Some(&track) = tracks.get(&key) {
                track
            } else {
                let track = add_track(builder, &head, idle).at(line_number)?;
                tracks.insert(key, track);
                let (comm, id, idle, event) = key;
                added.push(((comm.into(), id.into(), idle, event.into()), track));
                track
            };
            // every sample weighs 1, whatever its period.
            builder.point(track, head.time, 1, path).at(line_number)?;
            *samples += 1;
        }
        known.extend(added);
        Ok(read)
    }

    pub fn finish(mut self) -> Result<Profile, Flaw> {
        if self.samples == 0 {
            return Err(format!("no perf samples. Export with: {PERF_EXPORT}").into());
        }
        self.stackless.note(&mut self.builder, self.samples)?;
        if self.sources {
            self.builder.note("Perf source lines identify sampled instructions and call sites, not function definitions.");
        }
        if self.periods {
            self.builder
                .note("Each perf observation counts once. Event periods are ignored.");
        }
        Ok(self.builder.finish()?)
    }
}

fn add_track(
    builder: &mut Builder,
    head: &Header<'_>,
    idle: Option<u64>,
) -> Result<TrackId, BuildError> {
    let name = match idle {
        Some(cpu) => format!("{} {} [CPU {cpu}]  {}", head.comm, head.id, head.event),
        None => format!("{} {}  {}", head.comm, head.id, head.event),
    };
    let spec = TrackSpec::new(&name, Kind::Points, Unit::Samples)
        .event(head.event)
        .thread(head.pid, Some(head.tid));
    builder.track(spec)
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let mut reader = Reader::new(limits);
    reader.block(text, true)?;
    reader.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_taken_apart_at_its_bytes() {
        for (line, expected) in [
            ("a 1 2.5:", true),
            ("a 1 2.5: e:", true),
            ("1:\u{a0}x", true),
            ("1:\tx", true),
            ("1:", true),
            (":", false),
            ("", false),
            ("1", false),
            (": 1", false),
            ("a::b 1:x c: d", false),
            ("x: 1:", true),
        ] {
            assert_eq!(stamped(line), expected, "{line}");
        }
        for (line, expected) in [
            ("4f f", Some(("4f", "f"))),
            ("0x4f  f", Some(("4f", " f"))),
            ("4f\u{a0}f", Some(("4f", "f"))),
            ("0123456789abcdef f", Some(("0123456789abcdef", "f"))),
            ("00123456789abcdef f", None),
            ("0x f", None),
            ("0x0x1 f", None),
            ("4g f", None),
            ("4f", None),
            (" f", None),
            ("", None),
        ] {
            assert_eq!(pc(line), expected, "{line}");
        }
        for (symbol, expected) in [
            ("f+0x1f", "f"),
            ("f +0x1f", "f"),
            ("f+0x1+0x2", "f+0x1"),
            ("f+0x", "f+0x"),
            ("f+0xg", "f+0xg"),
            ("f+0x1g", "f+0x1g"),
            ("+0x1", ""),
            ("decade", "decade"),
            ("\u{e9}+0xA", "\u{e9}"),
        ] {
            assert_eq!(without_offset(symbol), expected, "{symbol}");
        }
        let parts = |line| frame(line).map(|frame| (frame.symbol, frame.image));
        assert_eq!(
            parts("1 f(a) (/\u{e9}(x)/b)"),
            Some(("f(a)", Some("/\u{e9}(x)/b")))
        );
        assert_eq!(parts("1 f (inlined)"), Some(("f", None)));
        assert_eq!(parts("1 f) (b))"), None);
    }

    #[test]
    fn a_timestamp_is_converted_in_integers() {
        for (token, expected) in [
            ("12345678.000000002:", Some(12_345_678_000_000_002)),
            ("12345678.5:", Some(12_345_678_500_000_000)),
            ("0.000:", Some(0)),
            ("18446744073.709551615:", Some(u64::MAX)),
            ("0.0000000001:", None),
            ("18446744074.1:", None),
            ("18446744073.709551616:", None),
            ("2:", None),
            ("2.5", None),
            ("2.:", None),
            (".5:", None),
            ("-1.5:", None),
        ] {
            assert_eq!(timestamp(token), expected, "{token}");
        }
    }

    #[test]
    fn headers_with_and_without_cpu_period_and_inline_frame() {
        let h = header("pool  7 51/52 [003] 12345678.000000002: 10010 cycles:u:").unwrap();
        assert_eq!(
            (h.comm, h.id, h.pid, h.tid),
            ("pool  7", "51/52", Some(51), 52)
        );
        assert_eq!(
            (h.cpu, h.time, h.period),
            (Some(3), 12_345_678_000_000_002, true)
        );
        assert_eq!((h.event, h.inline), ("cycles:u", None));

        let h = header("pool  7 51/53 12345678.5: cycles:u:").unwrap();
        assert_eq!((h.cpu, h.period, h.event), (None, false, "cycles:u"));

        let line = "pool  7 51/52 [001] 12345679.000000: instructions: 7ff5 run (/bin/Test App)";
        let h = header(line).unwrap();
        assert_eq!(
            (h.event, h.inline),
            ("instructions", Some("7ff5 run (/bin/Test App)"))
        );

        // the number after the event is an instruction pointer, not a period.
        let h = header("swapper 0 [000] 0.000: cpu-clock: 1 wait ([kernel.kallsyms])").unwrap();
        assert_eq!(
            (h.comm, h.id, h.pid, h.tid, h.period),
            ("swapper", "0", None, 0, false)
        );
        assert_eq!(h.inline, Some("1 wait ([kernel.kallsyms])"));

        let h = header("[worker] 7/7 [ 0 ] 1.100: cpu-clock:u: 10 run (worker)").unwrap();
        assert_eq!(
            (h.comm, h.cpu, h.time),
            ("[worker]", Some(0), 1_100_000_000)
        );

        for not in [
            "task 1 cycles:",
            "1.5: cycles:",
            "task 1.5: cycles:",
            "task x 1.5: cycles:",
            "task 1/x 1.5: cycles:",
            "task 1 000] 1.5: cycles:",
            "task 1 [x] 1.5: cycles:",
            "task 1 1.5:",
            "task 1 1.5: 100",
            "task 1 1.5: cycles",
            "task 1 1.5: :",
            "7ff1 run+0x5 (/bin/app)",
        ] {
            assert!(header(not).is_none(), "{not}");
        }
        let long = format!("{} 1 1.5: cycles:", "c".repeat(MAX_HEADER_TEXT));
        assert!(header(&long).is_none());
    }

    #[test]
    fn a_name_is_the_same_symbol_whether_it_was_kept_or_not() {
        let mut builder = Builder::with_limits(FORMAT, Limits::default());
        let mut names = Names::new(1 << 12);
        assert_eq!(names.places.len(), 64);
        // more names than there are places, in Rust, in C++ and too short
        // for one, and each in two images.
        let symbols: Vec<_> = (0..500)
            .map(|n| match n % 3 {
                0 => format!("_RNvCs1234_9some_crate{}f{n}", n.to_string().len() + 1),
                1 => format!("_ZN4llvm12SomePassNameEv{n}"),
                _ => format!("f{n}"),
            })
            .collect();
        let mut ids = Vec::new();
        for round in 0..2 {
            for (n, symbol) in symbols.iter().enumerate() {
                for (m, image) in ["app", "lib"].into_iter().enumerate() {
                    let frame = Frame {
                        symbol,
                        digits: "1",
                        image: None,
                        source: None,
                    };
                    let id = frame.intern(&mut builder, image, &mut names).unwrap();
                    if round == 0 {
                        assert_eq!(id.index(), 2 * n + m, "{symbol} is new");
                        ids.push(id);
                    }
                    // at once again, and after every other name.
                    assert_eq!(id, frame.intern(&mut builder, image, &mut names).unwrap());
                    assert_eq!(id, ids[2 * n + m]);
                }
            }
        }
        // a location is of the frame and not of its symbol.
        let mut at = Frame {
            symbol: &symbols[0],
            digits: "1",
            image: None,
            source: None,
        };
        builder.sampled_sites();
        for line in 1..3 {
            at.source = Some(("a.rs", line));
            assert_eq!(ids[0], at.intern(&mut builder, "app", &mut names).unwrap());
        }
        // two addresses are told from each other, though perf names them
        // alike.
        let unknown = |digits| Frame {
            symbol: "[unknown]",
            digits,
            image: None,
            source: None,
        };
        let one = unknown("1").intern(&mut builder, "app", &mut names);
        let two = unknown("2").intern(&mut builder, "app", &mut names);
        assert_ne!(one.unwrap(), two.unwrap());
    }

    /// Reads `text` in blocks of about `size` bytes, as a file is read: a
    /// block that holds no whole sample grows by a line.
    fn in_blocks(text: &str, size: usize) -> Profile {
        let mut reader = Reader::new(Limits::default());
        let mut from = 0;
        while from < text.len() {
            let mut end = from;
            let mut read = 0;
            while read == 0 {
                let start = (end + 1).max(from + size).min(text.len());
                end = text[start - 1..].find('\n').unwrap() + start;
                let last = end == text.len();
                read = reader.block(&text[from..end], last).unwrap();
            }
            from += read;
        }
        reader.finish().unwrap()
    }

    /// Six symbols of every kind that all want one place, so that each
    /// takes it from the one before. The last two kinds are one name each
    /// once they are demangled.
    fn rivals() -> Vec<String> {
        let names = Names::new(1 << 20);
        assert_eq!(names.places.len(), 1 << Names::MAX_BITS);
        let kinds: [fn(u64) -> String; 4] = [
            |n| format!("_ZN4llvm12SomePassNameEv{n}"),
            |n| format!("some::plain<name, {n}>::run"),
            |n| format!("_ZN3app4work17h{n:016x}E"),
            |n| format!("_RNvCs{n}_3app4rest"),
        ];
        let wanted = names.place(&kinds[0](0));
        let same = |symbol: &String| names.place(symbol) == wanted;
        kinds
            .iter()
            .flat_map(|kind| {
                let rivals: Vec<_> = (0..2_000_000).map(kind).filter(same).take(6).collect();
                assert_eq!(
                    rivals.len(),
                    6,
                    "could not find six names for place {wanted:?}"
                );
                rivals
            })
            .collect()
    }

    #[test]
    fn names_that_want_one_place_read_as_if_none_was_kept() {
        use std::fmt::Write;
        let symbols = rivals();
        for located in [false, true] {
            let mut text = String::new();
            for sample in 0..200 {
                writeln!(text, "task 1 {sample}.5: cycles:").unwrap();
                for depth in 0..symbols.len() {
                    // a stride that 24 has no factor of asks for every
                    // name once in a sample, in another order each time.
                    let n = (depth * [1, 5, 7, 11][sample % 4] + sample) % symbols.len();
                    // the images are told apart, and what is inlined takes
                    // that of its caller, which changes with the order.
                    let image = ["(/bin/app)", "(inlined)", "(/lib/b.so)", "(inlined)"]
                        [(depth + sample / 3) % 4];
                    writeln!(text, "    {sample:x}{depth:x} {}+0x1 {image}", symbols[n]).unwrap();
                    if located && !n.is_multiple_of(3) {
                        writeln!(text, "  /src/{}.rs:{}", n % 5, 1 + sample % 7).unwrap();
                    }
                }
                // an address is told from another in the same place.
                writeln!(text, "    {:x} [unknown] (/bin/app)\n", sample % 9 + 1).unwrap();
            }
            // a block of one sample asks for no name twice.
            let expected = in_blocks(&text, 1);
            // a symbol is a name in an image: 12 and two demangled ones in
            // two images each, and the nine addresses.
            assert_eq!(expected.symbols().len(), (12 + 2) * 2 + 9);
            // Explicit inline evidence creates physical sites even
            // when no sampled source locations are present.
            assert!(expected.site_count() > expected.symbols().len());
            assert_eq!(expected.source_file_count() > 1, located);
            for size in [1000, 9000, 70_000, text.len()] {
                let read = in_blocks(&text, size);
                assert_eq!(format!("{read:?}"), format!("{expected:?}"), "{size} bytes");
            }
        }
    }

    #[test]
    fn physical_site_cache_preserves_both_slots_at_its_bound() {
        let mut builder = Builder::with_limits(FORMAT, Limits::default());
        let symbol = builder.symbol(SymbolRef::new("f")).unwrap();
        let plain = builder.frame_id(symbol, "a.rs", 7).unwrap();
        let inline = builder
            .frame_id_with_inline(symbol, "a.rs", 7, true)
            .unwrap();
        assert_ne!(plain, inline);

        let names: Vec<_> = (0..=MAX_CACHED).map(|n| format!("f{n}")).collect();
        let key = |n: usize| SymbolRef::new(&names[n]).module("app").file("a.rs", 7);
        for hot in [false, true] {
            let mut cache = SiteCache::new();
            for n in 0..MAX_CACHED {
                cache.put(key(n), false, plain);
            }
            assert_eq!(cache.ids.len(), MAX_CACHED);
            assert_eq!(cache.get(&key(0), true), None);
            cache.put(key(0), true, inline);
            assert_eq!(cache.ids.len(), MAX_CACHED);
            assert_eq!(cache.get(&key(0), false), Some(plain));
            assert_eq!(cache.get(&key(0), true), Some(inline));
            assert_eq!(cache.get(&key(1), true), None);
            if hot {
                for _ in 0..MAX_CACHED / 16 {
                    assert_eq!(cache.get(&key(0), true), Some(inline));
                }
            }
            // Only a new key at capacity can trigger adaptive disable.
            cache.put(key(MAX_CACHED), true, inline);
            assert_eq!(cache.enabled, hot);
            assert_eq!(cache.ids.len(), if hot { MAX_CACHED } else { 0 });
            assert_eq!(cache.get(&key(MAX_CACHED), true), None);
        }
    }

    #[test]
    fn outermost_explicit_inline_marker_preserves_unknown_image() {
        let p = in_blocks(
            "task 1 1.0: cycles:\n  1 f (inlined)\n\ntask 1 2.0: cycles:\n  1 f\n  ??:0 (inlined)\n",
            1,
        );
        assert_eq!(p.symbols().len(), 1);
        assert!(p.symbols()[0].module.is_empty());
        let samples = p.tracks()[0].samples();
        assert_eq!(samples[0].path, samples[1].path);
        let site = p.site(p.frame_site(samples[0].path).unwrap());
        assert!(site.recorded_inlined);
        assert_eq!((site.file, site.line), ("", 0));
        assert_eq!(p.tracks()[0].total(), 2);
    }

    #[test]
    fn named_frames_reuse_the_prefix_across_instruction_addresses() {
        let caller = frame("1 outer+0x1 (app)").unwrap();
        assert!(caller == frame("2 outer+0x2 (app)").unwrap());
        assert!(caller != frame("2 outer+0x2 (other)").unwrap());
        assert!(caller != frame("2 different (app)").unwrap());

        let mut inline = bare("1 _RNvCs1234_3foo3bar+0x1").unwrap();
        let mut later = bare("2 _RNvCs1234_3foo3bar+0x2").unwrap();
        inline.source = Some(("src.rs", 7));
        later.source = inline.source;
        assert!(inline == later);
        later.source = Some(("src.rs", 8));
        assert!(inline != later);
        later.source = Some(("other.rs", 7));
        assert!(inline != later);
        later.source = None;
        assert!(inline != later);

        for unknown in ["[unknown]", "??", "???"] {
            let first = format!("1 {unknown}+0x1 (app)");
            let second = format!("2 {unknown}+0x2 (app)");
            let first = frame(&first).unwrap();
            let second = frame(&second).unwrap();
            assert!(first != second);
            assert_eq!(first.name().0, "0x1");
            assert_eq!(second.name().0, "0x2");
        }
    }

    #[test]
    fn frames_split_into_pc_symbol_and_image() {
        let parts = |line| frame(line).map(|f| (f.name().0.into_owned(), f.image));
        let named = |name: &str, image| Some((name.to_owned(), Some(image)));
        assert_eq!(
            parts("7ff1 worker::operator+(int)+0xfe (/bin/Test App (deleted))"),
            named("worker::operator+(int)", "/bin/Test App (deleted)")
        );
        assert_eq!(
            parts("ffff [unknown] ([kernel.kallsyms])"),
            named("0xffff", "[kernel.kallsyms]")
        );
        assert_eq!(parts("0x7F ?? (lib)"), named("0x7F", "lib"));
        assert_eq!(parts("7ff2 run+0x5 (/bin/app)"), named("run", "/bin/app"));
        assert_eq!(parts("7ff2 a+b (/bin/app)"), named("a+b", "/bin/app"));
        assert_eq!(parts("7ff2 a+0xzz (/bin/app)"), named("a+0xzz", "/bin/app"));
        assert_eq!(parts("7ff4 run (inlined)"), Some(("run".to_owned(), None)));
        assert_eq!(
            parts("1 _ZN3foo3bar17h0123456789abcdefE+0x1 (app)"),
            named("foo::bar", "app")
        );
        for bad in [
            "11 foo ()",
            "invalid stack row",
            "7ff1 (/lib/x.so)",
            "7ff1 run",
            "7ff1 run(/lib/x.so)",
            "11111111111111111 run (lib)",
            "0x run (lib)",
            "7ff1 run (lib",
            "7ff1 run lib)",
            "7ff1",
        ] {
            assert!(frame(bad).is_none(), "{bad}");
        }
        assert_eq!(module("/bin/Test App (deleted)"), "Test App");
        assert_eq!(module("[kernel.kallsyms]"), "[kernel.kallsyms]");
    }
}
