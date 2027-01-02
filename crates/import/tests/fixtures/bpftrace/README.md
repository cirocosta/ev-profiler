# Maps that bpftrace printed

`workload.txt` and `workload.json` are two runs of `workload.c` under
bpftrace 0.25.0, on Ubuntu 26.04 arm64 with kernel 7.0. They are as
bpftrace wrote them. Some functions of the C library have no name,
because the distribution strips it.

```
gcc -O1 -g -fno-omit-frame-pointer -fno-optimize-sibling-calls workload.c -o workload
sudo bpftrace --unsafe -q -o workload.txt -c "./workload exit" record.bt
sudo bpftrace --unsafe -q -f json -o workload.json -c "./workload exit" record.bt
```

The program does a known number of things, so most of the weights are
known without bpftrace:

| Map | Known from `workload.c` |
| --- | --- |
| `@alloc_bytes` | 1000 x 100 bytes in `small`, 100 x 10000 bytes in `large` |
| `@faults` | 256 pages in `touch` |
| `@syscalls` | 500 writes in `emit`, 64 in `store`, 300 `getppid`, 200 sleeps |
| `@io_bytes` | 64 x 4096 bytes in `store` |

`nap` measures its 200 sleeps with its own clock. It printed 233407479 ns
in the run of `workload.txt` and 234169563 ns in the run of
`workload.json`. The off-CPU time in `nap` must be less than that and
more than the 200 ms it asked for.

`@io_size` is a histogram and `@on` has no stack. Neither is read.

`own.py` adds up the weight of every innermost function with a regular
expression:

```
python3 own.py workload.txt > workload.own.txt
```
