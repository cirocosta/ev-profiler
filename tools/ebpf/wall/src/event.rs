//! What the kernel side sends, `struct event` of `wall.bpf.c`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Runnable,
    Blocked,
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// left the CPU. `since` is when it had entered it, or 0.
    Out(State),
    /// entered a CPU. `since` is when it became runnable, or 0, and this
    /// is the thread that made it so, or 0.
    In(u32),
    Sample,
    /// runs another program. the thread had this id before, or 0 where
    /// it is the same.
    Exec(u32),
    /// entered the function of a span, and returned from it. `since` is
    /// where the stack of the caller ends, and `seq` counts both.
    Begin(u32),
    End(u32),
    /// the address space of the process has another file in it.
    Map,
    /// the process is recorded from here on, as another woke it.
    Follow,
}

#[derive(Debug)]
pub struct Event<'a> {
    pub kind: Kind,
    pub tgid: u32,
    pub tid: u32,
    pub seq: u32,
    pub time: u64,
    pub since: u64,
    pub comm: [u8; 16],
    /// the stack, the innermost first, and how many of it are in the
    /// kernel. or the name of a waker that is not recorded.
    pub stack: &'a [u64],
    pub kernel: usize,
}

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_ne_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_ne_bytes)
    }
}

impl<'a> Event<'a> {
    /// The name of the thread that ended a wait, if it is not recorded.
    pub fn stranger(&self) -> Option<[u8; 16]> {
        let [a, b] = *self.stack else { return None };
        let name = (u128::from(b.to_le()) << 64 | u128::from(a.to_le())).to_le_bytes();
        matches!(self.kind, Kind::In(_)).then_some(name)
    }

    /// Reads one event. `stack` is room for its addresses, which is used
    /// again for the next one.
    pub fn read(bytes: &[u8], stack: &'a mut Vec<u64>) -> Option<Self> {
        let mut bytes = Bytes(bytes);
        let (kind, tgid, tid, seq) = (bytes.u32()?, bytes.u32()?, bytes.u32()?, bytes.u32()?);
        let (time, since) = (bytes.u64()?, bytes.u64()?);
        let (state, kernel, user, waker) = (bytes.u32()?, bytes.u32()?, bytes.u32()?, bytes.u32()?);
        let comm = bytes.take()?;
        let kind = match (kind, state) {
            (1, 0) => Kind::Out(State::Runnable),
            (1, 1) => Kind::Out(State::Blocked),
            (1, 2) => Kind::Out(State::Dead),
            (2, _) => Kind::In(waker),
            (3, _) => Kind::Sample,
            (4, _) => Kind::Exec(waker),
            (5, span) => Kind::Begin(span),
            (6, span) => Kind::End(span),
            (7, _) => Kind::Map,
            (8, _) => Kind::Follow,
            _ => return None,
        };
        let (addresses, _) = bytes.0.as_chunks();
        let (kernel, user) = (kernel as usize / 8, user as usize / 8);
        let addresses = addresses.get(..kernel + user)?;
        stack.clear();
        stack.extend(addresses.iter().map(|&address| u64::from_ne_bytes(address)));
        Some(Self {
            kind,
            tgid,
            tid,
            seq,
            time,
            since,
            comm,
            stack,
            kernel,
        })
    }
}
