//! Work that takes longer than a frame, done on a thread of its own:
//! the newest request is what gets computed, and what a frame reads is
//! the last result that was handed over.
//!
//! A viewer asks while the user drags and reads on every frame, and
//! neither may wait. So nothing here blocks the asking side for longer
//! than it takes to move a pointer, and three results rotate: one that
//! frames read, one that the worker writes, and one on its way from
//! the worker to the frames or back. After the first few requests no
//! result is allocated again.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// What a worker computes.
pub trait Job: Send + 'static {
    type Request: Send + 'static;
    /// A result. `Default` is what frames read before the first one.
    type Output: Default + Send + 'static;
    type Error: Send + 'static;

    /// Compute `request` into `output`, which holds an earlier result
    /// whose allocations are there to use again. `stopped` is to be
    /// asked every millisecond or so of work: when it says so, nobody
    /// wants this result, and `Ok(false)` gives the worker back. After
    /// `Ok(false)` or an error `output` may hold anything: it is not
    /// handed over.
    ///
    /// # Errors
    ///
    /// When the request cannot be computed. The error is handed over
    /// in place of a result.
    fn run(
        &mut self,
        request: &Self::Request,
        output: &mut Self::Output,
        stopped: &dyn Fn() -> bool,
    ) -> Result<bool, Self::Error>;
}

/// A result or why there is none, with the number of its request.
type Outcome<J> = (u64, Result<Box<<J as Job>::Output>, <J as Job>::Error>);

struct Slot<J: Job> {
    /// the request to compute next, with its number.
    waiting: Option<(u64, J::Request)>,
    /// the newest outcome that the asking side has not taken.
    done: Option<Outcome<J>>,
    /// a result that the asking side is done with, for the worker to
    /// write the next one into.
    spare: Option<Box<J::Output>>,
    quit: bool,
}

struct Shared<J: Job> {
    slot: Mutex<Slot<J>>,
    more: Condvar,
    /// requests with a number below this one are not wanted any more.
    /// Written with the lock held, read by the job without it.
    unwanted_below: AtomicU64,
}

