# See where the time goes with eBPF

A CPU profile says what a program does while it runs. It says nothing of
the time that the program waits, and that is often most of it. On Linux,
eBPF programs in the kernel can watch every switch between threads, and
what they see fits what `ev-profiler` already answers.

- [evp-wall](#record-wall-time) records what every thread of a program did
  at every instant, and what each wait was for, also where that is
  [another process](#a-request-through-several-processes).
- [slow-queries.md](slow-queries.md) finds out with it why some queries of
  PostgreSQL are slow.
- [bpftrace.md](bpftrace.md) has one-liners for other questions, such as
  who allocates, faults or writes. `ev-profiler` reads what they print.
- [self.md](self.md) has the probes that were useful on `ev-profiler`.
- [lima.yaml](#a-linux-machine) is a virtual machine to run it in from a Mac.

Nothing here is part of the default build. `ev-profiler` reads the files
on any system.

## Record wall time

`evp-wall` needs root, clang, libelf, and a kernel with type information
(`/sys/kernel/btf/vmlinux`), which distributions ship. It was tried on
Linux 7.0 on arm64, and on 7.0 and 6.8 on an emulated x86-64. Before 5.19
the kernel reports a switch in another way, and it does not load.

It runs as root and sees more than one program's speed, so it matters where
it is used. Record only programs that are yours to look into, on a machine
that you may do this on, such as a virtual machine of your own. Being root
is not that permission, least of all where others have programs running.
The file has names of processes, threads and functions, paths, ids and
addresses: treat it as private, and look at it before you share it. No
setting of the system has to be changed for a recording.

```sh
cargo build --locked --release --manifest-path tools/ebpf/wall/Cargo.toml
sudo tools/ebpf/wall/target/release/evp-wall -o wall.json -- ./program
ev-profiler summary wall.json
```

With sudo, the program runs as the user who called it, with the `PATH` that
sudo sets. Use `--pid PID` for a program that runs already, `--time-limit
5s` to stop early, and `-F` for another rate of CPU samples than 999 each
second. Processes that it starts while it is recorded are recorded too.

The file is a profile in the format of the Firefox Profiler, which loads it
too, for a time line of all threads. Spans are markers there.

A thread has up to four tracks:

| Track | One record is |
| --- | --- |
| `NAME wall` | a stretch of time, exact: `[on cpu]`, `[blocked]`, or `[waiting for a cpu]`, with the stack that the thread left the CPU from |
| `NAME cpu samples` | the stack at a tick of a clock while the thread was on a CPU, in the program or in the kernel |
| `NAME causes` | the same time as `wall`, with each wait replaced by what ended it |
| `NAME causes cpu samples` | the CPU samples of whichever thread the `causes` track is on a CPU in |

The stretches of `wall` have no holes between them, so their sum is the
time that the thread lived. The first frame says what it did, which
answers whether a program is busy or waits:

```
$ ev-profiler tree wall.json --depth 1
      total   total%        own  function
  722.97 ms  100.00%          -  (all)
  514.93 ms   71.22%          -    [blocked]
                                     (1 more, 514.93 ms)
  205.02 ms   28.36%  205.02 ms    [on cpu]
```

### Why a wait took so long

A blocked thread says where it waits. The reason is in another thread. The
recorder notes which thread ended each wait, and the `causes` track covers
the wait with what that thread did in the meantime. Where that one was
blocked as well, it goes on to the thread that it waited for.

[known.c](wall/tests/known.c) takes a lock that another thread holds while
it sleeps. The `wall` track has 104 ms in `take`, at a futex. The `causes`
track says what they are, here without some of the rows:

```
$ ev-profiler tree wall.json --track 3 --focus take
      total   total%       own  function
  103.58 ms  100.00%         -  (all)
  101.14 ms   97.65%         -    [blocked]
  101.14 ms   97.65%         -    > main  known known.c
  101.14 ms   97.65%         -    > request  known known.c
  101.14 ms   97.65%         -    > take  known known.c
  101.14 ms   97.65%         -    > pthread_mutex_lock  libc.so.6
  101.14 ms   97.65%         -    > futex_do_wait  [kernel]
  101.14 ms   97.65%         -    > [woken by holder]
   98.82 ms   95.41%         -      [blocked]
   98.82 ms   95.41%         -      > hold  known known.c
   98.82 ms   95.41%         -      > usleep  libc.so.6
   98.82 ms   95.41%  98.82 ms      > do_nanosleep  [kernel]
    1.73 ms    1.67%   1.73 ms      [on cpu]
```

Frames such as `[woken by NAME]` are between the stack of a wait and what
the other thread did. `[later woken by NAME]` follows a wait at a futex
that ended by a timeout and was taken up again with the same stack: what
ended the last one is taken as the cause of all. That is a conclusion, not
an observation.

A wait stays as it is where an interrupt ended it, as a timer or a disk
does. It is followed through eight threads at most.

### A request through several processes

The thread that ends a wait can be in another process, also where the two
talk over a pipe, a Unix socket or TCP on the same machine. With
`--follow`, a process is recorded from when a recorded one wakes it, or
from when it ends a wait of a recorded one. For a server that sleeps, that
is when the request reaches it. You do not have to know which processes
there are.

**This records programs that you did not name**, of any user, and all
that they do and start from then on, also for other people. Use it only on
a machine where everything that runs is yours, apart from other work. It
goes as far as the waits go:

- whoever reads what the program prints, as `grep` in a pipe or the server
  of an ssh session, with all that is done in that session. Write to a
  file or `/dev/null`;
- what a shell or `sudo` asks: the journal, D-Bus, the name service;
- all others that a shared server works for. Of a busy nginx it was each
  of its workers, its other client and 394 processes of PostgreSQL.

It says at the end how many it followed, and the first 20 by name. Keep a
recording short with `--time-limit`. To choose the processes yourself, give
a `--pid` for each instead, also together with a program to run. Processes
that a recorded one starts are recorded in either case.

It does not follow a wait for a lock or a page of the kernel, which
programs that have nothing to do with each other share, and never the
first process of the system.

The recorder knows who woke whom and when. It does not know what a request
is. Time of a server in the track of a client is what the thread that ended
the wait did meanwhile, and no proof that it did it for this client. To
say that about a service, send it one request at a time, or compare with
what it logs itself.

Here `curl` asks nginx, which asks a Python program, which asks PostgreSQL.
All are the packages of the distribution, and none of them knows of this:

```
$ sudo evp-wall -o web.json --follow -- curl -s -o /dev/null http://127.0.0.1:8080/
evp-wall: 8 threads, 58 stretches, 31 CPU samples, 0 spans. Read them with: ev-profiler summary web.json
evp-wall: it followed waits into nginx (173173), python3 (173181), postgres (173183), postgres (166311)

$ ev-profiler tree web.json --track 'prefix:curl / curl causes [' --min 5 \
    --skip '[kernel' --skip .so --skip function:0x --skip python3 \
    --skip function:ngx_ --skip postgres
      total   total%        own  function
   12.75 ms  100.00%          -  (all)
   10.36 ms   81.27%          -    [blocked]
   10.36 ms   81.27%          -    > [woken by nginx]
   10.28 ms   80.63%          -      [blocked]
   10.28 ms   80.63%          -      > _start  nginx
   10.28 ms   80.63%          -      > main  nginx
   10.28 ms   80.63%          -      > [woken by Thread-6016 (pr]
    9.59 ms   75.24%          -        [blocked]
    9.52 ms   74.69%          -          [woken by postgres]
    8.62 ms   67.61%    8.62 ms            [on cpu]
  876.25 us    6.87%          -            [blocked]
   ...
    2.37 ms   18.63%    2.37 ms    [on cpu]
```

It was the only request, so 75% of its time was PostgreSQL, most of it on a
CPU. Without `--skip postgres` the rows say where in PostgreSQL. The track
`curl causes cpu samples` has the functions that the request was on a CPU
in, whichever process they belong to.

Where a thread is not recorded, its name is all that is known, as in
`[woken by postgres, not recorded]`. That says which `--pid` to add, or to
use `--follow`. With that, the name is left where a process was first seen
as it ended a wait: what it did before is not known.

With several requests at once, the work of a server for another one is in
the track too. It is a reason for the wait, but not a part of the request.

### What one request did

`--span` records each call of a function as a span, with a name of your
choice. It can be given more than once.

```sh
sudo evp-wall -o wall.json --span request=./server:handle_request --pid PID
ev-profiler spans wall.json
```
```
$ ev-profiler top wall.json --during request --slowest 1
Selection: track 1, 1 window (7.51 ms): 7 intervals, 7.51 ms
During: 1 of 100 occurrences of "request" on track 9: the 1 longest
...
      own    own%    total  total%  function
  4.09 ms  54.49%  4.09 ms  54.49%  do_nanosleep  [kernel]
  2.07 ms  27.54%  2.07 ms  27.54%  [on cpu]
  1.35 ms  17.98%  1.35 ms  17.98%  futex_do_wait  [kernel]
```

Add `--track` with the number of the `causes` track to ask the same of it.

The function needs a symbol, so it must not be inlined. Rust names can be
given in full or by their end, such as `worker::run`. The kernel sees the
return of 64 nested calls in a thread, and deeper ones are left out.

### What it does not say

- Stacks are found with frame pointers. Build with
  `-C force-frame-pointers=yes` or `-fno-omit-frame-pointer`, or the
  callers of some functions are missing. Ubuntu and Fedora build their
  libraries with them.
- Functions that were inlined are shown from the debug information, if
  there is any.
- A stack has up to 127 frames of the kernel and 127 of the program. A
  deeper one is without its outer end.
- The scheduler's own frames are left out, and so are those that every
  system call enters the kernel through.
- With `--pid` or `--follow`, a thread is known from its first switch on.
  One that never ran during the recording is not in it, nor is a child
  process that it had before.
- A wait that an interrupt ends, as for a timer, a disk or another
  machine, stays as it is. For data that another process on this machine
  sends, the kernel ends the wait in the thread that sends. Under much
  traffic it can leave that to a thread of its own, and then the wait
  stays as it is as well.
- A process that ends within a millisecond or so can keep bare addresses,
  as its memory map is read after it starts. A library that is there for
  less than that can have the names of the one that took its place.
- The time of the recorder itself is in the recording. On an Apple M6
  virtual machine, a switch took 0.65 us with its two stacks, a wakeup 0.2
  us and a CPU sample 0.2 to 0.7 us. Two processes that only pass
  a byte to each other on one CPU took about a third longer.
- With `--span` on a kernel before 6.11, a stack taken inside the function
  has a bare address in place of its caller. The kernel's probe changes
  where the function returns to.

When events come faster than they are read, some are lost. The recorder
says how many, and the time of a thread that they leave unknown is a hole
in its tracks, not a guess. In a virtual machine with 4 CPUs it kept up with
four pairs of threads that do nothing but wake each other, for the second
until the recording was full. It stops at the 4 million records that `ev-profiler`
reads from a file, and leaves out the threads that did the least where
there are more tracks than it reads.

## A Linux machine

From the root of the repository, with [Lima](https://lima-vm.io) 2:

```sh
limactl start --name evp --tty=false tools/ebpf/lima.yaml \
  --set '.param.repo = "'"$PWD"'"'
limactl shell evp
```

It has bpftrace, perf, clang and rustup, and sees the repository at the
path that it has on the Mac, read-only. Build in its own home directory:

```sh
cargo build --locked --release --target-dir ~/target/wall \
  --manifest-path "$REPOSITORY/tools/ebpf/wall/Cargo.toml"
```

`limactl delete -f evp` removes it.

## Tests

`make check-ebpf` runs the unit tests, then records
[known.c](wall/tests/known.c), which measures itself, and compares. It
needs Linux and sudo without a password.
