//! The profiler redraws hundreds of changing ASCII measurements. Shape and
//! rasterize that small alphabet once per scale, then place glyphs directly.
//! Imported symbols can also contain arbitrary UTF-8. Keep a small cache of
//! shaped runs for those. Only the bytes that could fit on screen matter.

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use ev_draw::atlas::{Atlas, GlyphKey, GlyphSlot};
use ev_draw::color::{Paint, Rgba};
use ev_draw::frame::{Frame, Slot, SlotId};
use ev_draw::geom::{Point, Rect};
use ev_draw::instance::Instance;
use ev_draw::text::{ShapedGlyph, Shaper, StyleRun, TextStyle};
use ev_ui::PaintCx;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy)]
pub enum Face {
    Normal,
}

const FACES: [(&str, u16, f32); 1] = [("system", 400, 13.0)];

#[derive(Clone, Copy)]
struct Letter {
    advance: f32,
    rect: Rect,
    slot: GlyphSlot,
    bitmap: bool,
}

// Boxed keys/runs retain only their used storage; the generation fits in
// the bytes saved compared with String + Vec.
struct CachedRun {
    letters: Box<[Letter]>,
    seen: u32,
    reused: bool,
}

const MAX_RUNS: usize = 512;
const MAX_GLYPHS: usize = 16_384;
const RECENT_REFUSALS: usize = 8;

#[derive(Default)]
struct Runs {
    by_text: FxHashMap<Box<str>, CachedRun>,
    glyphs: u32,
    frame: u32,
    touched: u32,
    stale: u32,
    guarded_runs: u32,
    guarded_glyphs: u32,
    refusal_keys: [u64; RECENT_REFUSALS],
    refusal_count: usize,
    refusal_next: usize,
    warm_admitted: bool,
}

impl Runs {
    fn clear(&mut self) {
        self.by_text.clear();
        self.glyphs = 0;
        self.touched = 0;
        self.stale = 0;
        self.guarded_runs = 0;
        self.guarded_glyphs = 0;
    }

    // Labels seen last frame have not yet had a chance to be drawn this
    // frame. Only labels missing a complete frame are stale.
    fn begin_frame(&mut self) {
        // Under-capacity cache hits do not need an aging policy yet.
        if self.frame == 0 {
            self.warm_admitted = false;
            return;
        }
        self.frame = self.frame.wrapping_add(1);
        self.refusal_count = 0;
        self.refusal_next = 0;
        self.guarded_runs = 0;
        self.guarded_glyphs = 0;
        if self.frame == 0 {
            self.clear();
        } else {
            self.stale =
                u32::try_from(self.by_text.len()).expect("bounded run count") - self.touched;
            self.touched = 0;
        }
    }

    fn remove_one(&mut self) {
        let frame = self.frame;
        let (_, evicted) = self
            .by_text
            .extract_if(|_, run| frame.wrapping_sub(run.seen) > 1)
            .next()
            .expect("stale count corresponds to a run");
        self.glyphs -= u32::try_from(evicted.letters.len()).expect("bounded glyph count");
        self.stale -= 1;
    }

    // Repeated misses may displace an older run, or one not itself admitted
    // for repetition this paint. Do not dismantle protected repeats.
    fn evict_for_repeat(&mut self) -> bool {
        let frame = self.frame;
        let victim = self
            .by_text
            .extract_if(|_, run| run.seen != frame)
            .next()
            .or_else(|| self.by_text.extract_if(|_, run| !run.reused).next());
        let Some((_, victim)) = victim else {
            return false;
        };
        self.glyphs -= u32::try_from(victim.letters.len()).expect("bounded glyph count");
        if victim.seen == frame {
            self.touched -= 1;
        }
        true
    }

