//! Follows every wait to what ended it. While a thread is blocked, what
//! matters is what the thread that will wake it is doing, and if that one
//! is blocked too, the thread that will wake that one. The time of the
//! first thread is covered as before, and a wait has the reason for it
//! in place of itself.

use crate::timeline::{By, Doing, StackId, Thread};
use std::collections::HashMap;

/// threads from a wait to what ends it. a frame limit of the readers is
/// behind this: the stacks of all of them are put together into one.
const MAX_LINKS: usize = 8;

/// The waits that lead to a piece of time. 0 is none.
pub type ChainId = u32;

/// One wait: what led to it, the stack that it is in, and the thread that
/// ended it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub before: ChainId,
    pub stack: StackId,
    pub by: By,
    /// the thread ended a later wait in the same place, after timeouts.
    pub retried: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub from: u64,
    pub to: u64,
    /// is none for what a thread did that is not recorded.
    pub doing: Option<Doing>,
    pub stack: StackId,
    pub chain: ChainId,
}

#[derive(Default)]
pub struct Causes {
    pub pieces: Vec<Piece>,
    /// the CPU samples in the pieces that are on a CPU.
    pub samples: Vec<(u64, StackId, ChainId)>,
}

#[derive(Default)]
pub struct Chains {
    links: Vec<Link>,
    numbers: HashMap<Link, ChainId>,
}

impl Chains {
    pub fn get(&self, chain: ChainId) -> Option<Link> {
        self.links.get((chain as usize).checked_sub(1)?).copied()
    }

    fn number(&mut self, link: Link) -> ChainId {
        *self.numbers.entry(link).or_insert_with(|| {
            self.links.push(link);
            self.links.len() as ChainId
        })
    }
}

struct Walk<'a> {
    threads: &'a [Thread],
    chains: &'a mut Chains,
    causes: Causes,
    /// the threads from the first wait to the one that is looked at.
    waiting: Vec<usize>,
    room: &'a mut Room,
}

/// What following the waits of all threads may take.
pub struct Room {
    /// pieces and samples that there may be yet.
    pub records: usize,
    /// those that may be looked at yet, which counts the ones of threads
    /// that had too many. many threads can wait for one busy thread.
    pub steps: usize,
}

impl Room {
    fn take(&mut self) -> Option<()> {
        self.steps = self.steps.checked_sub(1)?;
        self.records = self.records.checked_sub(1)?;
        Some(())
    }
}

/// What the time of a thread went to, or `None` where no wait of it was
/// ended by another thread, or where it takes more than `room`.
pub fn follow(
    threads: &[Thread],
    at: usize,
    chains: &mut Chains,
    room: &mut Room,
) -> Option<Causes> {
    let records = room.records;
    let stretches = &threads[at].stretches;
    if !stretches
        .iter()
        .any(|stretch| stretch.doing == Doing::Blocked && stretch.by.is_some())
    {
        return None;
    }
    let mut walk = Walk {
        threads,
        chains,
        causes: Causes::default(),
        waiting: Vec::new(),
        room,
    };
    let (from, to) = (stretches.first()?.from, stretches.last()?.to);
    if walk.thread(at, from..to, 0, None).is_none() {
        // what it took is free for a thread that needs less.
        walk.room.records = records;
        return None;
    }
    Some(walk.causes)
}

