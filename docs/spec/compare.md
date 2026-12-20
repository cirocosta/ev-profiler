# Comparing two stack profiles

This spec describes how the old tool compares a current recording
("after") with a baseline recording ("before"). The result is the
Markdown report of `output-report.md` with a second selection and a
section named `Change in self share`.

Related specs: `output-report.md` (directory, document layout, text
conventions REPORT-10 to REPORT-13), `output-summary.md` (how the
current track and range are chosen).

## Scope

In scope: when a comparison is allowed, how the baseline track and
range are resolved, how functions are matched across the two
recordings, the image alias, the arithmetic and ordering of changes,
and every line of the change section.

Out of scope: comparing frame logs, which is a different report.

## What the comparison needs from the model and analysis

| Name used here | Meaning | Owner |
| --- | --- | --- |
| compatible tracks | Two tracks with the same kind, the same unit and the same perf event. "Same perf event" means both have none, or both have the identical event string including modifiers (`cycles:u` and `cycles:k` differ; `cpu-clock` and `cpu-clock:u` differ). Names play no part. | model |
| selection weight | Total weight of one selection. | analysis |
| self weight of a function | As in `output-summary.md`. | analysis |
| active functions | Functions with total weight above zero in a selection. This includes functions that only appear as callers and have no self weight. | analysis |
| hot list | Active functions with self weight above zero, in the order of `output-summary.md`. | analysis |
| name and detail | The two displayed strings of a function. Names are the final displayed form, after demangling. | model |
| domain of a track | The full range of a track. | model |
| combined track | The temporary track built from a list of track numbers. | analysis |

## Rules

### When a comparison is allowed

**COMPARE-1.** A comparison takes two recordings of the same family. A
stack profile and a frame log cannot be compared:
`cannot compare a stack profile with a frame log`.

**COMPARE-2.** A stack comparison exists only as a report. A baseline
given with any other output mode fails with
`compare stack profiles with --report DIR --compare BEFORE`.

**COMPARE-3.** The baseline recording is read before the current one.
When the current recording is made in the same run, the baseline is
read, and checked by COMPARE-39 to COMPARE-41, before the workload
starts, so the workload cannot create or replace it.

**COMPARE-4.** The two selected tracks must be compatible. Otherwise the
comparison fails with
`comparison needs the same track kind and weight unit, and the same event for perf`.
This holds even when the user named both tracks explicitly, and even
when the two tracks have identical names. No report directory is
created.

**COMPARE-5.** The baseline track selector and the image alias are valid
only in a report with a baseline. Otherwise:
`--baseline-track and --image-alias need --compare with --report`. At
the level of the report function, an alias without a baseline fails
with `an image alias requires a comparison`.

**COMPARE-6.** When either side selects its track by a list of numbers
(a combined track), both the current track selector and the baseline
track selector must be given:
`comparing track lists requires both --track and --baseline-track`. One
side may still be a single track.

### Resolving the baseline track

The current selection (track and range) is chosen first, by the rules
of `output-summary.md`. Then:

**COMPARE-7.** With an explicit baseline track number, that track is the
only candidate. A number outside `1..=N` (N is the baseline's track
count) fails with `--baseline-track must be in 1..=N`. An explicit list
builds a combined track in the baseline recording first, and that
combined track is the only candidate. If the candidate is not
compatible with the current track, the message of COMPARE-4 is the
error.

**COMPARE-8.** With no explicit baseline track, the candidates are all
baseline tracks compatible with the current track. With none, the
message of COMPARE-4 is the error.

**COMPARE-9.** One candidate is taken as the baseline track, whatever
its name. This is deliberate: a perf track name contains the command
and thread id, which change between runs.

Example (old test): the baseline has tracks `old 1/1  cycles:k` and
`old 1/1  cycles:u`. The current track is `new 9/9  cycles:u`. The
second baseline track is the only compatible one and is chosen. Naming
the first explicitly fails by COMPARE-4.

**COMPARE-10.** With two or more candidates, the candidates whose name
equals the current track's name exactly are kept. If exactly one
remains it is the baseline track. If none or several remain, the
comparison fails with
`multiple compatible tracks, select --baseline-track N`. The tool never
guesses between compatible threads.

### Resolving the baseline range