    fn admit(&mut self, text: &str, letters: Vec<Letter>) -> Option<Vec<Letter>> {
        debug_assert!(!self.by_text.contains_key(text));
        let len = u32::try_from(letters.len()).unwrap();
        debug_assert!(letters.len() <= MAX_GLYPHS);
        // If even removing all unprotected runs cannot make room, keep
        // those runs intact and draw the new shape transiently.
        if self.guarded_runs as usize >= MAX_RUNS
            || self.guarded_glyphs as usize + letters.len() > MAX_GLYPHS
        {
            return Some(letters);
        }
        let mut reused = false;
        while self.glyphs as usize + letters.len() > MAX_GLYPHS || self.by_text.len() >= MAX_RUNS {
            if self.frame == 0 {
                self.frame = 1;
                if self.warm_admitted {
                    for run in self.by_text.values_mut() {
                        run.seen = self.frame;
                    }
                    self.touched = u32::try_from(self.by_text.len()).expect("bounded run count");
                } else {
                    self.touched = 0;
                }
            }
            if self.stale != 0 {
                self.remove_one();
            } else {
                if !reused {
                    // A fingerprint is only a bounded admission hint; exact
                    // cache identity still uses the full text key.
                    let mut hash = rustc_hash::FxHasher::default();
                    text.hash(&mut hash);
                    let fingerprint = hash.finish();
                    if self.refusal_keys[..self.refusal_count].contains(&fingerprint) {
                        reused = true;
                    } else {
                        self.refusal_keys[self.refusal_next] = fingerprint;
                        self.refusal_next = (self.refusal_next + 1) % RECENT_REFUSALS;
                        self.refusal_count = (self.refusal_count + 1).min(RECENT_REFUSALS);
                        return Some(letters);
                    }
                }
                if !self.evict_for_repeat() {
                    return Some(letters);
                }
            }
        }
        if self.frame == 0 {
            self.warm_admitted = true;
        }
        self.glyphs += len;
        self.touched += 1;
        if reused {
            self.guarded_runs += 1;
            self.guarded_glyphs += len;
        }
        self.by_text.insert(
            text.into(),
            CachedRun {
                letters: letters.into_boxed_slice(),
                seen: self.frame,
                reused,
            },
        );
        // Churn can enlarge the allocation even though the live run count is
        // bounded. Reclaim a table that is more than twice its live entries.
        if self.by_text.capacity() > self.by_text.len() * 2 {
            self.by_text.shrink_to_fit();
        }
        None
    }
    fn get(&mut self, text: &str) -> Option<&[Letter]> {
        let frame = self.frame;
        if frame == 0 {
            return self.by_text.get(text).map(|run| run.letters.as_ref());
        }
        let run = self.by_text.get_mut(text)?;
        if run.seen != frame {
            self.touched += 1;
            if frame.wrapping_sub(run.seen) > 1 {
                self.stale -= 1;
            }
            run.seen = frame;
            run.reused = false;
        }
        Some(&run.letters)
    }
}
pub struct Fonts {
    shaper: Arc<dyn Shaper>,
    atlas: Atlas,
    letters: Vec<Letter>,
    runs: [Runs; FACES.len()],
    epoch: u64,
    scale: f32,
}

const COUNT: usize = 95;

impl Fonts {
    pub fn new(shaper: Arc<dyn Shaper>, atlas: Atlas) -> Self {
        Self {
            shaper,
            atlas,
            letters: Vec::with_capacity(COUNT * FACES.len()),
            runs: std::array::from_fn(|_| Runs::default()),
            epoch: 0,
            scale: 0.,
        }
    }

    pub(crate) fn begin_frame(&mut self) {
        for runs in &mut self.runs {
            runs.begin_frame();
        }
    }

