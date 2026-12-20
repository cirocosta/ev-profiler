# A macOS `sample` recording

`workload.sample.txt` is what `/usr/bin/sample` wrote about
`workload.c` on macOS 27.2 (arm64): two threads, each busy in a known
call tree, sampled every millisecond for one second.

```
cc -O1 -g -o workload workload.c
./workload & sleep 0.4; sample workload 1 1 -file workload.sample.txt
```

Two things were changed by hand. The two dates are set to a fixed
value. The `Binary Images` list keeps only the five images that a frame
names; the other 81 lines were system libraries. Nothing else was
touched, and the file names no path or symbol of anything but the
workload and the system.

The file checks itself: its section `Sort by top of stack` is the
tool's own count of samples per leaf function, and the test compares
the decoded own costs with it.