**COMPARE-11.** With no explicit range, each side uses the whole domain
of its own track. The two ranges can then differ in length. The current
range has no influence on the baseline range.

**COMPARE-12.** With an explicit range, the same requested range is
applied to the baseline track and clipped to the baseline recording by
SUMMARY-11 and SUMMARY-12, with the same errors. If the clipped baseline
range is not identical to the current range, the comparison fails with
`--range-ms clips to different windows in the two recordings`.

### Worked example of track and range resolution

The baseline has four tracks, each with samples at 0 and 99 so that the
recording length is 100 (the fourth is a span `[0, 90)`):

| # | Name | Kind | Unit |
| --- | --- | --- | --- |
| 1 | `ui` | points | time |
| 2 | `cpu` | points | time |
| 3 | `ui` | points | count |
| 4 | `ui` | intervals | time |

| Current track | Current range | Baseline track asked | Range asked | Result |
| --- | --- | --- | --- | --- |
| `ui`, points, time | `[0, 50)` | none | none | track 1, `[0, 100)`. Tracks 1 and 2 are compatible; the name picks track 1. The baseline uses its own full domain. |
| `ui`, points, time | `[5, 100)` | none | `[5, 200)` | track 1, `[5, 100)`. Both sides clip to the same range. |
| `ui`, points, time | `[5, 50)` | none | `[5, 200)` | error of COMPARE-12: the baseline clips to `[5, 100)`. |
| `ui`, points, time | any | 3 | none | error of COMPARE-4: the unit differs. |
| `ui`, points, time | any | 4 | none | error of COMPARE-4: the kind differs. |
| `ui`, points, time | any | 5 | none | `--baseline-track must be in 1..=4` |
| `heap`, aggregate, bytes | any | none | none | error of COMPARE-4: no candidate. |
| `heap`, points, time | any | none | none | error of COMPARE-10: tracks 1 and 2 are candidates and neither is named `heap`. |
| `heap`, points, time | any | 2 | none | track 2. |

### Matching functions

**COMPARE-13.** Functions are matched by what is displayed, never by an
identifier. Identifiers of one recording mean nothing in the other.

**COMPARE-14.** The detail of a function is split at the first
occurrence of ` · ` (space, U+00B7, space) into an image (the part
before) and a source location (the part after). A detail with no such
separator is all image and has no source location. The importers use
this separator between the binary or module and the source file and
line.

**COMPARE-15.** The match key of a function is the triple of its name,
its image and its source location. "No source location" is distinct
from an empty one. Two functions match when their keys are equal,
character for character. So a function whose source line changed
between the recordings does not match itself.

**COMPARE-16.** Each side contributes all its active functions,
including callers with no self weight. For each key, the self weights
of the functions with that key are summed per side. A key that occurs
on one side only has self weight 0 on the other.

**COMPARE-17.** A key is ambiguous when two or more distinct functions
of the same side share it. This happens when different raw symbols
display the same name and detail, for example two mangled names that
demangle to the same text. An ambiguous key is ambiguous even when one
of the functions has no self weight.

**COMPARE-18.** Keys whose self weight is 0 on both sides are discarded
before anything else, including ambiguous ones. They are neither
changes nor counted as ambiguous.

### Image alias

**COMPARE-19.** An image alias is one pair of image names, an old name
and a new name (old flag `--image-alias OLD=NEW`). It is split at the
first `=`. Both names must contain a character that is not white space,
and the new name must not contain `=`. Otherwise:
`--image-alias needs OLD=NEW`.

**COMPARE-20.** With an alias, every baseline function whose image is
exactly the old name is keyed as if its image were the new name. Nothing
else changes: other images are not merged, the source location stays
part of the key, and the current side is never rewritten. The alias
affects matching only. The hot spots tables of both recordings keep
their own labels.

**COMPARE-21.** The alias is checked before any change is computed. The
checks run for the baseline side first, then the current side. For the
baseline side "expected" is the old name and "other" is the new name;
for the current side it is the reverse. For each side, in this order:

1. The expected name must not be empty or all white space, must not
   contain ` · `, and must be the image of at least one function of the
   side's hot list (a function with self weight). Otherwise:
   `image alias needs exact before and after image names with self weight`.
2. The other name must not be the image of any active function of the
   side, with or without self weight. Otherwise:
   `ambiguous image alias, both names occur in one selection`.

