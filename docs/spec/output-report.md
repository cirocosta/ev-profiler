# Markdown report directory for a stack profile

This spec describes the report the old tool writes to disk for a stack
profile: a new directory holding a Markdown document and, on macOS,
screenshots. The document describes one selection, or two selections
when a baseline recording is compared.

Related specs: `output-summary.md` (the text summary of the same
selection, and the rules that choose the track and range), `compare.md`
(everything specific to two recordings), `presentation.md` (the
Presentation section embedded here).

## Scope

In scope: the directory, its files, their order of creation,
permissions, refusal to overwrite, the privacy reminders, and every
part of the Markdown document for a single profile. The slots that a
comparison adds are named here and specified in `compare.md`.

Out of scope: the report of a frame log, which has its own document
but shares the directory rules REPORT-2 to REPORT-9. Screenshots are
out of scope for the headless milestone; REPORT-28 and REPORT-29 state
what they are so the document can refer to them later.

## What the report needs from the model and analysis

The names of `output-summary.md` apply (source label, track, kind,
unit, selection, selection records, selection marks, selection weight,
self weight, total weight, hot list, notes, draws). The report needs
three more:

| Name used here | Meaning | Owner |
| --- | --- | --- |
| inclusive weight | Another word for the total weight of a function. The report says "inclusive". | analysis |
| heaviest path of a function | Among the call paths that end in this function and have self weight in the selection, the one with the largest self weight. Ties go to the larger inclusive weight of the path, then to model order (the path the importer created first). | analysis |
| frames of a path | The functions of a call path from the root to the leaf, and the path depth (number of frames). | model |

## Rules

### The directory

**REPORT-1.** A report is requested with a directory path (old flag
`--report DIR`). The selection is chosen exactly as for the summary
(SUMMARY-5 to SUMMARY-12). The numbers in the report and in the summary
of the same selection are the same numbers.

**REPORT-2.** Before any recording is read or made, the path is checked
to be fresh. It is made absolute. If anything exists at that path (a
file, a directory, or a symbolic link, even a dangling one) the request
fails with `{absolute path} already exists`. The parent directory must
exist; otherwise the request fails with `{parent}: {system error}`, or
`{parent} is not a directory`.

**REPORT-3.** When the tool also records the profile in the same run,
and the recording output path resolves to the same path as the report
directory, the request fails with
`choose separate recording and report or screenshot paths` before
anything runs.

**REPORT-4.** Every check and the whole Markdown text are computed
before the directory is created. A request that fails for any reason
before that point (unreadable input, bad track number, bad range,
incompatible baseline, bad alias) leaves no directory behind.

**REPORT-5.** The directory is created as a single new directory.
Missing parents are not created. On Unix it is created with mode 0700
(owner only). If creation fails, including because the directory
appeared in the meantime, the request fails with
`{directory}: {system error}` and nothing inside an existing directory
is touched.

**REPORT-6.** Screenshots, when the platform makes them, are written
into the directory first. If one fails, the request fails with that
error, `README.md` is not written, and the directory is left in place
with whatever was written so far.

**REPORT-7.** The document is then written to `README.md` inside the
directory. The file is created exclusively: an existing file is never
replaced. Its content is exactly the Markdown text of this spec, in
UTF-8, with nothing added. No explicit permission is set on the file;
it relies on the directory's mode. A failure is reported as
`{file}: {system error}`.

**REPORT-8.** After a successful write, one line goes to standard
error:
`Wrote {directory}/README.md. Check symbols and screenshots for private information before sharing.`
The path is the directory as the user gave it, joined with `README.md`.
Nothing is written to standard output.

**REPORT-9.** The complete set of files:

| File | Content | When |
| --- | --- | --- |
| `README.md` | the document | always |
| `profile.png` | screenshot of the current selection | macOS only |
| `before.png` | screenshot of the baseline selection | macOS only, comparison only |

### Text conventions of the document

**REPORT-10.** Every piece of text that comes from the recording
(source label, track name, function name, function detail, note, search
text, image alias) is written as one inline code span, by these rules,
applied per character:

| Input | Output |
| --- | --- |
| the empty string | the eight characters `(empty)`, with no backticks |
| backtick | `\x60` |
| vertical bar | `\|` |
| backslash | `\\` |
| a Unicode control character | its escape: `\n`, `\r`, `\t`, or `\u{hex}` with lowercase hex and no padding for the others |
| a bidirectional control: U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069 | `\u{hex}` |
| U+2028, U+2029 | `\u{hex}` |
| anything else | unchanged |

