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

/// A thread that did something to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum By {
    /// the place of its record.
    Thread(usize),
    /// the number of the name of one that is not recorded.
    Stranger(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stretch {
    pub from: u64,
    pub to: u64,
    pub doing: Doing,
    pub stack: StackId,
    /// what ended this, or started the thread.
    pub by: Option<By>,
    /// no thread ended this, but an interrupt: a timeout, or a device.
    pub alone: bool,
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
    begun: Vec<Call>,
    seq: Option<u32>,
    marks: Option<u32>,
}

/// A call of a span function that did not return yet.
#[derive(Debug)]
struct Call {
    name: u32,
    from: u64,
    /// where the stack of the caller ends. no other call that has not
    /// returned has the same.
    place: u64,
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
    /// names of threads that are not recorded.
    pub strangers: Vec<[u8; 16]>,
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
            marks: None,
        });
        let at = self.threads.len() - 1;
        self.latest.insert(event.tid, at);
        at
    }

    fn stranger(&mut self, mut name: [u8; 16]) -> By {
        // a worker of the kernel has its number and its last work after
        // this, which would make one name into hundreds.
        if let Some(slash) = name.iter().position(|&byte| byte == b'/')
            && name.starts_with(b"kworker")
        {
            name[slash..].fill(0);
        }
        let known = self.strangers.iter().position(|known| *known == name);
        By::Stranger(known.unwrap_or_else(|| {
            self.strangers.push(name);
            self.strangers.len() - 1
        }))
    }

    pub fn add(&mut self, event: &Event, stack: StackId) {
        let by = match event.kind {
            Kind::In(waker) => match event.stranger() {
                Some(name) => Some(self.stranger(name)),
                None => self.latest.get(&waker).copied().map(By::Thread),
            },
            _ => None,
        };
        if let Kind::Exec(old) = event.kind
            && old != 0
        {
            // all threads ended but this one, which has the id of the
            // first now.
            for tid in [old, event.tid] {
                if let Some(&at) = self.latest.get(&tid) {
                    self.halves += self.threads[at].end(event.time);
                }
            }
        }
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
        if matches!(event.kind, Kind::Begin(_) | Kind::End(_)) {
            if thread
                .marks
                .is_some_and(|marks| marks.wrapping_add(1) != event.seq)
            {
                // it is not known which of these returned.
                self.halves += thread.begun.len() as u64;
                thread.begun.clear();
            }
            thread.marks = Some(event.seq);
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
                        if let (Kind::In(0), true, Some(wait)) =
                            (event.kind, event.since != 0, thread.stretches.last_mut())
                        {
                            wait.alone = true;
                        }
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
            Kind::Exec(_) => {
                self.halves += thread.begun.len() as u64;
                thread.begun.clear();
                if thread.seq.is_none() {
                    thread.open = Open::Running(event.time);
                }
            }
            Kind::Map => {}
            Kind::Begin(name) => {
                // one that ended without returning, as in a panic or a
                // longjmp, was where this one is now.
                let same = |call: &Call| call.name == name && call.place == event.since;
                if let Some(place) = thread.begun.iter().position(same) {
                    self.halves += (thread.begun.len() - place) as u64;
                    thread.begun.truncate(place);
                }
                thread.begun.push(Call {
                    name,
                    from: event.time,
                    place: event.since,
                });
            }
            Kind::End(name) => {
                let same = |call: &Call| call.name == name && call.place == event.since;
                match thread.begun.iter().rposition(same) {
                    Some(place) => {
                        // what is above it ended without returning.
                        self.halves += (thread.begun.len() - place - 1) as u64;
                        let from = thread.begun[place].from;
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

    /// Ends the recording at `now`. What a thread did last goes on until
    /// then if its last event is known to be the last that it had, which
    /// `last` says of its id and the count of its events.
    pub fn finish(&mut self, now: u64, last: impl Fn(u32, u32) -> bool) {
        for thread in &mut self.threads {
            let open = !matches!(thread.open, Open::Out(_, State::Dead, _) | Open::Unknown);
            if open && !last(thread.tid, thread.seq.unwrap_or(0)) {
                thread.open = Open::Unknown;
                self.gaps += 1;
            }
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
            // events go on while the probes are taken away.
            thread.stretches.retain_mut(|stretch| {
                stretch.to = stretch.to.min(now);
                stretch.from < stretch.to
            });
            thread.samples.retain(|&(time, _)| time < now);
            thread.spans.retain(|span| span.to <= now);
        }
        for thread in &mut self.threads {
            // calls end from the inside out. a reader wants them by start.
            thread
                .spans
                .sort_by_key(|span| (span.from, u64::MAX - span.to));
        }
    }

    /// A wait for another thread that has a timeout is often repeated
    /// until what it is for happens. All of the waits are for what the
    /// last of them got. `other` says of a stack whether only a thread
    /// or a timeout can end a wait there.
    pub fn join_retries(&mut self, other: impl Fn(StackId) -> bool) {
        for thread in &mut self.threads {
            thread.join_retries(&other);
        }
    }
}

impl Thread {
    /// The thread is no more. Gives how many calls did not return.
    fn end(&mut self, now: u64) -> u64 {
        if let Open::Running(from) = self.open {
            self.stretch(from, now, Doing::Running, 0, None);
        }
        self.open = Open::Out(now, State::Dead, 0);
        let calls = self.begun.len() as u64;
        self.begun.clear();
        calls
    }

    fn join_retries(&mut self, other: impl Fn(StackId) -> bool) {
        let mut next: Option<(StackId, Option<By>)> = None;
        for stretch in self.stretches.iter_mut().rev() {
            if stretch.doing != Doing::Blocked {
                continue;
            }
            if let (true, Some((stack, Some(by)))) = (stretch.alone, next)
                && stack == stretch.stack
                && other(stack)
            {
                stretch.by = Some(by);
                stretch.retried = true;
            }
            next = Some((stretch.stack, stretch.by));
        }
    }

    fn stretch(&mut self, from: u64, to: u64, doing: Doing, stack: StackId, by: Option<By>) {
        if from < to {
            self.stretches.push(Stretch {
                from,
                to,
                doing,
                stack,
                by,
                alone: false,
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
        timeline.finish(100, |_, _| true);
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
        timeline.finish(210, |_, _| true);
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
        timeline.finish(60, |_, _| true);
        assert_eq!(timeline.threads.len(), 2);
        assert_eq!(seen(&timeline, 0), [(10, 30, Doing::Running, 0)]);
        assert_eq!(timeline.gaps, 0);
    }

    /// adds the marks of calls, each at ten times its place in `marks`,
    /// and gives the spans and how many calls are left out.
    fn spans(marks: &[(Kind, u32, u64)]) -> (Vec<(u64, u64, u32)>, u64) {
        let mut timeline = Timeline::default();
        for (i, &(kind, seq, place)) in marks.iter().enumerate() {
            timeline.add(&event(kind, 7, seq, 10 * (i as u64 + 1), place), 0);
        }
        timeline.finish(1000, |_, _| true);
        let spans = &timeline.threads[0].spans;
        let spans = spans.iter().map(|s| (s.from, s.to, s.name)).collect();
        (spans, timeline.halves)
    }

    #[test]
    fn a_call_ends_where_it_began() {
        use Kind::{Begin, End};
        // 1 does not return, and neither does the second call of 0.
        let calls = [
            (Begin(0), 1, 900),
            (Begin(1), 2, 800),
            (Begin(0), 3, 700),
            (Begin(0), 4, 600),
            (End(0), 5, 600),
            (End(0), 6, 900),
            (End(0), 7, 900),
        ];
        assert_eq!(spans(&calls), (vec![(10, 60, 0), (40, 50, 0)], 3));
        // a call in the place of another says that that one is over.
        let calls = [(Begin(0), 1, 900), (Begin(0), 2, 900), (End(0), 3, 900)];
        assert_eq!(spans(&calls), (vec![(20, 30, 0)], 1));
    }

    #[test]
    fn two_calls_are_not_one_where_marks_were_lost() {
        use Kind::{Begin, End};
        // the end of the first call and the begin of the second.
        let calls = [(Begin(0), 1, 900), (End(0), 4, 900)];
        assert_eq!(spans(&calls), (vec![], 2));
    }

    #[test]
    fn what_a_thread_did_last_is_known_only_from_its_last_event() {
        let mut timeline = Timeline::default();
        for tid in [7, 8] {
            timeline.add(&event(Kind::In(0), tid, 1, 10, 0), 0);
            timeline.add(&event(Kind::Out(State::Blocked), tid, 2, 30, 10), 5);
        }
        timeline.add(&event(Kind::In(0), 8, 3, 90, 80), 0);
        // the kernel counted a third event of 7. one of 8 is past the end.
        timeline.finish(70, |tid, seq| (tid, seq) != (7, 2));
        let ran = (10, 30, Doing::Running, 0);
        assert_eq!(seen(&timeline, 0), [ran]);
        assert_eq!(seen(&timeline, 1), [ran, (30, 70, Doing::Blocked, 5)]);
        assert_eq!(timeline.gaps, 1);
    }

    #[test]
    fn a_thread_that_runs_another_program_takes_the_first_id() {
        let mut timeline = Timeline::default();
        timeline.add(&event(Kind::In(0), 7, 1, 10, 0), 0);
        timeline.add(&event(Kind::Out(State::Blocked), 7, 2, 20, 10), 5);
        timeline.add(&event(Kind::In(0), 9, 1, 15, 0), 0);
        timeline.add(&event(Kind::Exec(9), 7, 0, 40, 0), 0);
        timeline.add(&event(Kind::Out(State::Blocked), 7, 1, 50, 40), 6);
        timeline.finish(60, |_, _| true);
        assert_eq!(seen(&timeline, 0), [(10, 20, Doing::Running, 0)]);
        assert_eq!(seen(&timeline, 1), [(15, 40, Doing::Running, 0)]);
        let blocked = (50, 60, Doing::Blocked, 6);
        assert_eq!(seen(&timeline, 2), [(40, 50, Doing::Running, 0), blocked]);
    }
}
