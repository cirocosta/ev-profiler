# Profile of `stdin`

`take` accounts for **60.00%** of the own cost (3 of 5).
The top 3 functions account for **100.00%** of it.

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- `stdin`, perf-script, 1 track, 10 functions, 4.00 ms recorded
  - track 1 `app 10/10  cpu-clock` (points, samples)
  - all of it: 5 samples, weight 5
  - skip: module `[kernel`, module `libc.so`: 6 functions left out of the stacks; their own cost was 60.00% of the weight

## Functions

| # | Function | In | Own | Own share | Total | Total share |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `take` | `app` | 3 | 60.00% | 3 | 60.00% |
| 2 | `compare` | `app` | 1 | 20.00% | 1 | 20.00% |
| 3 | `[skipped]` |  | 1 | 20.00% | 1 | 20.00% |

3 of 3 functions with a cost of their own. Total includes callees, so total shares overlap.

## Heaviest stacks

1. **3** (60.00%) `take` <- `request` <- `main`
2. **1** (20.00%) `compare` <- `request` <- `main`
3. **1** (20.00%) `[skipped]`

3 of 3 call paths with a cost of their own, leaf first.

## Notes

- `stdin`: `Each perf observation counts once. Event periods are ignored.`