impl Walk<'_> {
    /// Covers `time` with what the thread `at` did. `wait` is what the
    /// thread that waits for it is in, for the time where nothing is known
    /// of this one.
    fn thread(
        &mut self,
        at: usize,
        time: std::ops::Range<u64>,
        chain: ChainId,
        wait: Option<Piece>,
    ) -> Option<()> {
        self.waiting.push(at);
        let stretches = &self.threads[at].stretches;
        let first = stretches.partition_point(|stretch| stretch.to <= time.start);
        let mut done = time.start;
        for (i, stretch) in stretches.iter().enumerate().skip(first) {
            if stretch.from >= time.end {
                break;
            }
            let (from, to) = (stretch.from.max(time.start), stretch.to.min(time.end));
            // before it began, the thread that started it is the reason.
            let starter = stretch
                .by
                .filter(|_| i == 0 && stretch.doing != Doing::Blocked);
            self.unknown(done..from, starter, chain, wait)?;
            done = to;
            let by = stretch
                .by
                .filter(|&by| stretch.doing == Doing::Blocked && self.may_follow(by));
            let piece = Piece {
                from,
                to,
                doing: Some(stretch.doing),
                stack: stretch.stack,
                chain,
            };
            match by {
                Some(by) => {
                    let link = Link {
                        before: chain,
                        stack: stretch.stack,
                        by,
                        retried: stretch.retried,
                    };
                    let next = self.chains.number(link);
                    match by {
                        By::Thread(by) => self.thread(by, from..to, next, Some(piece))?,
                        By::Stranger(_) => self.piece(
                            at,
                            Piece {
                                doing: None,
                                stack: 0,
                                chain: next,
                                ..piece
                            },
                        )?,
                    }
                }
                None => self.piece(at, piece)?,
            }
        }
        self.unknown(done..time.end, None, chain, wait)?;
        self.waiting.pop();
        Some(())
    }

    /// Two threads that wait with a timeout can each wait for the other.
    fn may_follow(&self, by: By) -> bool {
        match by {
            By::Thread(by) => self.waiting.len() <= MAX_LINKS && !self.waiting.contains(&by),
            By::Stranger(_) => true,
        }
    }

    /// Covers time of which the thread that is waited for has no record.
    fn unknown(
        &mut self,
        time: std::ops::Range<u64>,
        starter: Option<By>,
        chain: ChainId,
        wait: Option<Piece>,
    ) -> Option<()> {
        let Some(wait) = wait.filter(|_| time.start < time.end) else {
            return Some(());
        };
        if let Some(by @ By::Thread(starter)) = starter.filter(|&by| self.may_follow(by)) {
            let link = Link {
                before: chain,
                stack: 0,
                by,
                retried: false,
            };
            let next = self.chains.number(link);
            return self.thread(starter, time, next, Some(wait));
        }
        self.room.take()?;
        self.causes.pieces.push(Piece {
            from: time.start,
            to: time.end,
            ..wait
        });
        Some(())
    }

    fn piece(&mut self, at: usize, piece: Piece) -> Option<()> {
        self.room.take()?;
        self.causes.pieces.push(piece);
        if piece.doing == Some(Doing::Running) {
            let samples = &self.threads[at].samples;
            let first = samples.partition_point(|&(time, _)| time < piece.from);
            for &(time, stack) in &samples[first..] {
                if time >= piece.to {
                    break;
                }
                self.room.take()?;
                self.causes.samples.push((time, stack, piece.chain));
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Kind, State};
    use crate::timeline::Timeline;
    use crate::timeline::tests::event;

    const BLOCKED: Kind = Kind::Out(State::Blocked);

    fn room(records: usize) -> Room {
        Room {
            records,
            steps: 1000,
        }
    }

    /// from, to, and the stacks of the waits that lead to it.
    type Row = (u64, u64, Doing, Vec<u32>);

    /// the pieces of the first thread, with the stacks of the waits that
    /// lead to each, the first wait first.
    fn causes(timeline: &mut Timeline, now: u64) -> Option<Vec<Row>> {
        timeline.finish(now, |_, _| true);
        timeline.join_retries(|_| true);
        let mut chains = Chains::default();
        let causes = follow(&timeline.threads, 0, &mut chains, &mut room(1000))?;
        let mut at = causes.pieces[0].from;
        let mut rows = Vec::new();
        for piece in &causes.pieces {
            assert_eq!(piece.from, at, "the pieces cover the time without a hole");
            at = piece.to;
            let mut stacks = vec![piece.stack];
            let mut chain = piece.chain;
            while let Some(link) = chains.get(chain) {
                stacks.insert(0, link.stack);
                chain = link.before;
            }
            rows.push((piece.from, piece.to, piece.doing.unwrap(), stacks));
        }
        Some(rows)
    }

    #[test]
    fn a_wait_is_what_the_waker_did() {
        let mut timeline = Timeline::default();
        // 7 waits from 10 to 90 for 8, which waits from 20 to 60 for 9.
        timeline.add(&event(Kind::In(0), 7, 1, 1, 0), 0);
        timeline.add(&event(Kind::In(0), 8, 1, 5, 0), 0);
        timeline.add(&event(BLOCKED, 7, 2, 10, 1), 71);
        timeline.add(&event(BLOCKED, 8, 2, 20, 5), 81);
        timeline.add(&event(Kind::In(0), 9, 1, 30, 0), 0);
        timeline.add(&event(Kind::Sample, 9, 0, 40, 0), 91);
        timeline.add(&event(Kind::In(9), 8, 3, 65, 60), 0);
        timeline.add(&event(Kind::In(8), 7, 3, 92, 90), 0);
        let rows = causes(&mut timeline, 100).unwrap();
        assert_eq!(
            rows,
            [
                (1, 10, Doing::Running, vec![0]),
                (10, 20, Doing::Running, vec![71, 0]),
                // nothing is known of 9 before it ran.
                (20, 30, Doing::Blocked, vec![71, 81]),
                (30, 60, Doing::Running, vec![71, 81, 0]),
                (60, 65, Doing::Waiting, vec![71, 81]),
                (65, 90, Doing::Running, vec![71, 0]),
                (90, 92, Doing::Waiting, vec![71]),
                (92, 100, Doing::Running, vec![0]),
            ]
        );
        let mut chains = Chains::default();
        let causes = follow(&timeline.threads, 0, &mut chains, &mut room(1000)).unwrap();
        assert_eq!(causes.samples.len(), 1);
        assert_eq!(causes.samples[0].1, 91);
        let mut room = room(8);
        assert!(follow(&timeline.threads, 0, &mut chains, &mut room).is_none());
        assert_eq!((room.records, room.steps), (8, 991));
    }

    #[test]
    fn a_waker_can_have_ended_before_the_thread_runs() {
        let mut timeline = Timeline::default();
        timeline.add(&event(BLOCKED, 7, 2, 10, 2), 71);
        timeline.add(&event(Kind::In(0), 8, 1, 5, 0), 0);
        timeline.add(&event(Kind::Out(State::Dead), 8, 2, 21, 5), 0);
        timeline.add(&event(Kind::In(8), 7, 3, 25, 20), 0);
        let rows = causes(&mut timeline, 25).unwrap();
        assert_eq!(
            rows,
            [
                (2, 10, Doing::Running, vec![0]),
                (10, 20, Doing::Running, vec![71, 0]),
                (20, 25, Doing::Waiting, vec![71]),
            ]
        );
    }

    #[test]
    fn a_wait_that_is_retried_has_one_cause() {
        let mut timeline = Timeline::default();
        timeline.add(&event(BLOCKED, 7, 2, 10, 2), 71);
        timeline.add(&event(Kind::In(0), 8, 1, 5, 0), 0);
        // a timeout at 50, and at 90 another thing than before.
        timeline.add(&event(Kind::In(0), 7, 3, 50, 50), 0);
        timeline.add(&event(BLOCKED, 7, 4, 51, 50), 71);
        timeline.add(&event(Kind::In(8), 7, 5, 80, 80), 0);
        timeline.add(&event(BLOCKED, 7, 6, 90, 80), 72);
        timeline.add(&event(Kind::In(0), 7, 7, 95, 95), 0);
        let rows = causes(&mut timeline, 95).unwrap();
        assert_eq!(
            rows,
            [
                (2, 10, Doing::Running, vec![0]),
                (10, 50, Doing::Running, vec![71, 0]),
                (50, 51, Doing::Running, vec![0]),
                (51, 80, Doing::Running, vec![71, 0]),
                (80, 90, Doing::Running, vec![0]),
                (90, 95, Doing::Blocked, vec![72]),
            ]
        );
    }

    #[test]
    fn threads_that_wait_for_each_other_end() {
        let mut timeline = Timeline::default();
        timeline.add(&event(BLOCKED, 7, 2, 10, 2), 71);
        timeline.add(&event(Kind::In(0), 8, 1, 1, 0), 0);
        timeline.add(&event(BLOCKED, 8, 2, 11, 1), 81);
        // each wakes the other, after a timeout of its own.
        timeline.add(&event(Kind::In(0), 7, 3, 20, 20), 0);
        timeline.add(&event(Kind::In(7), 8, 3, 22, 22), 0);
        timeline.add(&event(BLOCKED, 7, 4, 25, 20), 71);
        timeline.add(&event(Kind::In(8), 7, 5, 30, 30), 0);
        let rows = causes(&mut timeline, 31).unwrap();
        assert_eq!(rows.first().unwrap().0, 2);
        assert_eq!(rows.last().unwrap().1, 31);
    }

    #[test]
    fn a_thread_that_no_other_woke_has_no_causes() {
        let mut timeline = Timeline::default();
        timeline.add(&event(BLOCKED, 7, 2, 10, 2), 71);
        timeline.add(&event(Kind::In(0), 7, 3, 20, 20), 0);
        assert!(causes(&mut timeline, 30).is_none());
    }
}