Matching is exact. A prefix of an image name is not accepted.

### Change arithmetic

Let `B` and `A` be the selection weights of the baseline and the current
selection. For a key let `b` and `a` be its summed self weights.

**COMPARE-22.** If `B` or `A` is 0 the change is undefined. No share and
no change is computed or printed (COMPARE-30).

**COMPARE-23.** The share of a key is `b / B` before and `a / A` after.
The denominator is the weight of the whole selection of that side, not
the track total and not the recording. The change is the after share
minus the before share, in percentage points.

**COMPARE-24.** Direction and rank are decided in exact integers, before
any rounding. Compute `left = b * A` and `right = a * B` in integers
wide enough for the product of two 64-bit values. The key is unchanged
when `left = right`, an increase when `right > left`, a decrease
otherwise. Its magnitude is `|left - right|`. Because every key shares
the denominator `B * A`, ordering by magnitude orders by the size of the
change. Weights near the 64-bit limit must not overflow or lose the
sign.

**COMPARE-25.** Unchanged keys are left out. Ambiguous keys are left out
and counted.

**COMPARE-26.** The remaining changes are ordered by magnitude,
largest first. Ties keep key order: by name, then image (after the
alias), then source location, each compared as plain strings by Unicode
code point with no case folding or locale, with "no source location"
first. This differs from the hot spots
tables, where ties follow model order.

**COMPARE-27.** A change is printed as a sign, a number and ` pp`. The
sign is `+` for an increase and `-` (ASCII hyphen) for a decrease. The
number is `magnitude * 100 / (B * A)` in 64-bit floating point. When it
is below 0.005 it is printed in scientific form with two decimals and a
bare exponent, for example `1.00e-4`. Otherwise it is printed with two
decimals. A real change therefore never prints as `0.00 pp`.

### The change section

**COMPARE-28.** The section is placed after the reading notes of the
Selection part and before the hot spots (REPORT-14, part 7). It starts
with a blank line, the heading `## Change in self share` and a blank
line. It is present in every comparison.

**COMPARE-29.** With an alias, the first line is

```
Image alias for comparison only · {old} before → {new} after.
```

with both names as code spans (REPORT-10), followed by a blank line.

**COMPARE-30.** If either selection weight is 0, the rest of the
section is the single line
`A selection has no weight, so the change in share is undefined.`
and the document has no lead sentence. An invalid alias is still
reported as an error first.

**COMPARE-31.** Otherwise the cautions follow as one line:

```
Changes use unrounded shares, after minus before in percentage points (pp). Matching uses the exact displayed name and detail. Zero weight means no self cost in that selection. A larger share alone cannot establish longer execution or a change in FPS.
```

**COMPARE-32.** When at least one ambiguous key was left out, a blank
line and this line follow, with the number of such keys:

```
**Ambiguous labels excluded from changes** · {count}. The individual tables keep these symbols separate.
```

**COMPARE-33.** When no change remains, a blank line and the line
`No changes among unambiguous labels.` end the section, and the
document has no lead sentence.

**COMPARE-34.** Otherwise up to two tables follow, increases first.
Each takes the first 5 changes of its direction in the order of
COMPARE-26. A direction with no change prints no heading and no table.
Rows beyond 5 are dropped without a marker. Each table is preceded by a
blank line, its heading and a blank line:

```
### Largest increases

| Function | Before ({unit word}) | After ({unit word}) | Change |
| --- | ---: | ---: | ---: |
| {label} | {b} ({share of b in B}) | {a} ({share of a in A}) | {change} |
```

The second heading is `### Largest decreases`. Shares use REPORT-12.
The change uses COMPARE-27. The unit word is the one of the current
track.

**COMPARE-35.** A function that appears only in the current selection is
an increase from `0 (0.00%)`. A function that disappeared is a decrease
to `0 (0.00%)`. They are ranked with all other changes and get no
special marker.

**COMPARE-36.** The label of a row is the label (REPORT-11) of the
function as the current recording displays it, when the key exists
there. Otherwise it is the baseline's label, unchanged. So with an
alias, a matched row shows the new image name, and a function that
disappeared shows the old one.

**COMPARE-37.** When at least one change exists, the document's lead
sentence (REPORT-14, part 2) is, for the first change in the order of
COMPARE-26:

