# Watch EV Profiler from the kernel

A CPU sampler does not see why the kernel works for a program: faults on
fresh pages, the size of reads and writes, what exit takes down. These
probes do. They were run on Linux 7.0 arm64 with bpftrace 0.25; `fentry`
needs a kernel with BTF. `-c` starts the program stopped and `cpid` is its
process id, so that nothing else on the machine is counted.

```sh
python3 tools/self-profile/generate.py /tmp/evp-large
cargo build --locked --release
EVP=$PWD/target/release/ev-profiler
```

## Kernel time by cause

Start here. Save this as `kcost.bt`:

```bpftrace
// microseconds by cause. a fault inside a system call is in both.
fentry:handle_mm_fault /pid == cpid/ { @f[tid] = nsecs; }
fexit:handle_mm_fault /@f[tid]/ {
  @us["faults"] = sum((nsecs - @f[tid]) / 1000); @n["faults"] = count(); delete(@f, tid);
}
tracepoint:raw_syscalls:sys_enter /pid == cpid/ { @s[tid] = nsecs; }
tracepoint:syscalls:sys_exit_read /@s[tid]/ {
  @us["read"] = sum((nsecs - @s[tid]) / 1000); @n["read"] = count(); @bytes["read"] = sum(args.ret);
}
tracepoint:syscalls:sys_exit_write /@s[tid]/ {
  @us["write"] = sum((nsecs - @s[tid]) / 1000); @n["write"] = count(); @bytes["write"] = sum(args.ret);
}
tracepoint:syscalls:sys_exit_munmap /@s[tid]/ { @us["munmap"] = sum((nsecs - @s[tid]) / 1000); @n["munmap"] = count(); }
tracepoint:syscalls:sys_exit_mremap /@s[tid]/ { @us["mremap"] = sum((nsecs - @s[tid]) / 1000); @n["mremap"] = count(); }
fentry:exit_mmap /pid == cpid/ { @e = nsecs; }
fexit:exit_mmap /pid == cpid/ { @us["exit_mmap"] = sum((nsecs - @e) / 1000); }
tracepoint:sched:sched_process_exec /pid == cpid/ { @start = nsecs; }
tracepoint:sched:sched_process_exit /tid == cpid/ { @us["exec to exit"] = sum((nsecs - @start) / 1000); }
END { clear(@f); clear(@s); clear(@start); clear(@e); }
```

```sh
sudo bpftrace -q kcost.bt -c "$EVP top /tmp/evp-large/folded.txt"
sudo bpftrace -q kcost.bt -c "$EVP folded /tmp/evp-large/pprof.pb" | grep -a '^@'
```

Many calls with few bytes each, or `faults` that grow with the input, are
what to look for. The first command showed a file that was held whole, the
second 11728 writes for 86 MB. A probe adds about a microsecond to each
call, so compare counts and bytes here and take times without it.

## Which code touches fresh pages

bpftrace looks symbols up when it prints, and a process that has exited
has none. This stops the process at `exit`, prints, and lets it go on.
It needs `--unsafe` for the signal and for `system`. Save it as `faults.bt`,
with the path of libc that `ldd $EVP` shows:

```bpftrace
fentry:handle_mm_fault /pid == cpid/ { @f = nsecs; }
fexit:handle_mm_fault /pid == cpid && @f/ {
  $s = ustack(perf, 4); @n[$s] = count(); @ns[$s] = sum(nsecs - @f); @f = 0;
}
uprobe:/lib/aarch64-linux-gnu/libc.so.6:exit /pid == cpid/ {
  print(@ns, 9); print(@n, 9); clear(@ns); clear(@n);
  signal("SIGSTOP"); system("sleep 0.3; kill -CONT %d", pid);
}
END { clear(@f); clear(@n); clear(@ns); }
```

```sh
sudo bpftrace --unsafe -q faults.bt -c "$EVP top /tmp/evp-large/v8.cpuprofile" | c++filt
```

## Before and after

Faults, kernel time and memory without a probe, for alternating runs of two
builds. malloc asks for huge pages on a recent glibc; without them a large
buffer costs a fault for every 4 KiB, as on an older system:

```sh
for i in 1 2 3 4 5; do for b in ./before ./after; do
  /usr/bin/time -f "$b %U user %S sys %R faults %M KiB" $b top /tmp/evp-large/folded.txt >/dev/null
done; done
GLIBC_TUNABLES=glibc.malloc.hugetlb=0 $EVP top /tmp/evp-large/folded.txt
```

`strace -f $EVP top FILE 2>&1 >/dev/null | grep -E 'mmap|mremap|munmap|brk'`
is enough to see how a buffer grows.
