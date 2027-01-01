# Profile of `block.pprof` against `mutex.pprof`

The largest change in total cost per file by share is `runtime/proc.go` with +74.14pp (+109.89 ms).

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- before: `mutex.pprof`, pprof, 2 tracks, 17 functions
  - track 2 `delay` (aggregate, time)
  - all of it: 3 stacks, 38.34 ms
- after: `block.pprof`, pprof, 2 tracks, 14 functions
  - track 2 `delay` (aggregate, time)
  - all of it: 4 stacks, 148.16 ms

## Change in total cost per file, by share

The selections differ in weight (38.34 ms, 148.16 ms): share shows the mix, change shows the cost.

Total cost counts a stack once per group it visits. Rows can overlap.

| # | File | Before | After | Change | Share | |
| ---: | --- | ---: | ---: | ---: | ---: | --- |
| 1 | `runtime/proc.go` | 16.00 us | 109.90 ms | +109.89 ms | +74.14pp |  |
| 2 | `sync/mutex.go` | 38.32 ms | 38.25 ms | -69.23 us | -74.14pp |  |
| 3 | `runtime/chan.go` | - | 88.11 ms | +88.11 ms | +59.47pp | new |
| 4 | `runtime/pprof/pprof.go` | - | 88.11 ms | +88.11 ms | +59.47pp | new |
| 5 | `sync/waitgroup.go` | - | 21.79 ms | +21.79 ms | +14.71pp | new |
| 6 | `example.com/workload/main.go` | 38.32 ms | 148.16 ms | +109.83 ms | +0.04pp |  |
| 7 | `runtime/asm_arm64.s` | 16.00 us | - | -16.00 us | -0.04pp | gone |
| 8 | `runtime/lock_spinbit.go` | 16.00 us | - | -16.00 us | -0.04pp | gone |
| 9 | `runtime/mgc.go` | 10.25 us | 5.33 us | -4.92 us | -0.02pp |  |
| 10 | `runtime/preempt.go` | 5.75 us | - | -5.75 us | -0.01pp | gone |

10 of 12 changed; 0 unchanged.

## After: functions

| # | Function | In | Own | Own share | Total | Total share |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `runtime.chanrecv1` | `workload chan.go:508` | 88.11 ms | 59.47% | 88.11 ms | 59.47% |
| 2 | `sync.(*Mutex).Lock` | `workload mutex.go:45` | 38.25 ms | 25.82% | 38.25 ms | 25.82% |
| 3 | `sync.(*WaitGroup).Wait` | `workload waitgroup.go:160` | 21.79 ms | 14.71% | 21.79 ms | 14.71% |

3 of 3 functions with a cost of their own. Total includes callees, so total shares overlap.

## Before: functions

| # | Function | In | Own | Own share | Total | Total share |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `sync.(*Mutex).Unlock` | `workload mutex.go:64` | 38.32 ms | 99.96% | 38.32 ms | 99.96% |
| 2 | `runtime.unlock` | `workload lock_spinbit.go:269` | 16.00 us | 0.04% | 16.00 us | 0.04% |

2 of 2 functions with a cost of their own. Total includes callees, so total shares overlap.

## Notes

- `mutex.pprof`: `Period (raw): 1 count of contentions.`
- `block.pprof`: `Period (raw): 1 count of contentions.`
