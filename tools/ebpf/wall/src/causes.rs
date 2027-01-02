//! Follows every wait to what ended it. While a thread is blocked, what
//! matters is what the thread that will wake it is doing, and if that one
//! is blocked too, the thread that will wake that one. The time of the
//! first thread is covered as before, and a wait has the reason for it
//! in place of itself.

use crate::timeline::{Doing, StackId, Thread};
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
    pub thread: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub from: u64,
    pub to: u64,
    pub doing: Doing,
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
    /// how many more pieces there may be.
    room: usize,
}

/// What the time of a thread went to, or `None` where no wait of it was
/// ended by a thread that was recorded, or where it takes more than `room`.
pub fn follow(threads: &[Thread], at: usize, chains: &mut Chains, room: usize) -> Option<Causes> {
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
        room,
    };
    let (from, to) = (stretches.first()?.from, stretches.last()?.to);
    walk.thread(at, from..to, 0, 0, None)?;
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
        links: usize,
        wait: Option<Piece>,
    ) -> Option<()> {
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
            self.unknown(done..from, starter, chain, links, wait)?;
            done = to;
            let by = stretch.by.filter(|&by| {
                let awaited = stretch.doing == Doing::Blocked && stretch.to <= time.end;
                awaited && by != at && links < MAX_LINKS
            });
            let piece = Piece {
                from,
                to,
                doing: stretch.doing,
                stack: stretch.stack,
                chain,
            };
            match by {
                Some(by) => {
                    let link = Link {
                        before: chain,
                        stack: stretch.stack,
                        thread: by,
                    };
                    let next = self.chains.number(link);
                    self.thread(by, from..to, next, links + 1, Some(piece))?;
                }
                None => self.piece(at, piece)?,
            }
        }
        self.unknown(done..time.end, None, chain, links, wait)
    }

    /// Covers time of which the thread that is waited for has no record.
    fn unknown(
        &mut self,
        time: std::ops::Range<u64>,
        starter: Option<usize>,
        chain: ChainId,
        links: usize,
        wait: Option<Piece>,
    ) -> Option<()> {
        let Some(wait) = wait.filter(|_| time.start < time.end) else {
            return Some(());
        };
        if let Some(starter) = starter.filter(|_| links < MAX_LINKS) {
            let link = Link {
                before: chain,
                stack: 0,
                thread: starter,
            };
            let next = self.chains.number(link);
            return self.thread(starter, time, next, links + 1, Some(wait));
        }
        self.room = self.room.checked_sub(1)?;
        self.causes.pieces.push(Piece {
            from: time.start,
            to: time.end,
            ..wait
        });
        Some(())
    }

    fn piece(&mut self, at: usize, piece: Piece) -> Option<()> {
        self.room = self.room.checked_sub(1)?;
        self.causes.pieces.push(piece);
        if piece.doing == Doing::Running {
            let samples = &self.threads[at].samples;
            let first = samples.partition_point(|&(time, _)| time < piece.from);
            for &(time, stack) in &samples[first..] {
                if time >= piece.to {
                    break;
                }
                self.room = self.room.checked_sub(1)?;
                self.causes.samples.push((time, stack, piece.chain));
            }
        }
        Some(())
    }
}