    fn style(&self, (name, weight, size): (&str, u16, f32)) -> TextStyle {
        TextStyle {
            font: self.shaper.font(name, weight, false),
            size,
            line_height: size,
            paint: ink(0),
            underline: false,
            strike: false,
            background: None,
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn letter(&self, g: ShapedGlyph, size: f32) -> Letter {
        let scale = self.scale;
        let key = GlyphKey {
            font: g.font,
            glyph: g.glyph,
            size_q: (size * scale * 4.).round() as u16,
            subpixel: 0,
        };
        let (slot, e) = self
            .atlas
            .glyph_entry(key, &mut |image| self.shaper.rasterize(key, image));
        Letter {
            advance: g.advance,
            slot,
            bitmap: e.kind == 1,
            rect: Rect::new(
                g.x_offset + f32::from(e.left) / scale,
                g.y_offset - f32::from(e.top) / scale,
                f32::from(e.w) / scale,
                f32::from(e.h) / scale,
            ),
        }
    }

    fn refresh(&mut self, scale: f32) {
        let epoch = self.atlas.epoch();
        if self.epoch == epoch && self.scale.to_bits() == scale.to_bits() {
            return;
        }
        self.scale = scale;
        self.letters.clear();
        for runs in &mut self.runs {
            runs.clear();
            runs.frame = 0;
            runs.refusal_count = 0;
            runs.refusal_next = 0;
            runs.warm_admitted = false;
        }
        let mut glyphs = Vec::new();
        for face in FACES {
            let style = self.style(face);
            for byte in b' '..=b'~' {
                glyphs.clear();
                let text = [byte];
                self.shaper.shape(
                    std::str::from_utf8(&text).unwrap(),
                    &[StyleRun { len: 1, style }],
                    &mut glyphs,
                );
                self.letters.push(self.letter(glyphs[0], style.size));
            }
        }
        self.epoch = epoch;
    }

    fn shaped<'a>(
        &'a mut self,
        face: Face,
        text: &str,
        transient: &'a mut Vec<Letter>,
    ) -> &'a [Letter] {
        let i = face as usize;
        if self.runs[i].by_text.contains_key(text) {
            if self.runs[i].frame == 0 {
                return &self.runs[i].by_text[text].letters;
            }
            return self.runs[i].get(text).unwrap();
        }
        let style = self.style(FACES[i]);
        let mut glyphs = Vec::new();
        let plain: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        self.shaper.shape(
            &plain,
            &[StyleRun {
                len: u32::try_from(plain.len()).unwrap(),
                style,
            }],
            &mut glyphs,
        );
        let run: Vec<_> = glyphs
            .into_iter()
            .map(|g| self.letter(g, style.size))
            .collect();
        if run.len() > MAX_GLYPHS || text.len() > crate::LABEL_LIMIT {
            *transient = run;
            return transient;
        }
        match self.runs[i].admit(text, run) {
            Some(run) => {
                *transient = run;
                transient
            }
            None => self.runs[i].get(text).unwrap(),
        }
    }

    #[cfg(test)]
    fn with_shaped<R>(&mut self, face: Face, text: &str, draw: impl FnOnce(&[Letter]) -> R) -> R {
        let mut transient = Vec::new();
        draw(self.shaped(face, text, &mut transient))
    }

    fn face(&self, face: Face) -> &[Letter] {
        let start = face as usize * COUNT;
        &self.letters[start..start + COUNT]
    }
}

fn ink(rgb: u32) -> Paint {
    Paint::Literal(Rgba::hex((rgb << 8) | 0xff))
}

pub struct Canvas<'a> {
    frame: &'a mut Frame,
    slot: SlotId,
    fonts: &'a mut Fonts,
}

impl<'a> Canvas<'a> {
    pub fn new(cx: &'a mut PaintCx, fonts: &'a mut Fonts, area: Rect) -> Self {
        fonts.refresh(cx.scale().0);
        let frame = cx.frame();
        let slot = frame.slot(Slot::new(Point::default(), area, 1.));
        Self { frame, slot, fonts }
    }

    pub fn fill(&mut self, rect: Rect, color: u32, radius: f32) {
        if rect.w > 0. && rect.h > 0. {
            self.frame
                .mid(Instance::quad(rect, ink(color)).radius(radius), self.slot);
        }
    }

