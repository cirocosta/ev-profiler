//! speedscope files: a table of frames that all profiles share, and
//! profiles that are sampled (stacks and weights) or evented (frames
//! that open and close).
//!
//! The document is walked three times. The first walk finds `shared`
//! and `profiles` and checks the syntax to the end. The second reads
//! the header of every profile, because the headers together say where
//! the shared clock starts. The third reads samples and events. A
//! profile leaves nothing in memory but its header: `samples` and
//! `weights` are read side by side.

use crate::demangle::demangle;
use crate::error::Flaw;
use crate::json::{Json, ValueKind, Wide, scaled_wide};
use evp_model::{
    Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit,
};

pub(crate) const FORMAT: &str = "speedscope";

/// the most frames that the shared table may hold.
const MAX_FRAMES: usize = 500_000;
/// samples and events of all profiles together.
const MAX_ITEMS: u32 = 4_000_000;
/// the most bytes in the `file` of a frame.
const MAX_FILE_BYTES: usize = 65_536;

/// a time keeps this many decimals below a nanosecond
/// until it is rounded. One nanosecond is a grain of this size.
const SUB_DIGITS: u32 = 18;
const GRAIN: u128 = 10u128.pow(SUB_DIGITS);
/// the largest weight and the largest tick.
const MAX_WHOLE: u128 = (1 << 64) - 1;

const OVERFLOW: &str = "speedscope clock range or weight overflow";
const OUTSIDE: &str = "speedscope frame index outside shared.frames";

/// Whole ticks or units, half up.
fn round(grains: u128, grain: u128) -> Result<u64, Flaw> {
    let whole = grains / grain + u128::from(grains % grain >= grain.div_ceil(2));
    u64::try_from(whole).map_err(|_| OVERFLOW.into())
}

/// what the values of a profile measure, and how their
/// text becomes an exact integer.
#[derive(Clone, Copy)]
struct Scale {
    unit: Unit,
    /// the power of ten that turns a value of the file into grains.
    power: u32,
    /// how many grains make one tick or one unit of weight.
    grain: u128,
}

impl Scale {
    fn of(unit: &str) -> Option<Self> {
        let time = |power| Self {
            unit: Unit::Time,
            power: power + SUB_DIGITS,
            grain: GRAIN,
        };
        let whole = |unit| Self {
            unit,
            power: 0,
            grain: 1,
        };
        Some(match unit {
            "seconds" => time(9),
            "milliseconds" => time(6),
            "microseconds" => time(3),
            "nanoseconds" => time(0),
            "bytes" => whole(Unit::Bytes),
            "none" => whole(Unit::Count),
            _ => return None,
        })
    }

    fn timed(self) -> bool {
        self.unit == Unit::Time
    }

    /// a value of the file in grains.
    fn exact(self, text: &str) -> Result<Wide, Flaw> {
        let value = scaled_wide(text, self.power);
        if self.timed() {
            return value
                .filter(|value| value.magnitude <= MAX_WHOLE * GRAIN)
                .ok_or_else(|| "invalid or overflowing speedscope time".into());
        }
        match value {
            Some(value) if !value.exact => {
                Err("speedscope bytes and counts must be whole numbers".into())
            }
            Some(value) if value.magnitude <= MAX_WHOLE => Ok(value),
            _ => Err(OVERFLOW.into()),
        }
    }

    /// A value that may lie below zero: `startValue`, `endValue` and
    /// the place of an event.
    fn signed(self, text: &str) -> Result<i128, Flaw> {
        let value = self.exact(text)?;
        let magnitude = i128::try_from(value.magnitude).map_err(|_| OVERFLOW)?;
        Ok(if value.negative {
            -magnitude
        } else {
            magnitude
        })
    }
}

/// the clock that all profiles with a time unit share.
#[derive(Default)]
struct Clock {
    /// the smallest `startValue` of those profiles, in grains.
    origin: i128,
    /// the tick that stands for the origin.
    base: u64,
    /// where tick 0 lies, in nanoseconds: at 0, or at the origin when
    /// that is below zero.
    zero: i128,
}

impl Clock {
    /// The difference to the origin is rounded, not the value itself.
    fn tick(&self, at: i128) -> Result<u64, Flaw> {
        let after = at
            .checked_sub(self.origin)
            .and_then(|after| u128::try_from(after).ok())
            .ok_or(OVERFLOW)?;
        self.base
            .checked_add(round(after, GRAIN)?)
            .ok_or_else(|| OVERFLOW.into())
    }
}

/// What a profile holds besides its header, still unread.
enum Body<'a> {
    Sampled {
        samples: Json<'a>,
        weights: Json<'a>,
    },
    Evented(Json<'a>),
}

