# Profile of `block.pprof` against `mutex.pprof`

The largest change in total cost, by share, is `sync.(*Mutex).Unlock`: -99.96pp (-38.32 ms).

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- before: `mutex.pprof`, pprof, 2 tracks, 17 functions
  - track 2 `delay` (aggregate, time)
  - all of it: 3 stacks, 38.34 ms
- after: `block.pprof`, pprof, 2 tracks, 14 functions
  - track 2 `delay` (aggregate, time)
  - all of it: 4 stacks, 148.16 ms

## Change in total cost, by share

The selections differ in weight (38.34 ms, 148.16 ms): share shows the mix, change shows the cost.

Total cost includes callees: one change shows in every function above it; rows do not add up.

| # | Function | Module | Before | After | Change | Share | |
| ---: | --- | --- | ---: | ---: | ---: | ---: | --- |
| 1 | `sync.(*Mutex).Unlock` | `workload` | 38.32 ms | - | -38.32 ms | -99.96pp | gone |
| 2 | `main.main` | `workload` | - | 109.90 ms | +109.90 ms | +74.18pp | new |
| 3 | `runtime.main` | `workload` | - | 109.90 ms | +109.90 ms | +74.18pp | new |
| 4 | `main.contend.func1` | `workload` | 38.32 ms | 38.25 ms | -69.23 us | -74.14pp |  |

4 of 30 changed; 0 unchanged.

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

- `mutex.pprof`: `Sampled every 1 count of contentions.`
- `block.pprof`: `Sampled every 1 count of contentions.`