The result is wrapped in one backtick on each side. The purpose is that
recorded text can never start a heading, a link, an image or a table
cell, and can never reorder the line.

**REPORT-11.** A function label is the code span of its name. When the
detail is not empty it is followed by a space and the code span of the
detail in parentheses: `` `name` (`detail`) ``.

**REPORT-12.** A share of `n` in `total` is written as:

| Condition | Text |
| --- | --- |
| `total` is 0 | `n/a` |
| `n` is above 0 and `n * 10000 < total` (exact, in integers wide enough not to overflow) | `<0.01%` |
| otherwise | `100 * n / total` in 64-bit floating point, two decimals, then `%` |

So a zero weight prints `0.00%`, and the smallest nonzero share that
prints as a number is `0.01%`. A share just under the total can print
`100.00%`.

**REPORT-13.** The separators `·` (U+00B7, middle dot) and `→`
(U+2192, rightwards arrow) are part of the output and are written with
one space on each side.

### Document layout

**REPORT-14.** The document has these parts in this order. A blank line
separates the parts as shown in the worked example.

| # | Part | Single profile | Comparison |
| --- | --- | --- | --- |
| 1 | Title `# Stack profile` | yes | yes |
| 2 | Lead sentence about the largest change | no | when there is one (`compare.md`) |
| 3 | Top-leaf sentences | yes | yes, about the current (after) selection |
| 4 | `## Presentation` | when the profile has draws | when either profile has draws |
| 5 | `## Selection` | one line | two lines, before then after |
| 6 | Kind note and the fixed reading note | yes | yes |
| 7 | `## Change in self share` | no | yes (`compare.md`) |
| 8 | Hot spots of the current selection | titled `## Hot spots` | titled `## After` |
| 9 | Hot spots of the baseline selection | no | titled `## Before` |
| 10 | Privacy reminder | yes | yes |

**REPORT-15.** The document starts with `# Stack profile` and a blank
line. The same input always produces the same bytes.

### Top-leaf sentences

**REPORT-16.** When the hot list of the current selection is not empty,
the first sentence is

```
{label} accounts for **{share}** of the current self weight ({self} of {weight} {unit word}).
```

for the first function of the hot list, with its self weight, the
selection weight, and the share of one in the other.

**REPORT-17.** When the hot list has two or more functions, a second
line follows: `The top {k} leaves account for **{share}**.` where `k`
is the smaller of 5 and the length of the hot list, and the share is
the sum of the self weights of the first `k` functions in the selection
weight.

**REPORT-18.** When the hot list is empty, the single line
`The selection contains no weighted stacks.` replaces both sentences.

### Presentation

**REPORT-19.** When a profile has draws, a blank line, the heading
`## Presentation`, a blank line, and a fenced block follow. The fence
opens with ```` ```text ```` and holds the Presentation section of
`presentation.md` byte for byte as the summary prints it. The section
covers the whole recording, not the selection. In a comparison each
block is preceded by `**Before**` or `**After**` on its own line, and
only the runs that have draws are shown, before first.

### Selection

**REPORT-20.** After the heading `## Selection` and a blank line, each
selection is one list item:

```
- **{run}** · {source} · track {number} · {track name} · `[{start}..{end})` ns · {records} {kind word} · {marks} {mark word} · **{weight} {unit word}**
```

- `{run}` is `Profile` for a single profile, `Before` and `After` in a
  comparison.
- `{source}` and `{track name}` are code spans by REPORT-10.
- `{number}` is the 1-based track number.
- The range item, with its backticks and the trailing `ns`, is left out
  for an aggregate track.
- `{records}`, `{marks}` and `{weight}` are the selection records,
  selection marks and selection weight.
- `{kind word}` is the word of SUMMARY-16, without its final `s` when
  the count is exactly 1: `1 observation`, `1 interval`, `1 stack`,
  `0 observations`.
- `{mark word}` is `mark` when the count is exactly 1, else `marks`.

**REPORT-21.** When the selection was narrowed by a search text, an
indented sub-item follows its line:

```
  - Stacks matching {text} account for {records} of {all records} records and {weight} of {all weight} {unit word} ({share}).
```

`{text}` is the search text as a code span. `{records}` and `{weight}`
describe the narrowed selection, which is also what every other number
in the document describes. `{all records}` and `{all weight}` describe
the same track and range without the search. The share is
`{weight}` in `{all weight}`. The old command line has no way to pass a
search text, so this line is never produced by the old binary. It is
specified and tested at the level of the report function only.