impl<J: Job> Shared<J> {
    /// The lock is held to move pointers and nothing else, so a
    /// thread that panicked did not leave the slot half written.
    fn slot(&self) -> MutexGuard<'_, Slot<J>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A worker thread and the last result that it handed over.
pub struct Latest<J: Job> {
    shared: Arc<Shared<J>>,
    thread: Option<JoinHandle<()>>,
    front: Box<J::Output>,
    /// the number of the newest request.
    asked: u64,
    /// the number of the request whose outcome was taken last.
    answered: u64,
}

impl<J: Job> Latest<J> {
    /// Start the worker. `wake` is called on its thread after every
    /// outcome is ready to take, a failure included, and at no other
    /// time: it is what asks a viewer for a frame.
    ///
    /// # Errors
    ///
    /// When the thread cannot be started.
    pub fn start(job: J, wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot {
                waiting: None,
                done: None,
                spare: None,
                quit: false,
            }),
            more: Condvar::new(),
            unwanted_below: AtomicU64::new(0),
        });
        let thread = std::thread::Builder::new()
            .name("evp-latest".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || work(job, &shared, &*wake)
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
            front: Box::default(),
            asked: 0,
            answered: 0,
        })
    }

    /// Ask for `request`, in place of one that still waits. What the
    /// worker is computing is finished first and handed over: while a
    /// user drags, results keep coming, each for the newest request
    /// when its work began.
    pub fn ask(&mut self, request: J::Request) {
        self.send(request, false);
    }

    /// Ask for `request` and give up what the worker is computing:
    /// for a change that makes the result on its way worthless, such
    /// as another filter.
    pub fn replace(&mut self, request: J::Request) {
        self.send(request, true);
    }

    fn send(&mut self, request: J::Request, stop: bool) {
        self.asked += 1;
        let replaced = {
            let mut slot = self.shared.slot();
            if stop {
                self.shared
                    .unwanted_below
                    .store(self.asked, Ordering::Relaxed);
            }
            slot.waiting.replace((self.asked, request))
        };
        self.shared.more.notify_one();
        // freed after the lock is.
        drop(replaced);
    }

    /// Take the newest outcome, if one came since the last call. With
    /// `Ok`, [`Latest::current`] is the new result. With an error it
    /// is what it was: a request that cannot be computed leaves the
    /// picture alone.
    pub fn update(&mut self) -> Option<Result<(), J::Error>> {
        let mut slot = self.shared.slot();
        let (number, outcome) = slot.done.take()?;
        self.answered = number;
        Some(outcome.map(|mut result| {
            std::mem::swap(&mut self.front, &mut result);
            slot.spare = Some(result);
        }))
    }

    /// The result taken last, or the default before the first.
    pub fn current(&self) -> &J::Output {
        &self.front
    }

    /// Whether an answer to the newest request is still owed: what
    /// frames draw is then older than what was asked.
    pub fn busy(&self) -> bool {
        self.asked != self.answered
    }

    /// Whether the worker is gone, which only a job that panicked
    /// brings about. No answer comes after that.
    pub fn lost(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl<J: Job> Drop for Latest<J> {
    fn drop(&mut self) {
        {
            let mut slot = self.shared.slot();
            slot.quit = true;
            self.shared
                .unwanted_below
                .store(u64::MAX, Ordering::Relaxed);
        }
        self.shared.more.notify_one();
        if let Some(thread) = self.thread.take() {
            // a job that panicked has said so on standard error.
            let _ = thread.join();
        }
    }
}

fn work<J: Job>(mut job: J, shared: &Shared<J>, wake: &(dyn Fn() + Send + Sync)) {
    let mut scratch: Box<J::Output> = Box::default();
    loop {
        let (number, request) = {
            let mut slot = shared.slot();
            loop {
                if slot.quit {
                    return;
                }
                if let Some(next) = slot.waiting.take() {
                    break next;
                }
                slot = shared
                    .more
                    .wait(slot)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let stopped = || shared.unwanted_below.load(Ordering::Relaxed) > number;
        let outcome = match job.run(&request, &mut scratch, &stopped) {
            Ok(true) => Ok(()),
            Ok(false) => continue,
            Err(error) => Err(error),
        };
        {
            let mut slot = shared.slot();
            // an outcome that was not taken gives way to this one. of
            // three results one is with the frames and one is here, so
            // the third is in `done` or in `spare`, never in both.
            let untaken = slot.done.take().and_then(|(_, outcome)| outcome.ok());
            match outcome {
                Ok(()) => {
                    let next = untaken.or_else(|| slot.spare.take()).unwrap_or_default();
                    let result = std::mem::replace(&mut scratch, next);
                    slot.done = Some((number, Ok(result)));
                }
                Err(error) => {
                    if untaken.is_some() {
                        slot.spare = untaken;
                    }
                    slot.done = Some((number, Err(error)));
                }
            }
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    /// What a test tells the job to do with the request that it began.
    enum Go {
        Finish,
        Fail,
        UntilStopped,
        Panic,
    }

    /// A result that knows which of the results it is: the job numbers
    /// each one that it has not seen before.
    #[derive(Default)]
    struct Numbered {
        buffer: u32,
        value: u32,
    }

    /// A job that says which request it began and then does as told,
    /// so that a test decides every interleaving and waits for nothing
    /// but a channel.
    struct Gated {
        began: Sender<u32>,
        go: Receiver<Go>,
        buffers: u32,
    }

    impl Job for Gated {
        type Request = u32;
        type Output = Numbered;
        type Error = String;

        fn run(
            &mut self,
            request: &u32,
            output: &mut Numbered,
            stopped: &dyn Fn() -> bool,
        ) -> Result<bool, String> {
            self.began.send(*request).unwrap();
            match self.go.recv().unwrap() {
                Go::Finish if stopped() => Ok(false),
                Go::Finish => {
                    if output.buffer == 0 {
                        self.buffers += 1;
                        output.buffer = self.buffers;
                    }
                    output.value = *request;
                    Ok(true)
                }
                Go::Fail => Err(format!("no {request}")),
                Go::UntilStopped => {
                    while !stopped() {
                        std::thread::yield_now();
                    }
                    Ok(false)
                }
                Go::Panic => panic!("the job of a test panics"),
            }
        }
    }

    struct Bench {
        latest: Latest<Gated>,
        began: Receiver<u32>,
        go: Sender<Go>,
        wakes: Receiver<()>,
    }

    fn bench() -> Bench {
        let (began_tx, began) = channel();
        let (go, go_rx) = channel();
        let (signal, wakes) = channel();
        let job = Gated {
            began: began_tx,
            go: go_rx,
            buffers: 0,
        };
        let wake = Arc::new(move || signal.send(()).unwrap());
        Bench {
            latest: Latest::start(job, wake).unwrap(),
            began,
            go,
            wakes,
        }
    }

    impl Bench {
        /// Let the request that runs finish, and take its result.
        fn finish(&mut self) -> u32 {
            self.go.send(Go::Finish).unwrap();
            self.wakes.recv().unwrap();
            assert!(matches!(self.latest.update(), Some(Ok(()))));
            self.latest.current().value
        }
    }

    #[test]
    fn the_newest_request_that_waits_is_computed_after_the_one_that_runs() {
        let mut b = bench();
        assert!(!b.latest.busy());
        assert_eq!(b.latest.current().value, 0);
        assert!(b.latest.update().is_none());
        b.latest.ask(1);
        assert_eq!(b.began.recv().unwrap(), 1);
        // 2 waits and gives way to 3. neither stops 1.
        b.latest.ask(2);
        b.latest.ask(3);
        assert!(b.latest.busy());
        assert_eq!(b.finish(), 1);
        assert!(b.latest.busy());
        assert_eq!(b.began.recv().unwrap(), 3);
        assert_eq!(b.finish(), 3);
        assert!(!b.latest.busy());
        assert!(b.latest.update().is_none());
        drop(b.latest);
        // a wake for each result, and none besides.
        assert_eq!(b.wakes.try_iter().count(), 0);
        assert_eq!(b.began.try_iter().count(), 0);
    }

    #[test]
    fn replace_gives_up_the_request_that_runs() {
        let mut b = bench();
        b.latest.ask(1);
        assert_eq!(b.began.recv().unwrap(), 1);
        b.go.send(Go::UntilStopped).unwrap();
        b.latest.replace(2);
        // 2 begins, so 1 was given up.
        assert_eq!(b.began.recv().unwrap(), 2);
        // and a request that comes later is not stopped by it.
        b.latest.ask(3);
        assert_eq!(b.finish(), 2);
        assert_eq!(b.began.recv().unwrap(), 3);
        assert_eq!(b.finish(), 3);
        assert!(!b.latest.busy());
        drop(b.latest);
        assert_eq!(b.wakes.try_iter().count(), 0);
    }

    #[test]
    fn a_request_taken_just_before_it_is_replaced_is_not_lost() {
        // the worker holds 1 when 2 replaces it, and 2 is taken while
        // the stop of 1 is on its way: 2 is still computed.
        for _ in 0..200 {
            let mut b = bench();
            b.latest.ask(1);
            b.latest.replace(2);
            let first = b.began.recv().unwrap();
            if first == 1 {
                b.go.send(Go::Finish).unwrap();
                assert_eq!(b.began.recv().unwrap(), 2);
            }
            assert_eq!(b.finish(), 2);
            assert!(!b.latest.busy());
        }
    }

    #[test]
    fn a_failure_is_handed_over_and_leaves_the_result() {
        let mut b = bench();
        b.latest.ask(1);
        assert_eq!(b.began.recv().unwrap(), 1);
        assert_eq!(b.finish(), 1);
        b.latest.ask(2);
        assert_eq!(b.began.recv().unwrap(), 2);
        b.go.send(Go::Fail).unwrap();
        b.wakes.recv().unwrap();
        assert_eq!(b.latest.update(), Some(Err("no 2".to_owned())));
        assert_eq!(b.latest.current().value, 1);
        assert!(!b.latest.busy());
        // a result that was not taken gives way to a failure, and a
        // failure to a result.
        b.latest.ask(3);
        assert_eq!(b.began.recv().unwrap(), 3);
        b.go.send(Go::Finish).unwrap();
        b.wakes.recv().unwrap();
        b.latest.ask(4);
        assert_eq!(b.began.recv().unwrap(), 4);
        b.go.send(Go::Fail).unwrap();
        b.wakes.recv().unwrap();
        assert_eq!(b.latest.update(), Some(Err("no 4".to_owned())));
        assert_eq!(b.latest.current().value, 1);
        b.latest.ask(5);
        assert_eq!(b.began.recv().unwrap(), 5);
        assert_eq!(b.finish(), 5);
    }

    #[test]
    fn three_results_are_all_that_is_ever_made() {
        let mut b = bench();
        let mut seen = std::collections::BTreeSet::new();
        for request in 1..=40 {
            b.latest.ask(request);
            assert_eq!(b.began.recv().unwrap(), request);
            b.go.send(Go::Finish).unwrap();
            b.wakes.recv().unwrap();
            // some results are taken and some give way untaken.
            if request % 3 != 0 {
                assert!(matches!(b.latest.update(), Some(Ok(()))));
                assert_eq!(b.latest.current().value, request);
                seen.insert(b.latest.current().buffer);
            }
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn dropping_it_stops_the_worker_wherever_it_is() {
        // idle.
        drop(bench().latest);
        // at work, with a request that waits.
        let mut b = bench();
        b.latest.ask(1);
        assert_eq!(b.began.recv().unwrap(), 1);
        b.go.send(Go::UntilStopped).unwrap();
        b.latest.ask(2);
        drop(b.latest);
        assert_eq!(b.began.try_iter().count(), 0);
        assert_eq!(b.wakes.try_iter().count(), 0);
    }

    #[test]
    fn a_job_that_panics_is_a_worker_that_is_lost() {
        let mut b = bench();
        assert!(!b.latest.lost());
        b.latest.ask(1);
        assert_eq!(b.began.recv().unwrap(), 1);
        b.go.send(Go::Panic).unwrap();
        // the thread ends: its side of the channel goes.
        assert!(b.began.recv().is_err());
        while !b.latest.lost() {
            std::thread::yield_now();
        }
        // asking and reading still work, and nothing comes.
        b.latest.ask(2);
        assert!(b.latest.update().is_none());
        assert!(b.latest.busy());
        assert_eq!(b.latest.current().value, 0);
    }
}
