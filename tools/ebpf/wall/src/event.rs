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
}

#[derive(Debug)]
pub struct Event {
    pub kind: Kind,
    pub tgid: u32,
    pub tid: u32,
    pub seq: u32,
    pub time: u64,
    pub since: u64,
    pub comm: [u8; 16],
    /// both the innermost first. the first has the name of a waker that
    /// is not recorded.
    pub kernel: Vec<u64>,
    pub user: Vec<u64>,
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

impl Event {
    /// The name of the thread that ended a wait, if it is not recorded.
    pub fn stranger(&self) -> Option<[u8; 16]> {
        let [a, b] = *self.kernel else { return None };
        let name = (u128::from(b.to_le()) << 64 | u128::from(a.to_le())).to_le_bytes();
        matches!(self.kind, Kind::In(_)).then_some(name)
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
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
            _ => return None,
        };
        let mut addresses = |bytes_long: u32| -> Option<Vec<u64>> {
            (0..bytes_long / 8).map(|_| bytes.u64()).collect()
        };
        Some(Self {
            kind,
            tgid,
            tid,
            seq,
            time,
            since,
            comm,
            kernel: addresses(kernel)?,
            user: addresses(user)?,
        })
    }
}
