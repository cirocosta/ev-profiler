# An Instruments time profile

`workload.time-profile.xml.gz` is the time-profile table that
`xctrace export` wrote for a Time Profiler recording of `workload.c`
(the workload of `../sample/`), with xctrace 27.3 on macOS 27.2 (arm64).
4,968 samples on two threads.

```
cc -O1 -g -o workload workload.c
xctrace record --template 'Time Profiler' --output run.trace --launch -- ./workload
xctrace export --input run.trace \
  --xpath '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]'
```

One thing was changed by hand: the directory of the binary and of its
source, in three attributes and elements, is written `/work/`. The file
is compressed because it is 1 MB of text; the importer reads gzip as it
is.

`workload.own.txt` is the weight per leaf function as `own.py` counts
it with the XML parser of the Python standard library. The test
compares the decoder with it.