/// the header of one profile, and its track.
struct Header<'a> {
    track: TrackId,
    scale: Scale,
    start: i128,
    end: i128,
    body: Body<'a>,
}

/// A frame that an `O` event opened and no `C` event closed yet.
struct OpenFrame {
    index: usize,
    path: PathId,
    /// its place among the spans of the profile, when it has a clock.
    span: usize,
}

/// a value that is not `null`, set aside to be read
/// when its turn comes.
fn member<'a>(json: &mut Json<'a>, what: &'static str) -> Result<Option<Json<'a>>, Flaw> {
    Ok(json.nullable_raw()?.map(|value| value.named(what)))
}

/// an index that names a profile. Anything else is a
/// hint that cannot be followed, and no reason to refuse the file.
fn profile_index(json: &mut Json<'_>) -> Result<Option<usize>, Flaw> {
    if json.peek()? == ValueKind::Number {
        return Ok(json.number()?.parse().ok());
    }
    json.skip()?;
    Ok(None)
}

/// a string of exactly one character.
fn single_char(json: &mut Json<'_>) -> Result<char, Flaw> {
    json.peek()?;
    let start = json.offset();
    let text = json.string()?;
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) => Ok(letter),
        _ => Err(json.invalid_at(start)),
    }
}

struct Reader {
    builder: Builder,
    /// the symbol of every frame, by its index.
    frames: Vec<SymbolId>,
    clock: Clock,
    /// how many more samples and events may be read.
    left: u32,
    /// the frame indices of the sample before and the path each one
    /// ends. samples next to each other mostly share their callers, so
    /// the shared part is compared and not looked up again.
    stack: Vec<(usize, PathId)>,
    open: Vec<OpenFrame>,
    /// the frames of the evented profile that is being
    /// read, in the order they opened.
    spans: Vec<(std::ops::Range<u64>, SymbolId)>,
    /// `[no stack]`, once an empty stack was charged to it.
    no_stack: Option<SymbolId>,
    /// samples with a weight above zero whose record came out as 0.
    rounded_away: u64,
    /// a sampled profile was put on the clock.
    laid_out: bool,
}

impl Reader {
    /// the frame table. `json` is the value
    /// of `shared`.
    fn frames(&mut self, mut json: Json<'_>) -> Result<(), Flaw> {
        json.object()?;
        let brace = json.offset() - 1;
        let mut frames = None;
        while let Some(key) = json.key()? {
            // of a repeated member the last one is read.
            if key == "frames" {
                frames = Some(json.raw()?);
            } else {
                json.skip()?;
            }
        }
        let mut json = frames.ok_or_else(|| json.invalid_at(brace))?;
        json.array()?;
        json.about("speedscope frames");
        while json.element()? {
            if self.frames.len() == MAX_FRAMES {
                return Err("too many speedscope frames".into());
            }
            let symbol = self.frame(&mut json)?;
            self.frames.push(symbol);
        }
        Ok(())
    }

    /// one frame of the table as a symbol: its name, file and line. A
    /// blank name is `(anonymous)`. Frames that agree in all three are one
    /// symbol, whatever their `col`.
    fn frame(&mut self, json: &mut Json<'_>) -> Result<SymbolId, Flaw> {
        json.object()?;
        let brace = json.offset() - 1;
        let (mut name, mut file, mut line) = (None, None, None);
        while let Some(key) = json.key()? {
            match &*key {
                "name" => name = Some(json.string()?),
                "file" => file = json.nullable(Json::string)?,
                "line" => line = json.nullable(Json::integer)?,
                // the type is checked and the value dropped.
                "col" => drop(json.nullable(Json::integer)?),
                _ => json.skip()?,
            }
        }
        let name = name.ok_or_else(|| json.invalid_at(brace))?;
        let file = file.unwrap_or_default();
        if file.len() > MAX_FILE_BYTES {
            return Err("speedscope source path exceeds 64 KiB".into());
        }
        let name = if name.trim().is_empty() {
            "(anonymous)".into()
        } else {
            demangle(&name)
        };
        // a line the model cannot hold is a line that is not known.
        let line = line.and_then(|line| u32::try_from(line).ok()).unwrap_or(0);
        let symbol = SymbolRef::new(&name).file(&file, line);
        Ok(self.builder.symbol(symbol)?)
    }

