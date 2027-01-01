# Profile of `../instruments/frames.xml.gz`

`spin` accounts for **92.59%** of the own cost (100.00 ms of 108.00 ms).
The top 3 functions account for **100.00%** of it.

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- `../instruments/frames.xml.gz`, instruments, 2 tracks, 34 functions, 1.56 s recorded
  - track 1 `Main Thread (0x2dd581) (frames, pid: 18170)` (points, time)
  - 12 windows (108.01 ms): 108 samples, 108.00 ms
  - during: 12 of 120 occurrences of `paint` on track 2: the 12 longest
  - coverage: 12 of 12 windows hold samples; the samples weigh 99.99% of the windows' time
  - Time is the statistical weight of samples, not a measured duration.

## Functions

| # | Function | In | Own | Own share | Total | Total share |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `spin` | `frames frames.c` | 100.00 ms | 92.59% | 108.00 ms | 100.00% |
| 2 | `mach_absolute_time` | `libsystem_kernel.dylib` | 7.00 ms | 6.48% | 7.00 ms | 6.48% |
| 3 | `now` | `frames frames.c` | 1.00 ms | 0.93% | 8.00 ms | 7.41% |

3 of 3 functions with a cost of their own. Total includes callees, so total shares overlap.

## Heaviest stacks

1. **100.00 ms** (92.59%) `spin` `frames.c:16` <- `paint_slow` `frames.c:21` <- `main` `frames.c:37` <- `start`
2. **7.00 ms** (6.48%) `mach_absolute_time` <- `now` `frames.c:11` <- `spin` `frames.c:16` (recorded inline) <- `paint_slow` `frames.c:21` <- `main` `frames.c:37` <- `start`
3. **1.00 ms** (0.93%) `now` `frames.c:11` <- `spin` `frames.c:16` (recorded inline) <- `paint_slow` `frames.c:21` <- `main` `frames.c:37` <- `start`

3 of 3 call paths with a cost of their own, leaf first.

## Notes

- `../instruments/frames.xml.gz`: `Time Profiler assigns a statistical weight to each point sample.`
- `../instruments/frames.xml.gz`: `Signposts appear as spans on the tracks named signposts (360 intervals).`
- `../instruments/frames.xml.gz`: `Samples without a backtrace appear as [no stack] (1).`
