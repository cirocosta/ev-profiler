# Profile of `stdin`

`render` accounts for **100.00%** of the own cost (2 of 2).

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- `stdin`, perf-script, 3 tracks, 5 functions, 3.00 ms recorded
  - track 1 `main 10/10  cycles:u` (points, samples)
  - from 1.00 ms to 3.00 ms: 2 samples, weight 2
  - filter: focus `main`: 2 of 2 samples, 100.00% of the weight
  - 1 more track measures the same: --track all

## Functions

| # | Function | In | Own | Own share | Total | Total share |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `render` | `app` | 2 | 100.00% | 2 | 100.00% |

1 of 1 function with a cost of their own. Total includes callees, so total shares overlap.

## Heaviest stacks

1. **2** (100.00%) `render` <- `main`

1 of 1 call path with a cost of their own, leaf first.

## Notes

- `stdin`: `Each perf observation counts once. Event periods are ignored.`
