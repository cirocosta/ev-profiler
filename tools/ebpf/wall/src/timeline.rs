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
    /// the living thread that has an id.
    living: HashMap<u32, usize>,
    /// how many stretches have an unknown length, for events that were lost.
    pub gaps: u64,
    /// calls of a span function that were not seen from begin to end.
    pub halves: u64,
    pub records: usize,
}

impl Timeline {
    fn thread(&mut self, event: &Event) -> usize {
        *self.living.entry(event.tid).or_insert_with(|| {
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
            self.threads.len() - 1
        })
    }

    pub fn add(&mut self, event: &Event, stack: StackId) {
        let by = match event.kind {
            Kind::In(waker) => self.living.get(&waker).copied(),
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
                if state == State::Dead {
                    self.halves += thread.begun.len() as u64;
                    self.living.remove(&event.tid);
                }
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
        for &at in self.living.values() {
            let thread = &mut self.threads[at];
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
        }
    }
}

impl Thread {
    fn stretch(&mut self, from: u64, to: u64, doing: Doing, stack: StackId, by: Option<usize>) {
        if from < to {
            self.stretches.push(Stretch {
                from,
                to,
                doing,
                stack,
                by,
            });
        }
    }
}