    /// the header of the next profile.
    /// Its track is made here, so the model's limit on tracks bounds
    /// the headers that are kept.
    fn header<'a>(&mut self, json: &mut Json<'a>) -> Result<Header<'a>, Flaw> {
        json.object()?;
        let brace = json.offset() - 1;
        let (mut kind, mut name, mut unit) = (None, None, None);
        let (mut start, mut end) = (None, None);
        let (mut samples, mut weights, mut events) = (None, None, None);
        while let Some(key) = json.key()? {
            match &*key {
                "type" => kind = Some(json.string()?),
                "name" => name = Some(json.string()?),
                "unit" => unit = Some(json.string()?),
                "startValue" => start = Some(json.number()?),
                "endValue" => end = Some(json.number()?),
                "samples" => samples = member(json, "speedscope samples")?,
                "weights" => weights = member(json, "speedscope weights")?,
                "events" => events = member(json, "speedscope events")?,
                _ => json.skip()?,
            }
        }
        let (Some(kind), Some(name), Some(unit), Some(start), Some(end)) =
            (kind, name, unit, start, end)
        else {
            return Err(json.invalid_at(brace));
        };
        let weighted = match &*kind {
            "sampled" => true,
            "evented" => false,
            _ => return Err("speedscope profile type must be sampled or evented".into()),
        };
        let scale = Scale::of(&unit).ok_or("expected a speedscope time unit, bytes or none")?;
        // both may lie below zero.
        let (start, end) = (scale.signed(start)?, scale.signed(end)?);
        if start > end {
            return Err("speedscope endValue precedes startValue".into());
        }
        let body = if weighted {
            Body::Sampled {
                samples: samples.ok_or("speedscope sampled profile needs samples")?,
                weights: weights.ok_or("speedscope sampled profile needs weights")?,
            }
        } else {
            Body::Evented(events.ok_or("speedscope evented profile needs events")?)
        };
        // with a time unit the samples are points on the shared clock and
        // the events are intervals. bytes and counts have no clock.
        let kind = match (scale.timed(), &body) {
            (true, Body::Sampled { .. }) => Kind::Points,
            (true, Body::Evented(_)) => Kind::Intervals,
            (false, _) => Kind::Aggregate,
        };
        let name = if name.trim().is_empty() {
            "(unnamed)"
        } else {
            &*name
        };
        Ok(Header {
            track: self.builder.track(TrackSpec::new(name, kind, scale.unit))?,
            scale,
            start,
            end,
            body,
        })
    }

    /// Every profile, in file order. `json` is the value of `profiles`.
    fn profiles(&mut self, mut json: Json<'_>, active: Option<usize>) -> Result<(), Flaw> {
        json.array()?;
        let mut headers = Vec::new();
        // a header that cannot be read is reported only
        // after the profiles before it were read to their end.
        let mut failed = None;
        loop {
            match json.element() {
                Ok(true) => match self.header(&mut json) {
                    Ok(header) => headers.push(header),
                    Err(flaw) => break failed = Some(flaw),
                },
                Ok(false) => break,
                Err(flaw) => break failed = Some(flaw),
            }
        }
        self.clock = Self::clock(&headers)?;
        self.builder.clock_base(self.clock.zero);
        for (i, header) in headers.iter().enumerate() {
            // the profile that the file calls active is the preferred track.
            if active == Some(i) {
                self.builder.prefer(header.track);
            }
            match &header.body {
                Body::Sampled { samples, weights } => {
                    self.sampled(header, samples.clone(), weights.clone())?;
                }
                Body::Evented(events) => self.evented(header, events.clone())?,
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// where the shared clock starts.
    fn clock(headers: &[Header<'_>]) -> Result<Clock, Flaw> {
        let timed = headers.iter().filter(|header| header.scale.timed());
        let origin = timed.map(|header| header.start).min().unwrap_or(0);
        let grain = GRAIN.cast_signed();
        // half up on both sides of zero.
        let start = (origin + grain / 2).div_euclid(grain);
        // a tick cannot lie below zero. a clock that starts there is
        // counted from its start, and the model is told where that is.
        let base = u64::try_from(start.max(0)).map_err(|_| OVERFLOW)?;
        Ok(Clock {
            origin,
            base,
            zero: start.min(0),
        })
    }

    fn spend(&mut self) -> Result<(), Flaw> {
        self.left = self
            .left
            .checked_sub(1)
            .ok_or("too many speedscope samples or events")?;
        Ok(())
    }

    /// the place of a frame in the table. An index at or past its end
    /// is refused.
    fn index(&self, index: u64) -> Result<usize, Flaw> {
        usize::try_from(index)
            .ok()
            .filter(|&index| index < self.frames.len())
            .ok_or_else(|| OUTSIDE.into())
    }

    /// the path of the next sample, or the
    /// root for an empty stack.
    fn path(&mut self, samples: &mut Json<'_>) -> Result<PathId, Flaw> {
        samples.array()?;
        samples.about("speedscope frame indices");
        let mut depth = 0;
        let mut path = PathId::ROOT;
        while let Some(index) = samples.unsigned_element()? {
            let index = self.index(index)?;
            match self.stack.get(depth) {
                Some(&(same, known)) if same == index => path = known,
                // from the first frame that differs, nothing of the
                // sample before holds. the model bounds the depth, and
                // with it this list.
                _ => {
                    self.stack.truncate(depth);
                    path = self.builder.push(path, self.frames[index])?;
                    self.stack.push((index, path));
                }
            }
            depth += 1;
        }
        self.stack.truncate(depth);
        samples.about("speedscope samples");
        Ok(path)
    }

    /// what an empty stack is charged to where there is
    /// no clock to carry it.
    fn no_stack(&mut self) -> Result<PathId, Flaw> {
        let symbol = match self.no_stack {
            Some(symbol) => symbol,
            None => self.builder.symbol(SymbolRef::new("[no stack]"))?,
        };
        self.no_stack = Some(symbol);
        Ok(self.builder.push(PathId::ROOT, symbol)?)
    }

    /// a sampled profile, one stack and one weight at a time. The weights
    /// are summed exactly and the sum is rounded after each sample, so the
    /// records add up to the rounded total and no drift builds up. With a
    /// time unit a sample stands at `startValue` plus the weights before it.
    fn sampled(
        &mut self,
        profile: &Header<'_>,
        mut samples: Json<'_>,
        mut weights: Json<'_>,
    ) -> Result<(), Flaw> {
        let Header { track, scale, .. } = *profile;
        // the exact sum of the weights, and its rounding.
        let (mut total, mut rounded) = (0u128, 0u64);
        samples.array()?;
        weights.array()?;
        loop {
            // the two lists are read side by side, so unequal lengths
            // show when one ends before the other.
            let more = samples.element()?;
            if weights.element()? != more {
                return Err("speedscope samples and weights must have equal lengths".into());
            }
            if !more {
                return Ok(());
            }
            self.spend()?;
            let path = self.path(&mut samples)?;
            let weight = scale.exact(weights.number()?)?;
            // a leading `-` makes a weight negative, `-0` included.
            if weight.negative {
                return Err("negative speedscope sample weight".into());
            }
            let before = total;
            total = total.checked_add(weight.magnitude).ok_or(OVERFLOW)?;
            let upto = round(total, scale.grain)?;
            let record = upto - rounded;
            rounded = upto;
            // a weight that was written as more than zero and left no
            // record is counted for a note. a weight of exactly 0 is not.
            if record == 0 && (weight.magnitude > 0 || !weight.exact) {
                self.rounded_away += 1;
            }
            if scale.timed() {
                // the sample stands where the weights
                // before it end.
                let at = i128::try_from(before)
                    .ok()
                    .and_then(|before| profile.start.checked_add(before))
                    .ok_or(OVERFLOW)?;
                let at = self.clock.tick(at)?;
                if record > 0 && path != PathId::ROOT {
                    self.builder.point(track, at, record, path)?;
                    self.laid_out = true;
                } else {
                    // nothing to charge, but the clock was here.
                    self.builder.clock(at);
                }
            } else if record > 0 {
                let path = match path {
                    PathId::ROOT => self.no_stack()?,
                    path => path,
                };
                self.builder.add(track, record, path)?;
            }
        }
    }

    /// whether the next event opens a frame, the frame,
    /// and the exact place of the event.
    fn event(&self, events: &mut Json<'_>, scale: Scale) -> Result<(bool, usize, i128), Flaw> {
        events.object()?;
        let brace = events.offset() - 1;
        let (mut kind, mut frame, mut at) = (None, None, None);
        while let Some(key) = events.key()? {
            match &*key {
                "type" => kind = Some(single_char(events)?),
                "frame" => frame = Some(events.unsigned()?),
                "at" => at = Some(events.number()?),
                _ => events.skip()?,
            }
        }
        let (Some(kind), Some(frame), Some(at)) = (kind, frame, at) else {
            return Err(events.invalid_at(brace));
        };
        let index = self.index(frame)?;
        let opens = match kind {
            'O' => true,
            'C' => false,
            _ => return Err("speedscope event type must be O or C".into()),
        };
        Ok((opens, index, scale.signed(at)?))
    }

    /// an evented profile. `O` opens a frame inside the innermost open
    /// one and `C` closes it. Between two events the innermost open frame
    /// owns the stretch.
    fn evented(&mut self, profile: &Header<'_>, mut events: Json<'_>) -> Result<(), Flaw> {
        let Header { track, scale, .. } = *profile;
        self.open.clear();
        self.spans.clear();
        // the exact place no later event may precede.
        let mut floor = profile.start;
        // the place of the event before, on the axis of the track.
        let mut then = 0;
        events.array()?;
        while events.element()? {
            self.spend()?;
            let (opens, index, at) = self.event(&mut events, scale)?;
            if at < floor || at > profile.end {
                return Err(
                    "speedscope events must be ordered between startValue and endValue".into(),
                );
            }
            floor = at;
            // on the clock a place is a tick. without a clock it is
            // counted from the profile's own `startValue`.
            let now = if scale.timed() {
                self.clock.tick(at)?
            } else {
                let after = u128::try_from(at - profile.start).map_err(|_| OVERFLOW)?;
                round(after, scale.grain)?
            };
            // the innermost open frame owns the stretch
            // since the event before. on a clock the model works that
            // out from the spans; without one it is a weight.
            if let Some(top) = self.open.last()
                && now > then
                && !scale.timed()
            {
                self.builder.add(track, now - then, top.path)?;
            }
            then = now;
            let symbol = self.frames[index];
            if opens {
                // the model bounds the depth, and with
                // it the list of open frames.
                let parent = self.open.last().map_or(PathId::ROOT, |top| top.path);
                let path = self.builder.push(parent, symbol)?;
                let span = self.spans.len();
                if scale.timed() {
                    // the end is known when the frame closes.
                    self.spans.push((now..now, symbol));
                }
                self.open.push(OpenFrame { index, path, span });
                continue;
            }
            // by index, not by symbol.
            let top = self.open.pop().filter(|top| top.index == index);
            let top = top.ok_or("speedscope close must match the last open frame")?;
            if scale.timed() {
                self.spans[top.span].0.end = now;
            }
        }
        // a frame that opened first is the outer of two with one range,
        // so the spans are given in the order they opened.
        for (range, symbol) in self.spans.drain(..) {
            if range.is_empty() {
                // a call that opens and closes on one tick is a mark.
                self.builder.mark(track, range.start, symbol)?;
            } else {
                self.builder.span(track, range, symbol, None)?;
            }
        }
        if self.open.is_empty() {
            Ok(())
        } else {
            Err("speedscope profile ends with open frames".into())
        }
    }

    fn finish(mut self) -> Result<Profile, Flaw> {
        if self.laid_out {
            self.builder.note(
                "Sampled profiles hold no timestamps. \
                 Each sample is placed at startValue plus the weights before it.",
            );
        }
        if self.clock.zero < 0 {
            self.builder.note(format!(
                "The file's clock starts below zero: its earliest startValue is {} ns.",
                self.clock.zero
            ));
        }
        if self.rounded_away > 0 {
            self.builder.note(format!(
                "Positive sample weights rounded to zero nanoseconds ({})",
                self.rounded_away
            ));
        }
        // decoder buffers must not overlap the builder's sealing allocations.
        drop(self.spans);
        drop(self.frames);
        drop(self.stack);
        drop(self.open);
        Ok(self.builder.finish()?)
    }
}

pub(crate) fn read(json: Json<'_>, limits: Limits) -> Result<Profile, Flaw> {
    // a caller can ask for this decoder by name, so it
    // finds its members itself and checks the document to its end.
    let mut json = json.named("speedscope file");
    let (mut shared, mut profiles, mut active) = (None, None, None);
    json.object()?;
    while let Some(key) = json.key()? {
        match &*key {
            "shared" => shared = member(&mut json, "speedscope shared.frames")?,
            "profiles" => profiles = member(&mut json, "speedscope profiles")?,
            "activeProfileIndex" => active = profile_index(&mut json)?,
            // `$schema` is not checked, and no other member is read.
            _ => json.skip()?,
        }
    }
    json.end()?;
    // both are needed, and `shared` is asked for first.
    let shared = shared.ok_or("speedscope needs shared.frames")?;
    let profiles = profiles.ok_or("speedscope needs profiles")?;
    let mut reader = Reader {
        builder: Builder::with_limits(FORMAT, limits),
        frames: Vec::new(),
        clock: Clock::default(),
        left: MAX_ITEMS,
        stack: Vec::new(),
        open: Vec::new(),
        spans: Vec::new(),
        no_stack: None,
        rounded_away: 0,
        laid_out: false,
    };
    reader.frames(shared)?;
    reader.profiles(profiles, active)?;
    reader.finish()
}
