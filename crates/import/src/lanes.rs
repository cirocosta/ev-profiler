//! On which track of a thread a span goes. The spans of one track nest,
//! and the spans of a thread can cross.

use std::ops::Range;

/// how many tracks the spans of one thread may take.
pub(crate) const MAX_LANES: usize = 8;

/// The tracks of one thread while its spans are placed. Each step looks
/// at every lane, so the bound on the lanes also bounds the work.
pub(crate) struct Lanes {
    /// where the open spans of each lane end, outermost first.
    open_ends: Vec<Vec<u64>>,
    most: usize,
    depth: usize,
}

impl Lanes {
    /// At most `lanes` tracks with at most `depth` spans open on each.
    pub fn new(lanes: usize, depth: usize) -> Self {
        Self {
            open_ends: Vec::new(),
            most: lanes,
            depth,
        }
    }

    /// The number of the lane for a span, from 0. A number that was not
    /// given before is the next one, and `None` is no lane at all. Spans
    /// come in order of start, the longer of two that start together
    /// first.
    pub fn place(&mut self, span: &Range<u64>) -> Option<usize> {
        // the first lane where nothing is open, or where the innermost
        // open span ends no earlier than this one.
        let fits = self.open_ends.iter_mut().position(|open| {
            while open.last().is_some_and(|&end| end <= span.start) {
                open.pop();
            }
            open.len() < self.depth && open.last().is_none_or(|&end| end >= span.end)
        });
        let lane = match fits {
            Some(lane) => lane,
            None if self.open_ends.len() == self.most => return None,
            None => {
                self.open_ends.push(Vec::new());
                self.open_ends.len() - 1
            }
        };
        self.open_ends[lane].push(span.end);
        Some(lane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(lanes: usize, depth: usize, spans: &[Range<u64>]) -> Vec<Option<usize>> {
        let mut lanes = Lanes::new(lanes, depth);
        spans.iter().map(|span| lanes.place(span)).collect()
    }

    #[test]
    fn a_span_goes_to_the_first_lane_on_which_it_nests() {
        // the second crosses the first, the third is inside both, and
        // the last starts where everything ended.
        let spans = [0..10, 5..15, 6..9, 8..20, 15..16, 20..30];
        let expected = [0, 1, 0, 2, 0, 0].map(Some);
        assert_eq!(placed(3, 9, &spans), expected);
        // no lane is left for the fourth, which then blocks nothing.
        let expected = [Some(0), Some(1), Some(0), None, Some(0), Some(0)];
        assert_eq!(placed(2, 9, &spans), expected);
        assert_eq!(placed(0, 9, &spans[..1]), [None]);
    }

    #[test]
    fn a_lane_is_no_deeper_than_its_bound() {
        let spans = [0..10, 1..9, 2..8, 3..7, 4..6];
        assert_eq!(
            placed(2, 2, &spans),
            [Some(0), Some(0), Some(1), Some(1), None]
        );
    }
}