**REPORT-22.** After a blank line, one kind note follows, chosen by the
kind and unit of the current selection's track:

| Track | Note |
| --- | --- |
| points, time | `Time is statistical sample weight. A system call can include waiting. Check callers before estimating what work you can avoid.` |
| points, other unit | `Each point contributes its full weight at its timestamp.` |
| intervals | `Intervals contribute only their overlap with the selected window.` |
| aggregate | `These stacks have weights but no timestamps.` |

**REPORT-23.** The next line is always
`Self weight belongs to the leaf. Inclusive weight counts each symbol once per stack, even in recursion. Shares can overlap across callers.`

### Hot spots

**REPORT-24.** Each hot spots part starts with a blank line, its
heading (`## Hot spots`, `## After` or `## Before`) and a blank line.
When the hot list is empty the body is the single line
`No self costs in this selection.` Otherwise the body is the table of
REPORT-25 and the paths of REPORT-26.

**REPORT-25.** The table lists the first 10 functions of the hot list.
More are dropped without a marker.

```
| # | Function | Self ({unit word}) | Self share | Inclusive ({unit word}) | Inclusive share |
| ---: | --- | ---: | ---: | ---: | ---: |
| {rank} | {label} | {self} | {share of self} | {inclusive} | {share of inclusive} |
```

`{rank}` starts at 1. Both shares use the selection weight as the
denominator. Inclusive shares of different functions overlap and can
sum to more than 100%.

**REPORT-26.** After a blank line, the sub-heading
`### Heaviest paths to the top leaves` and a blank line, one numbered
line is written for each of the first 5 functions of the hot list:

```
{rank}. **{path self} of {function self} {unit word}** · {frames}
```

`{path self}` is the self weight of the function's heaviest path.
`{function self}` is the function's self weight over all its paths.
`{frames}` shows the last 4 frames of the path at most, from caller to
leaf, each as the code span of the function name only (no detail),
joined by ` → `. When the path is deeper than 4 frames, the list is
preceded by `({n} earlier calls) → `, where `n` is the path depth minus
4. The word `calls` is not made singular.

Examples: a path `main > a > b > c > d > leaf` prints
`` (2 earlier calls) → `b` → `c` → `d` → `leaf` ``. A path of one frame
prints just `` `leaf` ``.

**REPORT-27.** Each note of the profile then prints, preceded by a
blank line, as `Import note · {note}` with the note as a code span.
Notes are printed in every hot spots part, including when the hot list
is empty, so a comparison prints the notes of each recording under its
own heading.

### Screenshots

**REPORT-28.** A screenshot is one rendered frame of the interactive
stack viewer, opened on the same profile, track and range as the part
it illustrates, in the flame view, or in the time view when the request
asked for it (old flag `--timeline`). `profile.png` shows the current
selection and `before.png` the baseline selection. The old tool makes
them only on macOS. Asking for the time view on an aggregate track
fails with `this profile contains weights without timestamps` before
the directory is created (the time view changes nothing in the text).

**REPORT-29.** Where a screenshot exists, the hot spots part ends with a
blank line and a linked image:

```
[![{heading} in the stack inspector]({file})]({file})
```

`{heading}` is the part's heading text (`Hot spots`, `After` or
`Before`). `{file}` is `profile.png` or `before.png`. No other file
name is ever written into an image link, and on a platform without
screenshots no image link is written at all. The document never
advertises an image that was not made.

### Privacy reminder

**REPORT-30.** The document ends with a blank line and the line
`Review labels, notes and screenshots for sensitive information before sharing.`
The reminder is always present. The standard-error line of REPORT-8
repeats the warning in other words.

## Worked example

One profile with source label `test`. One track `cpu`, points, time.
Symbols `a` and `z`, both with empty details. Samples: at 0 weight 3
with stack `a > a`; at 5 weight 5 with stack `z > a`; at 7 weight 2 with
stack `a > z`. One mark at 6. The selection is track 1, range `[0..8)`.
No notes, no draws, no screenshots.

The selection weight is 10. `a` has self weight 8 (3 from `a > a`, 5
from `z > a`) and inclusive weight 10 (the recursive stack counts
once). `z` has self weight 2 and inclusive weight 7. The heaviest path
ending in `a` is `z > a` with 5.

Exact content of `README.md`:

```
# Stack profile

`a` accounts for **80.00%** of the current self weight (8 of 10 ns).
The top 2 leaves account for **100.00%**.

## Selection

- **Profile** · `test` · track 1 · `cpu` · `[0..8)` ns · 3 observations · 1 mark · **10 ns**

Time is statistical sample weight. A system call can include waiting. Check callers before estimating what work you can avoid.
Self weight belongs to the leaf. Inclusive weight counts each symbol once per stack, even in recursion. Shares can overlap across callers.

## Hot spots

| # | Function | Self (ns) | Self share | Inclusive (ns) | Inclusive share |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | `a` | 8 | 80.00% | 10 | 100.00% |
| 2 | `z` | 2 | 20.00% | 7 | 70.00% |

### Heaviest paths to the top leaves

1. **5 of 8 ns** · `z` → `a`
2. **2 of 2 ns** · `a` → `z`

Review labels, notes and screenshots for sensitive information before sharing.
```

With a search text `a` that kept these 3 records out of 5 and this
weight 10 out of 40, the selection item gains the sub-item

```
  - Stacks matching `a` account for 3 of 5 records and 10 of 40 ns (25.00%).
```

With the range `[6..7)` instead, the selection holds no sample and one
mark. The document becomes:

```
# Stack profile

The selection contains no weighted stacks.

## Selection

- **Profile** · `test` · track 1 · `cpu` · `[6..7)` ns · 0 observations · 1 mark · **0 ns**

Time is statistical sample weight. A system call can include waiting. Check callers before estimating what work you can avoid.
Self weight belongs to the leaf. Inclusive weight counts each symbol once per stack, even in recursion. Shares can overlap across callers.

## Hot spots

No self costs in this selection.

Review labels, notes and screenshots for sensitive information before sharing.
```

No share is printed anywhere in that document, so neither `NaN` nor
`0.00%` can appear.

## Examples pinned by the old tests

**Hostile text** (test
`dynamic_text_stays_inside_code_spans_and_image_links_are_fixed`). The
source label, the track name, the function name, the function detail,
one note and the search text are all the same string: `end`, a
backtick, a newline, `## ![remote](secret)`, a backslash, a vertical
bar, a carriage return, a tab, and U+202E. The track is intervals with
one span `[0, 10)`; the selection is `[1..9)`. Every occurrence is
written as

```
`end\x60\n## ![remote](secret)\\\|\r\t\u{202e}`
```

The document contains `` `[1..9)` ns · 1 interval · 0 marks · **8 ns** ``
and `Import note · ` followed by that code span. It contains no line
starting with `## !`, no raw U+202E, and, although the caller offered
an image named `image.png](remote)`, no image link at all (REPORT-29).

**Combined track** (test
`combined_tracks_keep_the_clock_and_the_weight_of_each_sample`). With
the combined track of the summary example selected over `[10..40)`,
the selection item contains `` `Combined tracks 2,1` `` and
`2 observations · 0 marks · **26 ns**`.

**Perf track** (test
`different_perf_events_cannot_be_compared_even_with_explicit_tracks`).
A single-profile report of a perf track shows the track name, which
includes the event, as a code span in the selection item.

**Directory behavior** (test
`reports_never_overwrite_or_advertise_missing_images`):

1. Writing the text `test` to a new directory creates the directory
   and a `README.md` whose content is exactly `test`. While screenshots
   are being made, `README.md` does not exist yet (REPORT-6).
2. Writing again to the same directory fails. Screenshots are not
   attempted. `README.md` still reads `test` (REPORT-5, REPORT-7).
3. On Unix the directory's permission bits are exactly 0700 (REPORT-5).
4. A record-and-report request whose directory already exists fails
   with a message containing `already exists`, and the command to
   record is never launched (REPORT-2).
5. When the screenshot step fails with `no screenshot`, that is the
   error, and the directory holds no `README.md` (REPORT-6).

**No directory on rejection** (test
`incompatible_comparisons_leave_no_directory`). Comparing a one-track
profile with itself and asking for baseline track 2 fails with
`--baseline-track must be in 1..=1`. The report directory does not
exist afterwards (REPORT-4).

## Old tests mapped to rules

