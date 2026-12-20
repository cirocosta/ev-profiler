# Profile of `cpu.pprof`

`slices.partitionOrdered[go.shape.int]` accounts for **28.00%** of the own cost (490.00 ms of 1.75 s).
The top 5 functions account for **74.29%** of it.

Names of functions, modules and tracks below come from the recording. Read them before you share this.

## Selection

- `cpu.pprof`, pprof, 2 tracks, 47 functions
  - track 2 `cpu` (aggregate, time)
  - all of it: 108 stacks, 1.75 s

## Functions

| # | Function | In | Own | Own share | Total | Total share |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 1 | `slices.partitionOrdered[go.shape.int]` | `workload zsortordered.go:137` | 490.00 ms | 28.00% | 490.00 ms | 28.00% |
| 2 | `crypto/internal/fips140/sha256.blockSHA2` | `workload sha256block_arm64.s:15` | 410.00 ms | 23.43% | 410.00 ms | 23.43% |
| 3 | `crypto/internal/fips140/sha256.(*Digest).Write` | `workload sha256.go:172` | 210.00 ms | 12.00% | 700.00 ms | 40.00% |
| 4 | `main.fib` | `workload main.go:18` | 100.00 ms | 5.71% | 100.00 ms | 5.71% |
| 5 | `crypto/internal/fips140/sha256.(*Digest).checkSum` | `workload sha256.go:211` | 90.00 ms | 5.14% | 660.00 ms | 37.71% |
| 6 | `crypto/internal/fips140/sha256.(*Digest).Sum` | `workload sha256.go:200` | 50.00 ms | 2.86% | 770.00 ms | 44.00% |

6 of 23 functions with a cost of their own. Total includes callees, so total shares overlap.

## Heaviest stacks

1. **410.00 ms** (23.43%) `crypto/internal/fips140/sha256.blockSHA2` <- `crypto/internal/fips140/sha256.block` <- `crypto/internal/fips140/sha256.(*Digest).Write` <- `crypto/internal/fips140/sha256.(*Digest).checkSum` <- `crypto/internal/fips140/sha256.(*Digest).Sum` <- `crypto/sha256.Sum256` <- (3 more frames)
2. **120.00 ms** (6.86%) `crypto/internal/fips140/sha256.(*Digest).Write` <- `crypto/sha256.Sum256` <- `main.hash` <- `main.main` <- `runtime.main`
3. **120.00 ms** (6.86%) `slices.partitionOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- (6 more frames)
4. **110.00 ms** (6.29%) `slices.partitionOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- (5 more frames)
5. **100.00 ms** (5.71%) `slices.partitionOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.pdqsortOrdered[go.shape.int]` <- `slices.Sort[go.shape.[]int,go.shape.int]` <- (4 more frames)

5 of 38 call paths with a cost of their own, leaf first.

## Notes

- `cpu.pprof`: `Sampled every 10000000 nanoseconds of cpu.`
- `cpu.pprof`: `The profile covers 2.028 s.`