```
{label} had the largest change in self share, from {share before} to {share after} (**{change}**).
```

It is the first line after the title and is followed by a blank line.
It can describe an increase or a decrease.

**COMPARE-38.** The rest of the document follows `output-report.md`:
the top-leaf sentences describe the current selection; the Selection
part lists `Before` then `After`; the kind note follows the current
track; the hot spots of the current selection are titled `## After` and
come before those of the baseline, titled `## Before`.

### Checks before a recording run

These apply when the current recording does not exist yet because the
tool is about to record it.

**COMPARE-39.** Before the workload starts, the baseline must be a stack
profile, the output must be a report, and the baseline must hold at
least one track of the shape the platform recorder will produce:

| Recorder | Baseline track must be |
| --- | --- |
| macOS Time Profiler | points, time, no perf event |
| Linux perf | points, samples, perf event `cpu-clock:u` or `cpu-clock` |

With an explicit baseline track only that track is tested. Failure is
the error of COMPARE-4, or of COMPARE-7 for a bad number. An event named
without its modifier (`cpu-clock`) passes this early check only; the
exact comparison of COMPARE-4 still runs after the recording.

**COMPARE-40.** Several such tracks are not an error at this stage. The
choice by name (COMPARE-10) waits until the recorded thread name is
known.

**COMPARE-41.** An explicit range is checked against the baseline before
the workload starts, with the errors of SUMMARY-11 and SUMMARY-12.

## Worked example

Baseline: one aggregate track `heap` in bytes, source label `fixture`,
with `stay` 60 and `gone` 40. Current: the same shape with `stay` 80,
`b` 60 and `a` 60, recorded in that order. All details are empty. No
alias, no draws, no notes, no screenshots.

`B = 100`, `A = 200`.

| Key | b | a | left = b * A | right = a * B | Direction | Magnitude | Change |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `a` | 0 | 60 | 0 | 6000 | increase | 6000 | `+30.00 pp` |
| `b` | 0 | 60 | 0 | 6000 | increase | 6000 | `+30.00 pp` |
| `gone` | 40 | 0 | 8000 | 0 | decrease | 8000 | `-40.00 pp` |
| `stay` | 60 | 80 | 12000 | 8000 | decrease | 4000 | `-20.00 pp` |

`stay` grew in weight from 60 to 80 and still shows as a decrease,
because its share fell from 60% to 40%.

Order by magnitude: `gone`, then `a` and `b` (tie, name order), then
`stay`.

Exact content of `README.md`:

```
# Stack profile

`gone` had the largest change in self share, from 40.00% to 0.00% (**-40.00 pp**).

`stay` accounts for **40.00%** of the current self weight (80 of 200 bytes).
The top 3 leaves account for **100.00%**.

## Selection

- **Before** · `fixture` · track 1 · `heap` · 2 stacks · 0 marks · **100 bytes**
- **After** · `fixture` · track 1 · `heap` · 3 stacks · 0 marks · **200 bytes**

These stacks have weights but no timestamps.
Self weight belongs to the leaf. Inclusive weight counts each symbol once per stack, even in recursion. Shares can overlap across callers.

## Change in self share

Changes use unrounded shares, after minus before in percentage points (pp). Matching uses the exact displayed name and detail. Zero weight means no self cost in that selection. A larger share alone cannot establish longer execution or a change in FPS.

### Largest increases

| Function | Before (bytes) | After (bytes) | Change |
| --- | ---: | ---: | ---: |
| `a` | 0 (0.00%) | 60 (30.00%) | +30.00 pp |
| `b` | 0 (0.00%) | 60 (30.00%) | +30.00 pp |

### Largest decreases

| Function | Before (bytes) | After (bytes) | Change |
| --- | ---: | ---: | ---: |
| `gone` | 40 (40.00%) | 0 (0.00%) | -40.00 pp |
| `stay` | 60 (60.00%) | 80 (40.00%) | -20.00 pp |

## After

| # | Function | Self (bytes) | Self share | Inclusive (bytes) | Inclusive share |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | `stay` | 80 | 40.00% | 80 | 40.00% |
| 2 | `b` | 60 | 30.00% | 60 | 30.00% |
| 3 | `a` | 60 | 30.00% | 60 | 30.00% |

### Heaviest paths to the top leaves

1. **80 of 80 bytes** · `stay`
2. **60 of 60 bytes** · `b`
3. **60 of 60 bytes** · `a`

## Before

| # | Function | Self (bytes) | Self share | Inclusive (bytes) | Inclusive share |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | `stay` | 60 | 60.00% | 60 | 60.00% |
| 2 | `gone` | 40 | 40.00% | 40 | 40.00% |

### Heaviest paths to the top leaves

1. **60 of 60 bytes** · `stay`
2. **40 of 40 bytes** · `gone`

Review labels, notes and screenshots for sensitive information before sharing.
```

