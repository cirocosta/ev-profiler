# Ask bpftrace, read with EV Profiler

A CPU profile says where a program runs. These one-liners say where it
waits, allocates, faults, enters the kernel or writes to a disk. Each
aggregates by stack, and EV Profiler reads the maps that bpftrace prints
[as tracks](../../docs/formats.md#bpftrace).

```sh
sudo bpftrace -q -o offcpu.txt -p "$PID" -e '...'   # stop it with Ctrl-C
ev-profiler tree offcpu.txt
```

Three habits make the output useful:

- **Name the map after its unit.** `@offcpu_ns` is time and
  `@alloc_bytes` is bytes. Any other map is a count. The output says
  nothing else about what was added up.
- **Let bpftrace print while the program is alive.** It looks up the names
  of user functions when it prints. Afterwards there are only addresses.
  With `-p PID` and Ctrl-C the program is alive. See
  [programs that end](#programs-that-end) for the others.
- **Write to a file with `-o`** and watch the terminal. Without `-o`,
  warnings about the script are mixed with the maps, and JSON with such
  lines is not read. `WARNING: Map full` is on standard error and means
  that stacks are missing: set `BPFTRACE_MAX_MAP_KEYS=65536` and record
  again.

bpftrace walks user stacks by frame pointers. Build with
`-fno-omit-frame-pointer` or `-C force-frame-pointers=yes`.

The outputs below are of bpftrace 0.25.0 on Ubuntu 26.04 arm64, kernel 7.0,
and of one run each of
[workload.c](../../crates/import/tests/fixtures/bpftrace/workload.c), which
does a known number of everything.

## Time off the CPU

```sh
sudo bpftrace -q -o offcpu.txt -p "$PID" -e '
  tracepoint:sched:sched_switch { @start[tid] = nsecs; }
  kprobe:finish_task_switch* /@start[tid]/ {
    @offcpu_ns[kstack, ustack, comm] = sum(nsecs - @start[tid]); delete(@start[tid]);
  }'
```
```
$ ev-profiler tree offcpu.txt --depth 9
Selection: track 1, all of it: 3 stacks, 248.53 ms

Call tree (9 of 72 paths, down to 1% of the selection)
      total   total%  own  function
  248.53 ms  100.00%    -  (all)
  248.49 ms   99.99%    -    workload  [map key]
  248.49 ms   99.99%    -    > _start
  248.49 ms   99.99%    -    > __libc_start_main
  248.49 ms   99.99%    -    > 0xf7e92ca92f1c
  248.49 ms   99.99%    -    > main
  246.32 ms   99.11%    -      nap
  246.32 ms   99.11%    -      > nanosleep
  246.32 ms   99.11%    -      > 0xf7e92caf7fe4
  246.32 ms   99.11%    -      > el0t_64_sync
                                 (1 more, 246.32 ms)
```

`nap` asks for 200 sleeps of 1 ms. The time includes the wait for a CPU
after the sleep ends, and the time a thread was preempted. A wait that has
not ended when bpftrace stops is not in the sum.

## Page faults

```sh
sudo bpftrace -q -o faults.txt -p "$PID" -e '
  software:page-faults:1 { @faults[ustack, comm] = count(); }'
```
```
$ ev-profiler top faults.txt --limit 4
Selection: track 1, all of it: 63 stacks, weight 321

Functions by own cost (4 of 122)
  own    own%  total  total%  function
  256  79.75%    256  79.75%  touch
    4   1.25%      5   1.56%  __libc_early_init
    2   0.62%      2   0.62%  0xad2e274390b0
    2   0.62%      2   0.62%  0xe2bdb953b624
```

`touch` writes to 256 new pages. The `:1` counts every fault; without it
bpftrace takes one in a hundred.

## System calls

```sh
sudo bpftrace -q -o syscalls.txt -p "$PID" -e '
  tracepoint:raw_syscalls:sys_enter { @syscalls[syscall_name(args.id), ustack] = count(); }'
```
```
$ ev-profiler top syscalls.txt --sort total --limit 8
Selection: track 1, all of it: 45 stacks, weight 1108

Functions by total cost (8 of 130)
  own    own%  total  total%  function
    0   0.00%   1075  97.02%  _start
    0   0.00%   1075  97.02%  __libc_start_main
    0   0.00%   1075  97.02%  0xff75ecec2f1c
    0   0.00%   1075  97.02%  main
  770  69.49%    770  69.49%  0xff75ecf27fe4
    0   0.00%    565  50.99%  write  [map key]
    0   0.00%    502  45.31%  emit
  300  27.08%    300  27.08%  getppid
```

The name of the call is part of the key, so it is the outermost frame:
`--focus write` keeps the writes. `emit` makes 500 of them, and opens and
closes the file.

## Block I/O

```sh
sudo bpftrace -q -o io.txt -p "$PID" -e '
  tracepoint:block:block_rq_issue { @io_bytes[kstack, ustack, comm] = sum(args.bytes); }'
```
```
$ ev-profiler tree io.txt --depth 9
Selection: track 1, all of it: 1 stack, 256.00 KiB

Call tree (9 of 35 paths, down to 1% of the selection)
       total   total%  own  function
  256.00 KiB  100.00%    -  (all)
  256.00 KiB  100.00%    -    workload  [map key]
  256.00 KiB  100.00%    -    > _start
  256.00 KiB  100.00%    -    > __libc_start_main
  256.00 KiB  100.00%    -    > 0xf1509f6a2f1c
  256.00 KiB  100.00%    -    > main
  256.00 KiB  100.00%    -    > store
  256.00 KiB  100.00%    -    > 0xf1509f707fe4
  256.00 KiB  100.00%    -    > el0t_64_sync
  256.00 KiB  100.00%    -    > el0t_64_sync_handler
                                (1 more, 256.00 KiB)
```

`store` writes 64 blocks of 4096 bytes with `O_DIRECT`. Ordinary writes
stay in the page cache, and a kernel thread sends them to the disk later.
Leave out `-p` to see those requests, without the stack that made them.

## Bytes allocated

```sh
sudo bpftrace -q -o alloc.txt -p "$PID" -e '
  uprobe:libc:malloc { @size[tid] = arg0; }
  uretprobe:libc:malloc /@size[tid]/ {
    @alloc_bytes[ustack, comm] = sum(@size[tid]); delete(@size[tid]);
  }'
```
```
$ ev-profiler tree alloc.txt
Selection: track 1, all of it: 29 stacks, 1.05 MiB

Call tree (8 of 77 paths, down to 1% of the selection)
       total   total%         own  function
    1.05 MiB  100.00%           -  (all)
    1.05 MiB   99.82%           -    workload  [map key]
    1.05 MiB   99.82%           -    > _start
    1.05 MiB   99.82%           -    > __libc_start_main
    1.05 MiB   99.82%           -    > 0xf9fc29832f1c
    1.05 MiB   99.82%           -    > main
    1.05 MiB   99.82%           -    > allocate
  976.56 KiB   90.74%  976.56 KiB      large
   97.66 KiB    9.07%   97.66 KiB      small
```

`small` and `large` ask for 100,000 and 1,000,000 bytes. The stack is taken
when `malloc` returns. At its entry the frame of the caller is not set up
yet, and the function that called `malloc` was missing from the stack.
`calloc`, `realloc` and allocators that are linked in need probes of their
own. Two probes for every `malloc` slow a program that makes many.

## Programs that end

With `-c`, bpftrace ends the program before it prints the maps, also after
`exit()`: the user functions have no names. `BPFTRACE_CACHE_USER_SYMBOLS` and
a fixed address layout did not change that. Print while the program is still
there instead. This stops it at the call of `exit`, prints, and lets it go:

```sh
sudo bpftrace --unsafe -q -o faults.txt -c './workload exit' -e '
  software:page-faults:1 /pid == cpid && !@done/ { @faults[ustack, comm] = count(); }
  uprobe:libc:exit /pid == cpid/ {
    @done = 1; signal("SIGSTOP"); print(@faults); clear(@faults);
    system("kill -CONT %d", pid); exit();
  }'
```

`--unsafe` permits `signal` and `system`. `@done` ends the recording before
the print and `clear` removes the map, because bpftrace prints what is left
when it exits, and a map that is printed twice is refused. It works for
programs that leave through `exit` of the C library, as by a return from
`main`. [record.bt](../../crates/import/tests/fixtures/bpftrace/record.bt)
records all five measurements in one run.