    /// Keep the fill and its selection ring in one instance, even on dense tracks.
    pub fn bar(&mut self, rect: Rect, color: u32, edge: Option<(f32, u32)>) {
        let radius = if rect.w >= 5. { 1.5 } else { 0. };
        let mut bar = Instance::quad(rect, ink(color)).radius(radius);
        if let Some((width, stroke)) = edge
            && rect.w >= 3.
        {
            bar = bar.border(width.min((rect.w - 1.) * 0.5), ink(stroke));
        }
        self.frame.mid(bar, self.slot);
    }

    pub fn width(&self, face: Face, text: &str) -> f32 {
        let letters = self.fonts.face(face);
        text.bytes().map(|b| letters[index(b)].advance).sum()
    }

    /// Return the next pen position so different faces can share a baseline.
    pub fn text(&mut self, x: f32, baseline: f32, face: Face, color: u32, text: &str) -> f32 {
        let letters = self.fonts.face(face);
        let scale = self.fonts.scale;
        let paint = ink(color);
        let mut x = x;
        for b in text.bytes() {
            let letter = &letters[index(b)];
            let mut r = letter.rect;
            if r.w > 0. {
                r.x += (x * scale).round() / scale;
                r.y += (baseline * scale).round() / scale;
                self.frame
                    .mid(Instance::glyph(r, letter.slot, paint), self.slot);
            }
            x += letter.advance;
        }
        x
    }

    /// Single-line external label. Stop before the edge of the cell and
    /// show when text was omitted. Never format a path into a numeric Label.
    pub fn fit(&mut self, x: f32, y: f32, width: f32, face: Face, color: u32, text: &str) {
        self.fit_end(x, y, width, face, color, text);
    }

    /// Return the pen after the full label, or the cell edge after clipping.
    pub fn fit_end(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        face: Face,
        color: u32,
        text: &str,
    ) -> f32 {
        let dots = self.width(face, "...");
        if width < dots {
            return x + width;
        }
        // Bound shaping even for an adversarial name containing thousands of
        // zero-advance marks.
        let end = text.floor_char_boundary(text.len().min(crate::LABEL_LIMIT));
        let clipped = end < text.len();
        let text = &text[..end];
        let scale = self.fonts.scale;
        let (pen, omitted) = if text.as_bytes().iter().all(|b| (b' '..=b'~').contains(b)) {
            let letters = self.fonts.face(face);
            let (n, advance) = prefix(
                text.bytes().map(|b| letters[index(b)].advance),
                width,
                dots,
                clipped,
            );
            self.text(x, y, face, color, &text[..n]);
            (x + advance, n < text.len() || clipped)
        } else {
            let mut transient = Vec::new();
            let run = self.fonts.shaped(face, text, &mut transient);
            let (n, advance) = prefix(run.iter().map(|l| l.advance), width, dots, clipped);
            let mut pos = x;
            for letter in &run[..n] {
                let rect = letter
                    .rect
                    .translate((pos * scale).round() / scale, (y * scale).round() / scale);
                if !rect.is_empty() {
                    let glyph = Instance::glyph(rect, letter.slot, ink(color));
                    self.frame.mid(
                        if letter.bitmap {
                            glyph.color_bitmap()
                        } else {
                            glyph
                        },
                        self.slot,
                    );
                }
                pos += letter.advance;
            }
            (x + advance, n < run.len() || clipped)
        };
        if omitted {
            self.text(pen, y, face, color, "...");
            x + width
        } else {
            pen
        }
    }
}

fn prefix(
    advances: impl Iterator<Item = f32>,
    width: f32,
    dots: f32,
    clipped: bool,
) -> (usize, f32) {
    let (mut n, mut sum) = (0, 0.);
    let mut cut = (0, 0.);
    for advance in advances {
        sum += advance;
        if sum > width {
            return cut;
        }
        n += 1;
        if sum + dots <= width {
            cut = (n, sum);
        }
    }
    if clipped { cut } else { (n, sum) }
}