Note the two orders of the tie between `a` and `b`: name order in the
change table (COMPARE-26), recording order in the `After` table. The
old test pins the first. With screenshots, the `After` part ends with
`[![After in the stack inspector](profile.png)](profile.png)` and the
`Before` part with
`[![Before in the stack inspector](before.png)](before.png)`. Producing
the document twice gives identical bytes.

## Examples pinned by the old tests

**Weights at the 64-bit limit** (test
`full_width_weights_and_disjoint_symbols_are_safe`). The baseline has
one function `b` with weight 18446744073709551615. The current
recording has one function `a` with the same weight. The section
contains `+100.00 pp` (for `a`) and `-100.00 pp` (for `b`). Nothing
overflows.

**Small changes** (derived from COMPARE-27 and REPORT-12, not an old
test). `B = A = 1000000`. A function has `b = 1`, `a = 2`. Its row is
`` | `f` | 1 (<0.01%) | 2 (<0.01%) | +1.00e-4 pp | ``.

**Image alias** (test
`image_alias_is_explicit_exact_and_keeps_source_context`). Baseline:
`paint` with detail `old · chart.rs:7` weight 1, `draw` with detail
`old` weight 3. Current: `paint` with detail `new · chart.rs:7` weight
1, `draw` with detail `new` weight 1.

| Alias | Result |
| --- | --- |
| none | Nothing matches. Four changes. The section contains `+50.00 pp` (the current `paint` and `draw`, each from 0% to 50%). |
| `old` to `new` | The section contains `` Image alias for comparison only · `old` before → `new` after. `` and the row `` | `paint` (`new · chart.rs:7`) | 1 (25.00%) | 1 (50.00%) | +25.00 pp | ``. `draw` goes from 75.00% to 50.00%, `-25.00 pp`. Both magnitudes are equal, so by COMPARE-26 the lead sentence names `draw` (derived from the rules; the old test does not assert the lead). |
| `ol` to `new` | Error 1 of COMPARE-21: `ol` is not an image name. |
| `old` to `new`, with a baseline that has `paint` in `old` and `paint` in `new` | Error 2 of COMPARE-21. |
| `old` to `new`, with a current recording holding only `paint` with detail `new · chart.rs:8` | No match: the source line differs. The section contains `+100.00 pp`. |

**Alias on image names with spaces and parentheses** (test
`aliases_follow_sample_modules_with_source_locations`). Two macOS
`sample` reports of one function `visit`, in image `App (Beta)` before
and `App` after, with the same source location. With the alias
`App (Beta)` to `App` the section reads
`No changes among unambiguous labels.` When the baseline also contains
a caller in image `App` (with no self weight), the comparison fails
with a message containing `ambiguous image alias`.

**Ambiguous labels from callers** (test
`caller_only_symbols_can_make_a_self_delta_ambiguous`). Two raw symbols
`X1` and `X2` both display as `foo::bar`.

| Baseline stacks | Current stacks | Result |
| --- | --- | --- |
| `X1` 60; `X2 > idle` 40 | `X1 > idle` 90; `X2` 10 | `foo::bar` is ambiguous on both sides. The section contains `**Ambiguous labels excluded from changes** · 1`. `idle` goes from 40% to 90%: `+50.00 pp`. The fall of `foo::bar` from 60% to 10% is not reported: there is no `-50.00 pp`. |
| `X1 > X2 > idle` 100 | `X1` 100 | `foo::bar` is ambiguous in the baseline although neither symbol has self weight there. Count 1. There is no `+100.00 pp`. |
| `X1 > X2 > idle` 100 | the same | The key `foo::bar` has no self weight on either side and is discarded (COMPARE-18). The section does not mention ambiguous labels. |

