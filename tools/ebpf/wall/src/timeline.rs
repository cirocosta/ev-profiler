//! Puts the events of a thread together into what it did at every instant.

use crate::event::{Event, Kind, State};
use std::collections::HashMap;

/// A stack, as the symbolizer numbers them. 0 has no frames.
pub type StackId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Doing {
    Running,
    /// waits for something to happen.
    Blocked,
    /// has what it waited for, or was preempted, and waits for a CPU.
    Waiting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stretch {
    pub from: u64,
    pub to: u64,
    pub doing: Doing,
    pub stack: StackId,
    /// the place of the thread that ended this, or that started a thread.
    pub by: Option<usize>,
    /// a timeout ended this, and the thread waited again in the same
    /// place. `by` ended the last of these waits.
    pub retried: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: u64,
    pub to: u64,
    pub name: u32,
}

#[derive(Debug)]
pub struct Thread {
    pub tgid: u32,
    pub tid: u32,
    pub comm: [u8; 16],
    pub stretches: Vec<Stretch>,
    pub samples: Vec<(u64, StackId)>,
    pub spans: Vec<Span>,
    open: Open,
    begun: Vec<(u32, u64)>,
    seq: Option<u32>,
}

#[derive(Debug)]
enum Open {
    /// nothing is known of the time before the next event.
    Unknown,
    Running(u64),
    Out(u64, State, StackId),
}

#[derive(Default)]
pub struct Timeline {
    pub threads: Vec<Thread>,
    /// the last thread that had an id. it can have ended: a thread that
    /// it woke may not run until later.
    latest: HashMap<u32, usize>,
    /// how many stretches have an unknown length, for events that were lost.
    pub gaps: u64,
    /// calls of a span function that were not seen from begin to end.
    pub halves: u64,
    pub records: usize,
}

impl Timeline {
    fn thread(&mut self, event: &Event) -> usize {
        if let Some(&at) = self.latest.get(&event.tid)
            && !matches!(self.threads[at].open, Open::Out(_, State::Dead, _))
        {
            return at;
        }
        self.threads.push(Thread {
            tgid: event.tgid,
            tid: event.tid,
            comm: event.comm,
            stretches: Vec::new(),
            samples: Vec::new(),
            spans: Vec::new(),
            open: Open::Unknown,
            begun: Vec::new(),
            seq: None,
        });
        let at = self.threads.len() - 1;
        self.latest.insert(event.tid, at);
        at
    }

    pub fn add(&mut self, event: &Event, stack: StackId) {
        let by = match event.kind {
            Kind::In(waker) => self.latest.get(&waker).copied(),
            _ => None,
        };
        let at = self.thread(event);
        let thread = &mut self.threads[at];
        // a program or a thread names itself after it began.
        thread.comm = event.comm;
        if matches!(event.kind, Kind::Out(_) | Kind::In(_)) {
            if thread
                .seq
                .is_some_and(|seq| seq.wrapping_add(1) != event.seq)
            {
                thread.open = Open::Unknown;
                self.gaps += 1;
            }
            thread.seq = Some(event.seq);
        }
        let before = thread.stretches.len();
        match event.kind {
            Kind::Out(state) => {
                // the kernel side keeps when it entered, so that this is
                // known even where the event that said it was lost.
                if event.since != 0 {
                    thread.stretch(event.since, event.time, Doing::Running, 0, None);
                }
                thread.open = Open::Out(event.time, state, stack);
            }
            Kind::In(_) => {
                match thread.open {
                    Open::Out(out, State::Runnable, stack) => {
                        thread.stretch(out, event.time, Doing::Waiting, stack, None);
                    }
                    Open::Out(out, _, stack) => {
                        // without a wakeup that was seen, all of it is
                        // the wait for what blocked it.
                        let woken = match event.since {
                            0 => event.time,
                            since => since.clamp(out, event.time),
                        };
                        thread.stretch(out, woken, Doing::Blocked, stack, by);
                        thread.stretch(woken, event.time, Doing::Waiting, stack, None);
                    }
                    // a new thread waits for its first CPU.
                    Open::Unknown if event.seq == 1 && event.since != 0 => {
                        thread.stretch(event.since, event.time, Doing::Waiting, 0, by);
                    }
                    Open::Unknown | Open::Running(_) => {}
                }
                thread.open = Open::Running(event.time);
            }
            Kind::Sample => {
                thread.samples.push((event.time, stack));
                self.records += 1;
            }
            Kind::Exec => {
                self.halves += thread.begun.len() as u64;
                thread.begun.clear();
            }
            Kind::Begin(name) => thread.begun.push((name, event.time)),
            Kind::End(name) => {
                match thread.begun.iter().rposition(|&(begun, _)| begun == name) {
                    Some(place) => {
                        // what is above it ended without returning, as
                        // in a panic or a longjmp.
                        self.halves += (thread.begun.len() - place - 1) as u64;
                        let (_, from) = thread.begun[place];
                        thread.begun.truncate(place);
                        thread.spans.push(Span {
                            from,
                            to: event.time,
                            name,
                        });
                        self.records += 1;
                    }
                    None => self.halves += 1,
                }
            }
        }
        self.records += self.threads[at].stretches.len() - before;
    }

    /// Ends what is still open at the end of the recording.
    pub fn finish(&mut self, now: u64) {
        for thread in &mut self.threads {
            match thread.open {
                Open::Running(from) => thread.stretch(from, now, Doing::Running, 0, None),
                Open::Out(from, State::Blocked, stack) => {
                    thread.stretch(from, now, Doing::Blocked, stack, None);
                }
                Open::Out(from, State::Runnable, stack) => {
                    thread.stretch(from, now, Doing::Waiting, stack, None);
                }
                Open::Out(_, State::Dead, _) | Open::Unknown => {}
            }
            self.halves += thread.begun.len() as u64;
        }
        for thread in &mut self.threads {
            // calls end from the inside out. a reader wants them by start.
            thread
                .spans
                .sort_by_key(|span| (span.from, u64::MAX - span.to));
            thread.join_retries();
        }
    }
}

impl Thread {
    /// A wait with a timeout is often repeated until what it is for
    /// happens. All of the waits are for what the last of them got.
    fn join_retries(&mut self) {
        let mut next: Option<(StackId, Option<usize>)> = None;
        for stretch in self.stretches.iter_mut().rev() {
            if stretch.doing != Doing::Blocked {
                continue;
            }
            if let (None, Some((stack, Some(by)))) = (stretch.by, next)
                && stack == stretch.stack
            {
                stretch.by = Some(by);
                stretch.retried = true;
            }
            next = Some((stretch.stack, stretch.by));
        }
    }

    fn stretch(&mut self, from: u64, to: u64, doing: Doing, stack: StackId, by: Option<usize>) {
        if from < to {
            self.stretches.push(Stretch {
                from,
                to,
                doing,
                stack,
                by,
                retried: false,
            });
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// what one thread of a made up recording did.
    pub fn event(kind: Kind, tid: u32, seq: u32, time: u64, since: u64) -> Event {
        Event {
            kind,
            tgid: 1,
            tid,
            seq,
            time,
            since,
            comm: *b"thread\0\0\0\0\0\0\0\0\0\0",
            kernel: Vec::new(),
            user: Vec::new(),
        }
    }

    fn seen(timeline: &Timeline, at: usize) -> Vec<(u64, u64, Doing, StackId)> {
        let stretches = &timeline.threads[at].stretches;
        stretches
            .iter()
            .map(|s| (s.from, s.to, s.doing, s.stack))
            .collect()
    }

    #[test]
    fn a_wait_has_a_blocked_and_a_waiting_part() {
        let mut timeline = Timeline::default();
        timeline.add(&event(Kind::In(0), 7, 1, 10, 4), 0);
        timeline.add(&event(Kind::Out(State::Blocked), 7, 2, 30, 10), 5);
        timeline.add(&event(Kind::In(0), 7, 3, 70, 60), 0);
        timeline.add(&event(Kind::Out(State::Runnable), 7, 4, 80, 70), 6);
        timeline.add(&event(Kind::In(0), 7, 5, 85, 80), 0);
        timeline.finish(100);
        assert_eq!(
            seen(&timeline, 0),
            [
                (4, 10, Doing::Waiting, 0),
                (10, 30, Doing::Running, 0),
                (30, 60, Doing::Blocked, 5),
                (60, 70, Doing::Waiting, 5),
                (70, 80, Doing::Running, 0),
                (80, 85, Doing::Waiting, 6),
                (85, 100, Doing::Running, 0),
            ]
        );
        assert_eq!(timeline.gaps, 0);
    }

    #[test]
    fn a_lost_event_leaves_a_gap_and_no_guess() {
        let mut timeline = Timeline::default();
        timeline.add(&event(Kind::Out(State::Blocked), 7, 2, 30, 10), 5);
        // the event that it entered, 3, was lost. it says so itself.
        timeline.add(&event(Kind::Out(State::Blocked), 7, 4, 90, 80), 5);
        // now the one that it left.
        timeline.add(&event(Kind::In(0), 7, 7, 200, 190), 0);
        timeline.finish(210);
        assert_eq!(
            seen(&timeline, 0),
            [
                (10, 30, Doing::Running, 0),
                (80, 90, Doing::Running, 0),
                (200, 210, Doing::Running, 0),
            ]
        );
        assert_eq!(timeline.gaps, 2);
    }

    #[test]
    fn an_id_that_is_used_again_is_another_thread() {
        let mut timeline = Timeline::default();
        timeline.add(&event(Kind::Out(State::Dead), 7, 2, 30, 10), 0);
        timeline.add(&event(Kind::In(0), 7, 1, 50, 40), 0);
        timeline.finish(60);
        assert_eq!(timeline.threads.len(), 2);
        assert_eq!(seen(&timeline, 0), [(10, 30, Doing::Running, 0)]);
        assert_eq!(timeline.gaps, 0);
    }

    #[test]
    fn a_call_that_does_not_return_is_left_out() {
        let mut timeline = Timeline::default();
        timeline.add(&event(Kind::Begin(0), 7, 0, 10, 0), 0);
        timeline.add(&event(Kind::Begin(1), 7, 0, 20, 0), 0);
        timeline.add(&event(Kind::Begin(0), 7, 0, 30, 0), 0);
        timeline.add(&event(Kind::End(0), 7, 0, 40, 0), 0);
        timeline.add(&event(Kind::End(0), 7, 0, 50, 0), 0);
        timeline.add(&event(Kind::End(0), 7, 0, 60, 0), 0);
        timeline.finish(70);
        let spans: Vec<_> = timeline.threads[0]
            .spans
            .iter()
            .map(|s| (s.from, s.to, s.name))
            .collect();
        assert_eq!(spans, [(10, 50, 0), (30, 40, 0)]);
        assert_eq!(timeline.halves, 2);
    }
}