fn index(b: u8) -> usize {
    usize::from(if (b' '..=b'~').contains(&b) { b } else { b'?' } - b' ')
}

#[cfg(test)]
mod tests {
    use super::*;
    use ev_draw::text::FixedShaper;

    #[test]
    fn labels_reserve_ellipsis_only_when_needed() {
        let fit = |w, cut| prefix([2., 4., 1., 3.].into_iter(), w, 3., cut).0;
        assert_eq!(fit(10., false), 4);
        assert_eq!(fit(10., true), 3);
        assert_eq!(fit(9., false), 2);
        assert_eq!(fit(4., false), 0);
    }

    #[test]
    fn external_text_cache_tracks_scale_and_bounds_names() {
        let mut fonts = Fonts::new(Arc::new(FixedShaper), Atlas::default());
        fonts.refresh(1.);
        for i in 0..520 {
            assert!(!fonts.with_shaped(Face::Normal, &format!("調査\n{i}"), |r| r.is_empty()));
        }
        let count = || fonts.runs[Face::Normal as usize].by_text.len();
        assert!(count() > 0 && count() <= 512);
        fonts.refresh(2.);
        assert!(fonts.runs[Face::Normal as usize].by_text.is_empty());
    }
}

#[cfg(test)]
mod bounded_cache_tests {
    use super::*;

    fn letters(n: usize) -> Vec<Letter> {
        vec![
            Letter {
                advance: 1.,
                rect: Rect::new(0., 0., 1., 1.),
                slot: GlyphSlot(0),
                bitmap: false,
            };
            n
        ]
    }

    fn check(r: &Runs) {
        assert!(r.by_text.len() <= MAX_RUNS);
        assert!(r.glyphs as usize <= MAX_GLYPHS);
        assert_eq!(
            r.glyphs as usize,
            r.by_text.values().map(|v| v.letters.len()).sum::<usize>()
        );
        assert_eq!(
            r.touched as usize,
            r.by_text.values().filter(|v| v.seen == r.frame).count()
        );
        assert_eq!(
            r.stale as usize,
            r.by_text
                .values()
                .filter(|v| r.frame.wrapping_sub(v.seen) > 1)
                .count()
        );
        let protected = r
            .by_text
            .values()
            .filter(|run| run.reused && run.seen == r.frame);
        assert_eq!(r.guarded_runs as usize, protected.clone().count());
        assert_eq!(
            r.guarded_glyphs as usize,
            protected.map(|run| run.letters.len()).sum::<usize>()
        );
    }

    fn touch(r: &mut Runs, key: &str, n: usize) -> bool {
        let hit = if let Some(run) = r.get(key) {
            assert_eq!(run.len(), n);
            true
        } else {
            let admitted = r.admit(key, letters(n)).is_none();
            assert_eq!(r.by_text.contains_key(key), admitted);
            false
        };
        check(r);
        hit
    }

    #[test]
    fn disjoint_repeated_labels_do_not_thrash_a_full_previous_frame() {
        for (count, glyphs) in [(MAX_RUNS, 8), (MAX_RUNS + 1, 8), (16, 1024), (17, 1024)] {
            let mut r = Runs::default();
            r.begin_frame();
            for id in 0..count {
                assert!(!touch(&mut r, &format!("old{id}"), glyphs));
            }
            r.begin_frame();
            let misses = (0..2000)
                .filter(|id| !touch(&mut r, if id % 2 == 0 { "new-a" } else { "new-b" }, glyphs))
                .count();
            assert!(misses <= 4, "{misses}");
            r.begin_frame();
            assert!(touch(&mut r, "new-a", glyphs));
            assert!(touch(&mut r, "new-b", glyphs));
        }
    }