| Old test | Rules |
| --- | --- |
| `recursion_heaviest_path_and_filtered_denominators_use_the_given_analysis` | REPORT-12, 16 to 18, 20 to 26 |
| `dynamic_text_stays_inside_code_spans_and_image_links_are_fixed` | REPORT-10, 11, 20, 21, 27, 29 |
| `a_draw_trace_report_leads_with_the_summary_verdict` | REPORT-14, 19 |
| `normalizes_weight_and_ranks_new_removed_and_tied_leaves` | REPORT-15, 20, 29 (and `compare.md`) |
| `full_width_weights_and_disjoint_symbols_are_safe` | REPORT-29 (no image without a screenshot) |
| `demangled_collisions_cannot_generate_deltas` | REPORT-25 (two rows with the same label stay separate) |
| `combined_tracks_keep_the_clock_and_the_weight_of_each_sample` | REPORT-1, 20 |
| `reports_never_overwrite_or_advertise_missing_images` | REPORT-2, 5, 6, 7 |
| `capture_requires_an_existing_baseline_and_fresh_destinations` | REPORT-2, 3 |
| `incompatible_comparisons_leave_no_directory` | REPORT-4 |

## Weaknesses and open questions

Ambiguous or hard to parse:

1. The document is prose and tables for people. A program must parse
   Markdown, undo the escaping of REPORT-10, and split
   `` `name` (`detail`) `` labels. A JSON form should replace this for
   programs.
2. The escapes `\x60` and `\u{...}` are not Markdown. Inside a code
   span a renderer shows them literally, which is the intent, but `\|`
   renders as `|` inside a table and as `\|` in a list item. The same
   name looks different in two places of one document.
3. Two functions with the same name and detail produce two identical
   rows (REPORT-25). The reader cannot tell them apart.
4. The singular of REPORT-20 exists; the summary never uses one. The
   paths line says `(1 earlier calls)`.
5. Notes are placed after the paths, inside each hot spots part. In a
   single-profile report they sit under `## Hot spots` although they
   concern the whole import.

Numbers that can mislead:

6. `100.00%` can mean "almost all" (REPORT-12). `<0.01%` appears here
   but the summary prints `0.00%` for the same value.
7. "The top k leaves" sums self weight; the table beside it shows
   inclusive shares that overlap. The fixed note says so, far from the
   numbers.
8. The heaviest path shows function names without details, at most 4
   frames, and only one path per function. A function whose cost is
   spread over many callers shows a small `{path self} of {function
   self}` with no hint of how many other paths exist.
9. The Presentation block covers the whole recording while everything
   else covers the selection (REPORT-19).
10. The 10-row and 5-row limits are silent.
11. The word "leaves" in the lead and "Function" in the table name the
    same thing.

Missing information:

12. The input file names. Both lines of a comparison can read
    `` `Instruments` · track 1 `` with nothing to tell the recordings
    apart except their weights.
13. The tool version, the date, and the command that would reproduce
    the report.
14. The recording length, the clock origin, and the selection length
    in human units. The summary prints the first two; the report
    prints neither.
15. Whether the range was explicit, and whether it was clipped.
16. The other tracks of the profile. The summary lists them; the
    report does not.
17. Thread CPU and perf event, as in the summary.

Looks accidental or needs a decision:

18. `README.md` gets default permissions and relies on the directory's
    0700 (REPORT-7). Moving the file out of the directory drops the
    protection. Open question: create the file with mode 0600 as well.
19. A failed screenshot leaves an empty or partial directory behind
    (REPORT-6), which then blocks the retry with "already exists".
20. The search sub-item (REPORT-21) cannot be reached from the old
    command line. Open question: does the new command line accept a
    search text? If yes, the summary and JSON need the same narrowing
    and the same two denominators.
21. The privacy reminder is the last line of the document, where it is
    least likely to be read before sharing.
22. Error texts name old flags (`--baseline-track`, `--range-ms`).
23. In the headless milestone there are no screenshots. Then the
    directory holds a single file. Open question: keep the directory,
    or let the report be one Markdown file on standard output or at a
    given path, with the same no-overwrite rule.

What a stable JSON form must carry:

- Everything listed for the summary in `output-summary.md`.
- The run role of each selection (`profile`, `before`, `after`).
- The search text, if any, with the unnarrowed record count and
  weight.
- The top-leaf facts as integers: the first function's self weight,
  the sum over the first k, k itself, and the selection weight.
- Per hot function: rank, name, detail, self weight, inclusive weight.
  The applied row limit and the number of functions left out.
- Per hot function, its heaviest path: the path's self weight, the
  full list of frames as name and detail pairs (not cut to 4), and the
  number of other paths with self weight.
- Notes as raw strings, once per recording.
- Raw strings throughout, with no Markdown escaping. JSON string
  escaping is enough.
- Paths of any files written beside the document, and whether each
  was written.
