# Import: pprof

The profile format of Go's `runtime/pprof` and of the `pprof` tool: a
protocol buffer message, usually gzip-compressed. The old profiler did
not read it, so these rules come from the format's definition
(`profile.proto`) and from files written by Go.

## The message

Only these fields are read. Numbers are protobuf field numbers.

| Message | Fields |
| --- | --- |
| `Profile` | `sample_type` 1, `sample` 2, `mapping` 3, `location` 4, `function` 5, `string_table` 6, `time_nanos` 9, `duration_nanos` 10, `period_type` 11, `period` 12, `default_sample_type` 14 |
| `ValueType` | `type` 1, `unit` 2 (string table indexes) |
| `Sample` | `location_id` 1, `value` 2, `label` 3 |
| `Label` | `key` 1, `str` 2, `num` 3 |
| `Mapping` | `id` 1, `filename` 5 |
| `Location` | `id` 1, `mapping_id` 2, `address` 3, `line` 4 |
| `Line` | `function_id` 1 |
| `Function` | `id` 1, `name` 2, `system_name` 3, `filename` 4, `start_line` 5 |

## Recognition

- **PPROF-1** After gzip is removed, a file is pprof when it is not text
  that another decoder claims and it parses as a `Profile` message with
  at least one `sample_type` and a `string_table`. A file named
  `*.pprof`, `*.pb` or `*.pb.gz` is always tried as pprof first.
- **PPROF-2** Both the gzip form and the bare message are accepted.

## Wire format

- **PPROF-3** A varint has at most 10 bytes. A length-delimited field
  must fit in the bytes that remain. Wire types 0, 1, 2 and 5 are
  skipped when the field is not one we read. Groups (3, 4) and other
  wire types are an error.
- **PPROF-4** A repeated number field is accepted packed and unpacked,
  also mixed within one message.
- **PPROF-5** A field we read that arrives with the wrong wire type is
  an error, not skipped.
- **PPROF-6** Truncated input is an error at any point.

## Strings

- **PPROF-7** `string_table[0]` must be the empty string. An index past
  the table is an error. A negative index is an error.
- **PPROF-8** Strings that are not UTF-8 are read with replacement
  characters.

## Tracks

- **PPROF-9** Each `sample_type` becomes one track, in file order. Its
  name is the type string, such as `cpu`, `samples`, `alloc_space`. An
  empty type is named `value N` with its one-based index.
- **PPROF-10** Every track is `aggregate`: samples carry no timestamps.
- **PPROF-11** The unit string decides the track's unit and scale:

  | Unit string | Track unit | Weight |
  | --- | --- | --- |
  | `nanoseconds`, `ns` | time | value |
  | `microseconds`, `us` | time | value x 1,000 |
  | `milliseconds`, `ms` | time | value x 1,000,000 |
  | `seconds`, `s` | time | value x 1,000,000,000 |
  | `bytes`, `byte`, `b` | bytes | value |
  | `kilobytes`, `kb` | bytes | value x 1,024 |
  | `megabytes`, `mb` | bytes | value x 1,048,576 |
  | `count` with type `samples` or `sample` | samples | value |
  | anything else | count | value |

  Unit strings are compared without regard to case. A scaled weight
  that does not fit 64 bits is an error.
- **PPROF-12** A sample must have exactly one value per sample type.
- **PPROF-13** A value of zero adds nothing to its track. A negative
  value adds nothing and is counted; if any were seen, a note says how
  many and that the file may be a difference of two profiles.
- **PPROF-14** A track that received no weight is dropped (TRACK-9). A
  file where every track is empty is an error.
- **PPROF-15** The preferred track is the one named by
  `default_sample_type` when that names a sample type; otherwise the
  last track, as the `pprof` tool does.

## Call paths

- **PPROF-27** Each track carries its value type's name as its event
  (TRACK-3), so `alloc_space` and `inuse_space`, both bytes, are never
  added to each other.
- **PPROF-16** `location_id[0]` is the leaf. The path runs from the last
  location to the first.
- **PPROF-17** A location with several `line` entries holds inlined
  calls. The first entry is the innermost function. Within one location
  the path runs from the last line to the first.
- **PPROF-18** A location id that no `location` defines is an error. So
  is a `function_id` that no `function` defines. Ids need not be dense
  or ordered. An id defined twice is an error.
- **PPROF-19** A location without lines is unsymbolized. Its symbol is
  named by its address as `0x` and lowercase hex.
- **PPROF-20** A sample with no locations is charged to a symbol named
  `[no stack]`.

## Symbols

| Symbol field | From |
| --- | --- |
| `name` | `Function.name`; if empty, `system_name`; if both are empty, the location's address as in PPROF-19 |
| `module` | The file name (last path component) of the location's mapping `filename`; empty without a mapping |
| `file` | `Function.filename` |
| `line` | `Function.start_line` when positive, else 0 |

- **PPROF-21** Names are demangled like every other format's (SYM-5).
- **PPROF-22** The line that was executing (`Line.line`) is not part of
  the symbol. Two samples in the same function at different lines share
  one symbol.

## Notes

- **PPROF-23** When `period` is positive and `period_type` is present,
  a note states the sampling period with its unit, such as
  `Sampled every 10000000 nanoseconds of cpu.`
- **PPROF-24** When `duration_nanos` is positive, a note states the
  duration in seconds with three decimals.
- **PPROF-25** When samples carry labels, a note says how many samples
  had labels and that labels are not used.
- **PPROF-28** When an address stands in for a missing function name,
  a note counts the distinct location ids that needed this fallback.
  Count a location once across inline frames, samples and tracks. Exclude
  unused locations, samples without positive weights and `[no stack]`.
  An available system name counts as a name.

## Limits

- **PPROF-26** The decoder holds the tables of the message in memory.
  Their size is bounded by the input limit (see `import-detect.md`).
  Symbols, paths and samples go through the model's limits.

## Open questions

- Labels. Go attaches user labels to CPU samples, and converters attach
  `thread` and `pid`. A profile could be split into one group of tracks
  per thread label, or labels could become a root frame as `pprof
  -tagroot` does. Not done yet: the files at hand have no thread labels.
- `drop_frames` and `keep_frames` are regular expressions that `pprof`
  applies when displaying. They are not applied.
- `Line.line` could feed a per-line view of one function.
- `time_nanos` could place the profile on a wall clock next to other
  recordings.
