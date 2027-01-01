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

1. **220.00 ms** (12.57%) `crypto/internal/fips140/sha256.blockSHA2` `sha256block_arm64.s:24` <- `crypto/internal/fips140/sha256.block` `sha256block_arm64.go:25` <- `crypto/internal/fips140/sha256.(*Digest).Write` `sha256.go:179` <- `crypto/internal/fips140/sha256.(*Digest).checkSum` `sha256.go:227` <- `crypto/internal/fips140/sha256.(*Digest).Sum` `sha256.go:204` <- `crypto/sha256.Sum256` `sha256.go:60` <- (3 more frames)
2. **100.00 ms** (5.71%) `crypto/internal/fips140/sha256.(*Digest).Write` `sha256.go:172` <- `crypto/sha256.Sum256` `sha256.go:58` <- `main.hash` `main.go:29` <- `main.main` `main.go:94` <- `runtime.main` `proc.go:302`
3. **40.00 ms** (2.29%) `crypto/internal/fips140/sha256.blockSHA2` `sha256block_arm64.s:92` <- `crypto/internal/fips140/sha256.block` `sha256block_arm64.go:25` <- `crypto/internal/fips140/sha256.(*Digest).Write` `sha256.go:179` <- `crypto/internal/fips140/sha256.(*Digest).checkSum` `sha256.go:227` <- `crypto/internal/fips140/sha256.(*Digest).Sum` `sha256.go:204` <- `crypto/sha256.Sum256` `sha256.go:60` <- (3 more frames)
4. **30.00 ms** (1.71%) `crypto/internal/fips140/sha256.(*Digest).Reset` `sha256.go:144` <- `crypto/internal/fips140/sha256.New` `sha256.go:151` (recorded inline) <- `crypto/sha256.New` `sha256.go:38` (recorded inline) <- `crypto/sha256.Sum256` `sha256.go:57` <- `main.hash` `main.go:29` <- `main.main` `main.go:94` <- (1 more frame)
5. **30.00 ms** (1.71%) `crypto/internal/fips140/sha256.blockSHA2` `sha256block_arm64.s:22` <- `crypto/internal/fips140/sha256.block` `sha256block_arm64.go:25` <- `crypto/internal/fips140/sha256.(*Digest).Write` `sha256.go:179` <- `crypto/internal/fips140/sha256.(*Digest).checkSum` `sha256.go:227` <- `crypto/internal/fips140/sha256.(*Digest).Sum` `sha256.go:204` <- `crypto/sha256.Sum256` `sha256.go:60` <- (3 more frames)

5 of 101 call paths with a cost of their own, leaf first.

## Notes

- `cpu.pprof`: `Sampled every 10000000 nanoseconds of cpu.`
- `cpu.pprof`: `The profile covers 2.028 s.`
