# Profile of `block.pprof` against `mutex.pprof`

The largest change in own cost, by weight, is `runtime.chanrecv1`: +88.11 ms (+59.47pp).

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- before: `mutex.pprof`, pprof, 2 tracks, 17 functions
  - track 2 `delay` (aggregate, time)
  - all of it: 3 stacks, 38.34 ms
- after: `block.pprof`, pprof, 2 tracks, 14 functions
  - track 2 `delay` (aggregate, time)
  - all of it: 4 stacks, 148.16 ms

## Change in own cost, by weight

The selections differ in weight (38.34 ms, 148.16 ms): share shows the mix, change shows the cost.

| # | Function | Module | Before | After | Change | Share | |
| ---: | --- | --- | ---: | ---: | ---: | ---: | --- |
| 1 | `runtime.chanrecv1` | `workload` | - | 88.11 ms | +88.11 ms | +59.47pp | new |
| 2 | `sync.(*Mutex).Unlock` | `workload` | 38.32 ms | - | -38.32 ms | -99.96pp | gone |
| 3 | `sync.(*Mutex).Lock` | `workload` | - | 38.25 ms | +38.25 ms | +25.82pp | new |
| 4 | `sync.(*WaitGroup).Wait` | `workload` | - | 21.79 ms | +21.79 ms | +14.71pp | new |

4 of 5 changed; 25 unchanged.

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