    #[test]
    fn churn_then_settled_camera_recovers() {
        let mut r = Runs::default();
        let mut rng = 1u32;
        for frame in 0..50 {
            r.begin_frame();
            check(&r);
            for i in 0..960 {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                let id = if i % 3 == 0 {
                    rng % 512
                } else {
                    frame * 960 + i
                };
                touch(&mut r, &format!("key{id}"), 1 + (id % 96) as usize);
            }
        }
        for frame in 0..4 {
            r.begin_frame();
            check(&r);
            let hits = (0..300)
                .filter(|id| touch(&mut r, &format!("settled{id}"), 17))
                .count();
            if frame >= 2 {
                assert_eq!(hits, 300);
            }
        }
        r.begin_frame();
        r.begin_frame();
        r.begin_frame();
        check(&r);
        r.frame = u32::MAX;
        r.begin_frame();
        check(&r);
        assert!(r.by_text.is_empty());
    }

    #[test]
    fn late_repeated_labels_can_enter_a_full_current_frame() {
        let mut r = Runs::default();
        r.begin_frame();
        for id in 0..MAX_RUNS {
            touch(&mut r, &format!("old{id}"), 8);
        }
        let misses = (0..2000)
            .filter(|id| !touch(&mut r, if id % 2 == 0 { "new-a" } else { "new-b" }, 8))
            .count();
        assert!(misses <= 4, "{misses}");
    }

    #[test]
    fn impossible_repeat_cannot_discard_unprotected_runs() {
        let mut r = Runs::default();
        r.begin_frame();
        for id in 0..MAX_RUNS {
            touch(&mut r, &format!("small{id}"), 32);
        }
        for id in 0..15 {
            let name = format!("protected{id}");
            assert!(!touch(&mut r, &name, 1024));
            assert!(!touch(&mut r, &name, 1024));
            assert!(touch(&mut r, &name, 1024));
        }
        assert_eq!(r.guarded_glyphs, 15 * 1024);
        let small: Vec<_> = r
            .by_text
            .keys()
            .filter(|k| k.starts_with("small"))
            .cloned()
            .collect();
        assert_eq!(small.len(), 32);
        for _ in 0..2 {
            assert!(!touch(&mut r, "cannot-fit", 2048));
            for key in &small {
                assert!(touch(&mut r, key, 32));
            }
        }
    }

    #[test]
    fn cyclic_short_labels_have_bounded_misses() {
        let mut r = Runs::default();
        for frame in 0..4 {
            r.begin_frame();
            let misses = (0..720)
                .filter(|id| {
                    let id = if frame % 2 == 0 { *id } else { 719 - *id };
                    !touch(&mut r, &format!("key{id}"), 8)
                })
                .count();
            if frame > 0 {
                assert!(misses <= 210, "{misses}");
            }
        }
    }

    #[test]
    fn oversized_shape_is_returned_but_not_retained() {
        let mut fonts = Fonts::new(Arc::new(ev_draw::text::FixedShaper), Atlas::default());
        fonts.refresh(1.);
        assert!(!fonts.with_shaped(Face::Normal, "調", |r| r.is_empty()));
        let name = "調".repeat(MAX_GLYPHS + 1);
        assert_eq!(
            fonts.with_shaped(Face::Normal, &name, |run| run.len()),
            MAX_GLYPHS + 1
        );
        let name = "調".repeat(crate::LABEL_LIMIT / 3 + 1);
        assert!(!fonts.with_shaped(Face::Normal, &name, |run| run.is_empty()));
        assert_eq!(fonts.runs[Face::Normal as usize].by_text.len(), 1);
        check(&fonts.runs[Face::Normal as usize]);
    }

    #[test]
    fn cache_entry_size_not_increased() {
        assert!(
            std::mem::size_of::<(Box<str>, CachedRun)>()
                <= std::mem::size_of::<(String, Vec<Letter>)>()
        );
    }
}
