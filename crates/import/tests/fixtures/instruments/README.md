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

## Frames, with signposts

`frames.xml.gz` is two exports of one Time Profiler recording of
`frames.c`, one after the other in one file: the time-profile table and
the `os-signpost` tables. `frames.c` draws 120 "frames" of a build and
a paint phase and says so with signposts. Every tenth paint takes 9 ms
in a function of its own (`paint_slow`), so a reader that lines up
spans and samples correctly finds every sample of a long paint in that
function and none in `paint_fast`. 394 samples, 721 signposts, each of
them twice (the toc lists the table twice).

```
cc -O1 -g -o frames frames.c
xctrace record --template 'Time Profiler' --output frames.trace --launch -- ./frames
for schema in time-profile os-signpost; do
  xctrace export --input frames.trace \
    --xpath "/trace-toc/run[@number=\"1\"]/data/table[@schema=\"$schema\"]"
done > frames.xml
```

Changed by hand: the directory of the binary and of its source is
written `/work/`.

`frames.during.txt` is what `during.py` finds with the XML parser of the
Python standard library: the paints of at least 4 ms, and the weight per
leaf function of the samples inside them. The test compares the windows
and the costs of a narrowed selection with it.

`frames.log` is what the same run of `frames.c` wrote of its frames, on
the uptime clock of the machine, and `frames.spans.json` is that log as
a Chrome trace of spans (`spans.py`). The first line of the log is the
anchor: the workload read the clock (94977036182750 ns) and emitted the
`clock` signpost, which the trace stamped 702864000 ns. With that pair
the log selects the same samples as the signposts do.