**Ambiguous labels from demangling** (test
`demangled_collisions_cannot_generate_deltas`). Baseline: `foo::bar` in
`lib`, weight 4. Current: two raw symbols that both display as
`foo::bar` in `lib`, weights 2 and 1. The section reports 1 ambiguous
label and no table row at all. The `After` hot spots table still lists
the two functions on separate rows, with `2 | 66.67%` and
`1 | 33.33%`.

**Different perf events** (test
`different_perf_events_cannot_be_compared_even_with_explicit_tracks`).
Baseline event `cycles:u`, current event `cache-misses:u`. Resolution
fails with and without an explicit baseline track, even after the
baseline track is renamed to the current track's name. Comparing the
current recording with itself succeeds.

**Empty selections** (test
`recursion_heaviest_path_and_filtered_denominators_use_the_given_analysis`).
Comparing a selection of weight 0 with itself gives the line of
COMPARE-30. The document contains no `NaN` and no `0.00%`.

**Early checks** (tests in the routing module and the recorder module):

| Baseline | Baseline track asked | Result before recording |
| --- | --- | --- |
| folded stacks, one track | none, or 1 | error of COMPARE-4 (an aggregate track is not what a recorder produces) |
| folded stacks, one track | 2, or the list 1,2 | `--baseline-track must be in 1..=1` |
| perf, one track with event `cycles:u` | none, or 1 | error of COMPARE-4 |
| two recorder-shaped tracks `ui` and `worker`, plus `heap` (points, bytes) | none | accepted (COMPARE-40) |
| same | 2, with range `[0, 3)` | accepted |
| same | 3 | error of COMPARE-4 |
| same, recording length 2 | none, with range `[2, 3)` | `--range-ms is outside the recording` |
| perf tracks `cpu-clock:u`, `cpu-clock`, `cpu-clock:k`, `cycles:u` | none | tracks 1 and 2 are candidates |
| same | 3 or 4 | error of COMPARE-4 |

In every rejected case the workload is not started and no report
directory exists afterwards. In the last fixture, the final resolution
of a current track with event `cpu-clock:u` against baseline track 2
(`cpu-clock`) fails by COMPARE-4.

## Old tests mapped to rules

| Old test | Rules |
| --- | --- |
| `normalizes_weight_and_ranks_new_removed_and_tied_leaves` | COMPARE-23 to 27, 34 to 38 |
| `full_width_weights_and_disjoint_symbols_are_safe` | COMPARE-24, 35 |
| `image_alias_is_explicit_exact_and_keeps_source_context` | COMPARE-14, 15, 20, 21, 29, 36 |
| `aliases_follow_sample_modules_with_source_locations` | COMPARE-14, 20, 21, 33 |
| `different_perf_events_cannot_be_compared_even_with_explicit_tracks` | COMPARE-4, 7, 8 |
| `perf_event_modifiers_survive_changes_to_the_command_and_tid` | COMPARE-7, 9 |
| `caller_only_symbols_can_make_a_self_delta_ambiguous` | COMPARE-16, 17, 18, 25, 32 |
| `demangled_collisions_cannot_generate_deltas` | COMPARE-17, 25, 32, 33 |
| `recursion_heaviest_path_and_filtered_denominators_use_the_given_analysis` | COMPARE-22, 30 |
| `match_tracks_by_kind_unit_then_name_and_require_equal_explicit_clipping` | COMPARE-4, 7 to 12 |
| `a_draw_trace_report_leads_with_the_summary_verdict` | COMPARE-38 with REPORT-19 |
| `recording_rejects_impossible_comparisons_before_launch` | COMPARE-3, 7, 39 |
| `recording_defers_thread_choice_but_checks_the_requested_track_and_clock` | COMPARE-39, 40, 41 |
| `perf_preflight_defers_only_the_missing_event_modifier` | COMPARE-39 |
| `capture_requires_an_existing_baseline_and_fresh_destinations` | COMPARE-3 |
| `incompatible_comparisons_leave_no_directory` | COMPARE-7 with REPORT-4 |
| argument tests for `--baseline-track`, `--image-alias`, track lists | COMPARE-5, 6, 19 |

## Weaknesses and open questions

Numbers that can mislead:

1. Only shares are compared. A function that got slower shows as a
   decrease when the rest got slower still (`stay` in the worked
   example). A recording twice as long looks unchanged. The caution
   line says so in general terms; the tables do not flag it. A reader
   who wants "did this function cost more" has no number for it. Open
   question: add the absolute change, and for timed tracks a change
   normalized by selection length or by a user-named unit of work.
2. Only self weight is compared. Work that moved from a function into
   a callee shows as one decrease and one increase with no link.
   Inclusive changes are not shown.
3. Any edit above a function changes its source line, so the function
   stops matching itself (COMPARE-15) and shows as one disappearance
   and one appearance. In real before-and-after work this is the common
   case, and it fills the two tables with noise. Open question: match on
   name and image first, and use the source location only to separate
   real duplicates.
4. Ambiguous keys are counted, not named, and their weight is not
   given (COMPARE-32). The largest real change can hide there.
5. One compatible baseline track is taken whatever its name
   (COMPARE-9). With a single thread per recording this can silently
   compare two unrelated threads. The Selection part shows both names,
   but nothing warns.
6. Without an explicit range the two selections can cover different
   lengths of time (COMPARE-11). The caution line does not mention it.
7. No statement of noise. A function seen in one sample out of
   thousands gets a row like any other. There is no minimum weight and
   no threshold below which a change is left out, apart from exact
   equality.
8. Shares and changes are floating point over 64-bit weights. The
   order is exact (COMPARE-24); the printed digits are not for weights
   above 2^53.

Ambiguous or hard to parse:

9. The change column mixes `+30.00 pp` and `+1.00e-4 pp`.
10. Cells hold two values, `60 (30.00%)`.
11. Appearing and disappearing functions have no marker
    (COMPARE-35). A program must test for `0 (0.00%)`.
12. The 5-row limit is silent, and the number of changes, of unchanged
    functions and of functions on one side only is never given.
13. The lead sentence picks among equal magnitudes by name order
    (COMPARE-26), which reads as a finding and is an accident of
    spelling.
14. A row label comes from the current recording when possible
    (COMPARE-36), so under an alias the baseline's own name for the
    function is not shown in the change table.

Missing information:

15. The file names of the two recordings.
16. Each side's selection length, sample count per function, and
    recording length.
17. Which baseline track rule applied (explicit, only candidate, or
    name match).
18. A comparison in the text summary. The old tool compares only in
    the report. The charter says text and JSON are both computed from
    one selection, so a comparison should exist in both.

Looks accidental or needs a decision:

19. One alias only, split at the first `=`. An old image name that
    contains `=` cannot be given. Several renamed binaries cannot be
    paired.
20. The image is found by a separator convention of the importers
    (COMPARE-14). A detail that contains ` · ` for another reason is
    split at the wrong place. Open question: make image and source
    location separate fields of the model.
21. The alias check requires self weight for the expected name but any
    presence for the other name (COMPARE-21). The asymmetry is
    deliberate in the old tests, but the first message does not say
    which side failed.
22. An explicit range must clip to the same window in both recordings
    (COMPARE-12). A range that runs past the end of the shorter
    recording fails, although the user's intent ("from 5 ms on") is
    clear. The message names an old flag.
23. Error texts name old flags throughout. The new command line is
    redesigned, so each needs new wording with the same meaning.
24. The early checks of COMPARE-39 encode what each platform recorder
    produces. They belong with the recorders milestone and should take
    the expected shape from the recorder instead of repeating it.

What a stable JSON form must carry:

- Both selections in full, as listed in `output-summary.md`, each with
  its input file and role.
- How the baseline track was resolved: explicit, single candidate, or
  name match, and the list of compatible candidates.
- Whether the range was explicit, and both ranges.
- The alias, if any.
- Both selection weights (the denominators), as integers.
- Every matched key, not only ten: name, image, source location, self
  weight before and after as integers, a status (`changed`,
  `unchanged`, `only_before`, `only_after`), and the direction. With
  integers on both sides a reader can recompute any share exactly.
  If a floating-point change is included, give percentage points as a
  plain number.
- Ambiguous keys listed by name with their weights per side, not just
  counted.
- The ordering rule used, and any row limit with the number left out.
- The cautions as stable codes (for example "shares only", "ranges
  differ in length", "track names differ") so an agent can act on
  them without parsing prose.
