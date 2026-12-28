# A macOS `sample` recording

`workload.sample.txt` is what `/usr/bin/sample` wrote about `workload.c`
on macOS 27.2.1 (arm64, report version 7). It sampled two threads,
each busy in a known call tree, every millisecond for one second.

```
cc -O1 -g -o workload workload.c
./workload & sleep 0.4; sample workload 1 1 -file workload.sample.txt
```

We fixed both dates, removed the parent process line and wrote
`/work/workload` in the header and the image list. The `Binary Images`
list keeps only the five images that a frame names. The other 81 lines
were system libraries.

The file checks itself: its section `Sort by top of stack` is the
tool's own count of samples per leaf function, and the test compares
the decoded own costs with it.
