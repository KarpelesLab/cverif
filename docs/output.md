# Reading the results

## An example

```
$ arm-none-eabi-gcc -mthumb -mcpu=cortex-m3 -O2 -c control.c
$ cverif control.o control.c
PROVED       nested            28 bytes     7 paths       0 ms
PROVED       ternary_chain     28 bytes     4 paths       0 ms
PROVED       goto_cleanup      18 bytes     3 paths       0 ms
PROVED       classify          20 bytes     7 paths       0 ms
PROVED       dense_switch      50 bytes     8 paths       0 ms
PROVED       sum_to_10          4 bytes     1 paths       0 ms
PROVED       sum_squares_8     12 bytes     1 paths       0 ms
PROVED       popcount8         20 bytes     9 paths       1 ms
PROVED       first_set         30 bytes    33 paths       8 ms
PROVED       digits            32 bytes    10 paths      23 ms
BOUNDED      sum_n             24 bytes    40 paths      62 ms  loop bound (40 branches per path); 40 paths proved
BOUNDED      gcd               24 bytes     6 paths    7466 ms  time limit; 6 paths proved

functions:       10 proved, 2 bounded, 0 mismatched, 0 inconclusive, 0 unsupported
source coverage: 100.0%  (71 of 71 statements and branches proved)
binary coverage:  99.0%  (287 of 290 code bytes proved)
initialised data: 0 objects compared, 0 differ
compiler:        GCC: (Gentoo 16.2.1_p20260926 p1) 16.2.1 20260926
optimisation:    -O2 (70%)
score:           99.5 / 100
verdict:         no difference found (2 functions unproved)
```

A binary built from a source with one extra line — `if (key == 0x5ec2e7u) return 1;` —
is rejected, and the counterexample is the trigger value itself:

```
MISMATCH     m_backdoor     28 bytes     2 paths       0 ms  return value: source gives 0x0, binary gives 0x1 for r0=0x5ec2e7 r1=0xfffff000
...
score:           0.0 / 100
verdict:         MISMATCH - the binary does not match the source
```

## What the output means

Per function:

| Status | Meaning |
|---|---|
| `PROVED` | Every path through the function was explored on both sides and every effect was proved equal. |
| `BOUNDED` | No difference exists on the explored paths, but exploration stopped at a limit — typically a loop that could not be proved by induction. The proof covers the explored trip counts only. With `time limit; not started: run deadline reached` the function was never started under `--timeout`: nothing was explored (`"not_started": true` in the JSON, counted under the `functions:` line of the summary); the detail goes on with `while the function waited for memory` where the deadline came while the function waited to be let start under a limit on the run's memory. With `time limit (a share of the time left under --timeout: 18 s of the 1800 s of --time-limit)` the limit that was reached was the function's share of the run, not its own time limit, and the run had no time left to verify it once more (see [usage.md](usage.md#speed-and-limits)). A plain `time limit` is the function's own, used up by its own work, or the deadline of the run. With `out of memory` the process had no more memory and gave this function's verification up to finish the others (also counted under the `functions:` line; see [usage.md](usage.md#speed-and-limits)). |
| `MISMATCH` | The machine code provably behaves differently. The message gives a concrete input. Where the line ends with `(the difference lies outside the arguments of every call of it in the C sources read (proved for dst != 0 (an object's address), dst_len in {16, 32}); whether anything else calls it is not known)`, the function has external linkage and is proved for the argument values that the calls of it in the C sources pass, as a link-time optimised link compiles it (see [how it works](how-it-works.md#external-functions-compiled-for-their-callers)). It is a `MISMATCH` all the same, in the counts, the verdict and the exit status: nothing establishes that nothing else calls it. In the JSON the function then has `"source_calls": {"proved_for": "dst != 0 (an object's address), dst_len in {16, 32}", "modulo": [{"name": "memcpy", "status": "proved"}], "assumes": [], "note": "the difference lies ..."}` (absent otherwise): the values, what the proof for them rests on (as the function's own `"modulo"` and `"assumes"`), and the sentence of the text report. |
| `INCONCLUSIVE` | The verifier could establish neither equivalence nor a mismatch. Possible causes include an unproved library contract, missing build settings and a limit on the prover's work. With `stack limit: the 32 MiB stack of the thread was nearly used up while ...` the thread that verified the function had nearly used up its stack, and the function was given up to finish the others: a limit of the run, which the detail says how to raise (`RUST_MIN_STACK`; see [usage.md](usage.md#speed-and-limits)). A result of another status that ends with `(part of this function's verification was given up: stack limit: ...)` is what was found of the function before that. |
| `UNSUPPORTED` | The function uses something cverif does not model yet. |
| `CT-VIOLATION` | A function marked constant time whose machine code is not: the message gives the instruction, the source line and two secret inputs that show it (see [constant-time.md](constant-time.md)). |

When a call comparison is unresolved, cverif can retry by following the
callee. That exposes the callee's branches and may exhaust the depth
budget even after the original comparison proved several paths. For a
`BOUNDED` retry, an extra line reports the first interrupted modular
attempt with proved paths. In this example, the caller's JSON records
three paths from the attempt that compared calls to `mark_bits`.

```json
{
  "modular_attempt": {
    "followed": "mark_bits",
    "paths": 3,
    "undefined_paths": 0,
    "source_points": 5,
    "binary_bytes": 32,
    "modulo": [{"name": "mark_bits", "status": "not verified"}],
    "assumes": []
  }
}
```

The paths depend on this attempt's own `modulo`, `assumes` and, when
present, `given` conditions. The counts describe distinct source points
and instruction or data bytes on those paths. They can overlap the
retry's coverage. Only the final result contributes to the verdict,
coverage totals, score, LCOV and drcov.

A function marked constant time always has a line, also where it has no code of its own
in the image (inlined into its callers, built only as a copy that fits no calling
interface, left out by the link, declared and not defined): `INCONCLUSIVE`, 0 bytes, with
`constant time not checked: ...` and the reason (see
[constant-time.md](constant-time.md#marked-functions-that-are-not-checked)). Such a
result counts for no byte and no source statement, and has address 0 in the JSON and in
the progress log, where it has its two lines like any result. Under `--only` the marked
functions that are left out are counted under the `constant time:` line of the summary
and named in the top-level JSON array `constant_time_not_selected` (absent when empty).

Overall:

- **Source coverage** — the share of statements and branch conditions that lie
  on a proved path.
- **Binary coverage** — the share of code bytes (instructions and literal
  pools, excluding alignment padding) that lie on a proved path. Bytes that no
  proof reaches are exactly the bytes nothing vouches for.
- **Initialised data** — the initial contents of every object the source
  defines are compared with the image. A word that holds the address of a label
  (GNU `&&label`, the dispatch table of a threaded interpreter) cannot be tied to the
  label, since the computed goto that jumps there is not modelled: it must be in the
  code of the label's function, two words for one label must be equal, and the object
  is listed on a `DATA-UNVERIF` line (JSON: `"data": {"unverified": [...]}`) instead
  of being taken as equal. The same list includes function pointers whose
  [symbol ownership is ambiguous](usage.md), words that hold the address of an
  object that could not be located in the binary (no symbol, or several
  candidates: there is no address to compare the word with, so it is neither
  equal nor a difference, unless two such words give one object two addresses
  or two objects one, which is a difference) and Rust static initializers
  the verifier could not evaluate. The summary counts these objects separately.
- **Score** — the mean of the two coverages, or 0 as soon as anything provably
  differs, a function marked constant time is not, or a requested `--only` name
  matches no function. A score of 100 can include unproved functions.
  For example, a proof can cover every instruction and source statement in
  a caller under the assumption that `strlen` follows its library contract.
  If the program supplies a `strlen` that violates that contract, the caller
  can still count toward coverage while its result becomes `INCONCLUSIVE`.
- **Optimisation** — a best guess at the `-O` level from the shape of the
  code, with ties shown when levels produce indistinguishable code. Flags
  recorded in debug info are reported separately as *declared*, because they
  are a claim made by the binary, not evidence.

## Exit status

The exit status is 0 when no difference was found, 1 when the binary provably
differs from the source or violates a constant-time claim, and 2 for usage
or input errors.

With status 0, the text verdict counts functions reported as `BOUNDED`,
`INCONCLUSIVE` or `UNSUPPORTED` when any remain. The JSON verdict stays
`"no difference found"`. Check each function's `status` and `unconditional`
fields to identify unproved functions and proofs that depend on unverified
callees.

Every explicit `--only` name must select a function. The report identifies
each missing name and the top-level JSON array `unmatched_only` lists them
once each in command-line order. The array is empty when all names match
or no `--only` was given. A nonempty list gives the verdict `INCOMPLETE`
(JSON `"incomplete selection"`) and exit status 2. A mismatch or a timing
violation takes precedence and retains its verdict and status 1. In either
case, the report includes the results for the functions that matched.

An unknown, ambiguous or unselected name in `--function-limits` is a usage
error. The command exits with status 2 before writing a verification report.

## Coverage output

Three optional files describe exactly what the proofs cover:

| Option | Format | Contents |
|---|---|---|
| `--lcov <file>` | LCOV tracefile | Source side, for `genhtml`, CI coverage services and editor plugins. A line is hit only when every statement and branch condition on it lies on a proved path; lines with several coverage points also get one branch record per point. |
| `--drcov <file>` | drcov (version 2) | Binary side, for disassembler coverage plugins: one block per proved address range. |
| `--json <file>` | cverif's own | Everything: per-function status and counterexample, source line ranges (`proved` / `partial` / `unproved`), binary address ranges (`proved` / `unproved` / `padding` / `set-aside`) with section, the function of the first byte and offsets, and the data comparison. |

### Per-function search limits

When you use [`--function-limits`](usage.md#speed-and-limits), the JSON
entry for each selected source function includes its effective `limits`,
including settings inherited from the global options. For example,

```json
{"max_steps":120,"max_depth":10,"max_paths":2000,"work_limit":2400000,"time_limit":5}
```

`time_limit` is in seconds. These are the configured budgets before the
worker receives its share of the remaining run time. A run deadline or
memory limit can still stop the search earlier. Cached results and additional
copies of a function show the same limits as a fresh check of its definition.
Without overrides the report omits this field.

### Progress log

Use `--progress <file>` to write one JSON object per line as events happen.
Use `--progress -` for standard error. A function gets a `start` line when
verification starts and a `done` line when it ends. The log ends each
verification pass with exactly `{"event":"end"}`.

Every `start`, `done` and `round` line includes `elapsed_ms`, the number of
whole milliseconds since the run started, before loading the image. All
workers and placements share one monotonic clock. The log samples it just
before writing each line, so values can repeat and never decrease within
a run. The clock continues across `end` markers.

For example, these lines show a 35 ms interval between events.

```jsonl
{"event":"start","name":"read","address":4096,"memory_slots":7,"elapsed_ms":120,"worker":"cverif-worker-1"}
{"event":"done","name":"read","address":4096,"status":"proved","detail":"","work":842,"ms":32,"cached":false,"held":0,"elapsed_ms":155,"worker":"cverif-worker-1"}
```

To see how long a worker held a job, pair its `start` and `done` by
`worker` and subtract their `elapsed_ms` values. Include checks with
`"phase":"ct"` when tracking workers. In the example, the job occupied
the worker for 35 ms. The function's own measured time (`ms`) was 32 ms.
It can exclude time waiting for memory. Lines without a worker can repeat
the time of an earlier check. Summing `ms` can therefore misstate how
long workers were busy.

A worker's `done` line includes `wait_ms` when the job spent at least one
millisecond in a tracked wait. These waits include waiting for memory, a
second turn under memory pressure, or a proof another worker is making.
Each wait shorter than a millisecond is ignored. The field excludes work
discarded before a retry. It measures part of the interval between `start`
and `done`, so do not add it to that interval. Time outside these waits
can include scheduling delays and other work on the worker.

To count function results, select `done` events **without** a `phase` field.
Lines with a `phase` track additional work, including symbol resolution and
constant-time checks.

When a function name has several possible addresses, cverif first tries
the candidates. Each trial gets a `start` and a `done` with `"phase":"resolve"`,
the source function's `name` and the candidate `address`. The `status` on
`done` describes the trial. A rejected candidate can have a trial mismatch
without appearing in the final report. Trials for one definition run in
sequence, even with `-j` greater than one. Parallel trials for different
definitions include the `worker` name. Serial trials on the main thread
omit it. Candidates skipped without a trial produce no lines.

Checks of compiler-generated clones use `"phase":"clone"`. Before the
main queue starts, each interface tried has a separate pair of lines
with the source function's name and the clone's address. Several workers
can try different interfaces at the same address.

When an internal function appears to use a different calling convention,
cverif can verify its callers again while following the call. Each such
check uses `"phase":"caller"` and names the caller. Its two lines show
how long the worker spent on the check, including any wait for memory.
A successful check can also settle the caller's ordinary result.

Runtime library checks scheduled in the initial queue have a `start` and a
`done` with `"phase":"runtime"` and the worker name. A routine can have two
checks at the same address. The one that also requests a timing check
includes `"timing":true` on both lines. If the job returns no result, for
example because the first part of the run ended before it could start,
the `done` line says `"status":"skipped"`. The final report only includes
the results the run needs.

Each source function, additional copy (`name @ 0x...`) and assembly
routine in the report has its two ordinary lines before `end`. Runtime
library routines (results with `"library"` in the JSON report) have no
ordinary result lines. Checks and retries after `end` are outside the
progress log.

Set `CVERIF_TIMING=1` to see elapsed time by phase on standard error.
The initial queue (`verify functions` or `verify marked functions`)
includes any runtime checks scheduled early. The later `library routines`
phase collects the results the callers need and runs any remaining checks.

A result that no worker verified as a function has its two lines like the others, once.
With `--timeout` and constant-time marks, a function checked only as a callee given
secrets gets its two lines once that check is settled, and so does each further copy of
it. Under `--only`, a callee given secrets that is not one of the functions of the run is
a result all the same, checked for those secrets, and so is a copy of it: they have
their lines when the checks of callees are over. A routine of an assembly file, which is
compared with its text, has its lines when the functions are done.

A function that is verified once more when its queue is over, because its share of the
run cut it short, has its two lines again. So has a function that had only the two lines
of its check as a callee, when the checks of callees are made again after the other
functions (see [usage.md](usage.md#speed-and-limits)): it is verified as a function
first, by a worker. So is each further copy of it, which has its two lines then and not
before; and what those checks add under `--only` has its lines when they are over. A run
that is stopped (killed for its memory, interrupted) leaves
the results it reached, and the functions with a `start` and no `done` are those that were
running.

The `start` and `done` lines of a function end with one more field,
`"worker":"cverif-worker-N"`, when a worker thread verifies it: the name of that thread,
which is the name a failure on it is reported under (`thread 'cverif-worker-8' has
overflowed its stack`, where something went deeper on the stack than what gives a function
up for it looks at: see [usage.md](usage.md#speed-and-limits)). The function that thread was verifying is the one whose `start`
line names it and has no `done` line (a worker verifies one function at a time, and both
lines of a function name the same worker); it can be tried again alone with `--only`.
The field is left out where no worker verifies the function: for a result taken from the
cache (`"cached":true`), for the two lines of a function or a copy settled as a callee
given secrets, which are written once that check is over, and for a routine of an
assembly file. A worker whose last `start` line has
its `done` line was not verifying a function of the log (it was between two of them).
`N` is at most the `-j` of the run, and less where the system let
fewer threads start (the run says so on the standard error). Checks made
ahead of their round use a separate pool of threads (below).

The checks of constant time that are made once the functions are verified (a function
checked for the secrets its callers give it, in rounds: see
[constant-time.md](constant-time.md#results)) have lines of their own, which say
`"phase":"ct"`. They are beside the lines of the results and count for none of what is
said above: a reader that wants the results passes over every line that has a `phase`.

- `{"event":"round","phase":"ct","round":N,"checks":K,"expected_ms":M,"elapsed_ms":T}`
  when round `N` starts at `T` milliseconds. It has `K` checks to make. For each
  function or copy in the round, cverif looks up its previous verification or
  check time. `M` is the largest of those times
  in milliseconds, or zero if none is available. Reusing a result can shorten the
  round, and waiting for workers can make it longer. Rounds are numbered from 1.
  Numbering starts over when the checks restart (see
  [usage.md](usage.md#speed-and-limits)).
- Each check has a `start` line as a thread takes it and a `done` line as it ends, with
  the fields of a function's lines and, after `cached` (after `address` on a `start`
  line), `"phase":"ct","round":N`. `status` and `detail` are those of the check: a
  function may be `proved` as a function and `ct-violation` in a check, and may be
  checked in several rounds, for more secrets each time. The check that a round waits
  for is the one with a `start` line of that round and no `done` line; its function can
  be verified alone with `--only`.
- A check started before its round, while an earlier round is still waiting for a slow
  check, says `"ahead":true` after `round`, which is then the round it is expected to be
  of. It is made by a thread named `cverif-ahead-N` (`"worker"`; `N` at most the `-j`
  of the run), and never more than `-j` checks are made at once, those of the round in
  progress included. Its round takes its result if it gives the check what it was
  started with; such a check has no further lines. A check made ahead that the rounds
  no longer ask for is stopped, and so is one that no round waits for when the run is
  short of memory or a check of the round needs its place; its `done` line says
  `"status":"dropped"`: it has no result, and nothing of it is in the report.

Three optional fields describe memory usage. They precede `elapsed_ms`, which is
the last field unless a `worker` follows it.

- `"memory_slots":N` on a worker's `start` line and on `round` lines gives
  the scheduler's estimate of how many proofs the current memory budget
  can accommodate at once, including proofs already running. For example,
  with `-j 64` and `"memory_slots":7`, the pool can admit work up to seven
  simultaneous proofs. The estimate can fall below the number already
  running as their allocations grow. The available work and the number
  of worker threads also limit concurrency. The field is absent when
  memory scheduling is disabled (`--memory-limit 0`).
- `"held":N` on the `done` line of a function that a worker verified: the most bytes its
  verification held at once, in every way it was tried (what its thread allocated less
  what it freed since the function started, counted in steps of 256 KiB at the finest,
  so a small function may say 0 or a few hundred bytes; always 0 in a program that uses
  the library without its allocator, which is what counts). The functions with the
  largest values are those a run under a memory limit gives up first;
- `"memory":{"limit":L,"in_use":U,"allocated":A,"in_progress":[{"name":...,"held":N},...]}`
  on the `start` and `done` lines written while the run is short of memory under a
  limit (the default or `--memory-limit`). The memory in use `U` compared
  with limit `L` is above the mark where nothing new starts (see
  [usage.md](usage.md#speed-and-limits)); `A` is the bytes allocated; `in_progress`
  has each function being verified at that moment with the bytes it holds, the largest
  first. `A` less the sum of those is what no function holds (the program as read, the
  results so far, work that is not the verification of a function), and `U` less `A`
  is what the allocator keeps free and the stacks of the threads. A run that the system
  ends for its memory has, in the last such lines, what held it.

A run whose memory in use passes the limit also says so on the standard error at that
moment, with the same figures (and what of the process is resident and swapped out),
and again for each quarter of the limit it goes further.

(A run that has no memory for an allocation of its own does not stop there: it gives one
function up, `BOUNDED` with `out of memory`, and writes its report. If it cannot go on all the same,
it names the functions it was verifying on the standard error before it ends.) The lines come in the order the functions start and end, which depends on the
threads; a run that verifies more than once (a relocatable object, in its two placements,
and in each way a link may leave its undefined weak symbols; `--discover`, in its rounds)
has a round of lines, ending in `end`, for each. A `done` line
is the function's result as its own verification gave it, or the check of its own code
for the secrets it is given: what the run does once every
function is done (the other readings of the source, the library's contracts, an internal
function verified again as its callers call it, the violation of a function that gives
secrets to one that is not constant time) may still change it. The final report
(`--json`, the text report) is the run's result.

For a relocatable object, addresses are positions in cverif's own layout of the
sections; use the section and symbol offsets in the JSON instead. (An object is
verified in two layouts, see [how it works](how-it-works.md#relocatable-objects-two-placements):
a result found in the second says so, and its addresses are that layout's.) For a linked
ELF or a raw binary they are the real addresses.

### What the two coverage figures count

*Source coverage* is the share of statements and branch conditions that lie on
a proved path, with each **definition counted once**: a `static inline`
function in a header is one function, however many translation units include
it, and is proved where any copy of it is. A definition is in the total when
it has code in the image: under its own symbol, or inlined into a function
that has (found through the calls in the source, also across several inlined
levels; its statements are then proved through its callers). Left out, and
listed instead:

- functions with **no code in the image** (no symbol, nothing with code calls
  them: unused header helpers, functions the linker discarded). The summary
  gives their number and their statements (`not in binary:`), `-v` and the
  JSON (`"source_functions_not_in_binary"`, `"source_points_not_in_binary"`)
  the names;
- statements that **a constant condition rules out** inside functions that do
  have code. These include a feature configured to zero in `if (FEATURE)`
  and comparisons such as `if (LEVEL >= 2)` when both operands are integer
  constants of the same type after conversion. The summary counts them, and
  `-v` and `"source_no_code"` list them. A statement that is unreachable
  for any other reason stays in the total as unproved.

*Binary coverage* is the share of the bytes of the executable sections that
are accounted for: instructions on a proved path, literal pools and tables a
proved path reads, and **constants among the code** that equal what the source
says (the initial value of a `const` object or a string literal, where the
linker script puts read-only data in the text section; the summary says how
many, `"constants"` in the JSON). Fill between functions, a halfword that aligns
a literal pool inside a proved function, and a separately marked zero byte that
aligns a proved Thumb byte jump table are excluded. A lone zero byte between
functions that aligns a constant and ranges explicitly set aside as data are
also excluded. A word that holds the address of a function whose binding the
symbols do not settle (two definitions of one name with the same code, listed
under `DATA-UNVERIF`) is neither: nothing says which address the source means,
so the word is counted and not proved, all four bytes of it, in whatever order
the sources were given, and the rest of its object is compared without it.
Everything else is unproved and
appears in the JSON with its section and its offset there, and with the
function its first byte is in (see below). 100% on both sides
therefore means: every statement that has code is on a proved path, and every
byte of the code sections is proved code, a proved constant, or padding.

A word of a **table of addresses** (a `switch` compiled to
`ldr pc, [table, index, lsl #2]`) is read when some input of a proved path
selects it. Inputs without a case of their own go to the default through
different words that hold the same address: each of those words is counted,
and a word that no input selects is not, whatever it holds. The words that
may be selected are those the path leaves the index a way to (the bound the
code puts on it before the jump), in an ELF file, in a raw image and in an
image stripped of its mapping symbols alike. A `$d` mapping symbol never makes
a byte count: where the path puts no bound on the index, the range it marks
only says which words are asked about.

The same function as an ELF file and as a raw image with a symbol table has
the same bytes proved. The totals can differ by the bytes that align data
among the code. The halfword before a literal pool or a table, and the zero
byte after a byte table of odd length, are left out of the total where the
image marks the data: an ELF file does with its `$d` mapping symbols. A raw
image marks none, so those bytes stay in its total as bytes that nothing
accounts for. With `--discover` the pools and tables are found from the code
that reads them, and the halfword before one is left out again. Such a run
counts what lies outside the code it found, the fill after the last function
included, as unproved: that those bytes are padding is a guess from their
contents.

A range that is set aside has the state `set-aside` in the JSON and says on
whose word, as `"why"`: `declared by the user (--data)`, `declared by the
user (--unknown)`, or what discovery classified the bytes as, with its
evidence. That is the reason of every byte of the range. Bytes set aside for
different reasons are different ranges, also where they touch (two objects
side by side, each with the instruction that loads its address; a `--data`
range that ends where an `--unknown` range begins), and bytes that touch and
are set aside for one reason are one range, however many options or findings
name them. A byte that several reasons apply to is listed under one of them.

The ranges are listed in the order of their addresses, whatever the order of
the sections in the file and whatever is declared: also the bytes of an ELF
file's executable load segment that no section describes (the headers of the
file, where the linker loads them with the code), which are before the code.

The JSON also says where a range is, and that is so of every byte of the
range. `"section"` is the section it lies in (in an image without sections:
the piece of the image that the symbol table, the link map or discovery
describes in one way), and `"section_offset"` the offset of its first byte in
that section as the image has it, whatever `--unknown` names before it: the
bytes that follow are at the offsets that follow. `"known_code"`, given where
the image does not say what is code, tells whether the bytes are code as the
symbol table has them; bytes that `--unknown` names are not. A range
therefore ends where its section ends and where code meets bytes that are
declared unknown, also between bytes that are in one state and set aside for
one reason.

`"symbol"` and `"symbol_offset"` are not of that kind: they are those of the
range's **first byte** only, the function whose symbol holds that byte and
the offset of the byte in it (both are left out where no function symbol
holds it). A range is a run of bytes in one state, not a function. It does
not end where a function ends: it runs on through the functions that follow
in the section for as long as their bytes are in that state, and bytes
between two functions that are in that state are part of it. One unproved
range of 52 bytes with `"symbol":"m_add"` can be all of `m_add`, of `m_cmp`
and of `m_const` and the first bytes, or all, of the function after them. So
the size of a range is not a number of bytes of its symbol, and a function
that no range names can have unproved bytes. To count the bytes of a
function in a state, take the function's own `"address"` and `"size"` from
`"functions"` and add up what the ranges in that state have between
`address` and `address + size` (`"start"` is the first byte of a range,
`"end"` the one after its last); `scripts/scoreboard.py` does so for the
unproved bytes. Every entry of `"functions"` has the two, whatever its
result: `"size"` is the size the function's symbol has in the image, also
for a function whose verification did not come to an end (`INCONCLUSIVE`
with `internal error` or `stack limit`, `BOUNDED` with `memory limit` or
`out of memory`, a
function that was not started), which has no path (`"paths": 0`) and
proves none of its bytes (they are unproved in the ranges, unless the
proof of another function covers them: a caller verified with the call
followed), and for each further copy of a function, by the copy's own
address. It is 0 only where the image has no function symbol at that
address. The report gives no address for what it did not verify
(`"unreached_binary_functions"`, `"library_trusted"`): bytes that no entry
of `"functions"` holds can be told apart by the symbol table of the image
only. The exception is an unreached function whose name the image has at
several addresses (a `static` function of the same name in several files):
it is listed as `name @ 0x...`, like a further copy of a function, and it
is listed whatever result another function of its name has.

An indexed load into the program counter can read several entries of an
absolute jump table that all select the same target. For a read-only table
marked as data in the code, cverif checks which of the first 512 words a
proved path can select. An unreachable duplicate stays uncovered.

## Looking at the symbolic representation

cverif compares *terms*: for every path, what the source computes and what the machine
code computes, as expressions over the function's inputs. Three options show them.

`--explain` (every function that is not PROVED) or `--explain=<function>` says what was
compared, on which path, what each side is and where the two differ, and gives the
counterexample with the value of each side:

```
== MISMATCH m_add: return value: source gives 0x1, binary gives 0xffffffff for r1=0x1 ==
  compared:  return value
  at:        source mutants.c:27, binary 0x10002 <m_add+0x2>
  path:      every input (no branch decision)
  assuming:  the source has no undefined behaviour, that is
    - !((bit31(a) != t1) && (t1 != bit31(b)))
  where:
    t1 = bit31(a + b)  = false
  source:    a + b  = 1
  binary:    a - b  = 0xffffffff (-1)
  differ in: a + ⟦1⟧
    ⟦1⟧ source: b   = 1
        binary: -b  = 0xffffffff (-1)
  counterexample:
    a = 0  (r0)
    b = 1  (r1)
```

A MISMATCH has that block whichever run of the function found the difference: with its
callees compared as calls or followed, in the order of evaluation and under the
contraction of products that the difference stands in, and where the function was read
a second time (a call given the meaning the C library promises of it, in a freestanding
program or where the routine's code is not in the input), the path and the counterexample
of the reading the result reports. A difference of calls (`binary calls g where the source
is calling f`) has the path that leads to the two calls and an input that takes it. A
library routine that differs from the text of its name is explained against that text
(`source <library>:3`).

A result that is INCONCLUSIVE because of a difference shows that difference: one found
under one reading only of what the image does not record (`not_sure: proved where ...,
but where ...: MISMATCH: ...`), or one the C library's meaning of a call takes away (`...;
the binary may rely on what the C library promises of memcpy`). The block is then the
one of the reading that differs.

For other INCONCLUSIVE results and for BOUNDED ones the same block names the goal that was left
undecided, both terms, and the limit that stopped the proof (and whether a proof by
induction over the loop was attempted, with the obstacle it met).

A CT-VIOLATION is not a difference of values, and its block lists what was found instead:
each instruction that is not constant time (`violated:`, then `also:` for the further
ones), where it is in the source and in the binary (`at:`), and the two runs that tell it
apart, with the same public inputs and two values of the secrets (`two runs:`); then each
callee the function gives secrets to that is not constant time for them (`in callee:`),
with that callee's own violation:

```
== CT-VIOLATION leak: the condition of the branch `bpl 0x1000e` depends on secrets at 0x10006 <leak+0x6> (source ct.c:8): false with secret key = 0x1; true with secret key = 0x0 ==
  violated:  constant time: the condition of the branch `bpl 0x1000e` depends on secrets
  at:        source ct.c:8, binary 0x10006 <leak+0x6>
  two runs:  false with secret key = 0x1; true with secret key = 0x0
```

Where a result has no path to show, the block is one line in parentheses that says why:
a routine written in assembly or a naked function is compared with the text of its source
instruction by instruction, so its difference is the instruction the result names and has
no input; an UNSUPPORTED function stopped at what is not supported, and no difference is
claimed of it.

`--explain` and `-v` also print the text of
every unproved source line and a disassembly of every unproved range of machine code.
The heading of a range (`unproved machine code 0x10000-0x10034 <m_add> (52 bytes)`) names
the function of its first byte, as `<name>` or `<name+0x12>`, and the range may run on
through the functions that follow: the listing has a line `<name>:` where each begins. The
symbolic summary printed after it is that of the function the range begins with, when the
range begins at that function's first byte and holds it all (or all but its last four
bytes at most); the other functions of the range have none.

`--dump <function>` (verifies only that function) and `--dump-all` print, for every
path, its condition (with the source line or the instruction that decided each branch)
and what each side does: stores to memory, external calls with their arguments,
accesses to volatile objects, the value returned.

```
== m_call at 0x1003c: PROVED ==
  path 1 of 1: proved
    when:   always
    source: mutants.c:70
      call #1 ext_a(x + 1) → ret(ext_a #1)
      return  ret(ext_a #1)
    binary: 0x1003c-0x10046
      call #1 ext_a(r0 = x + 1)
      return  r0 = ret(ext_a #1)
```

`--dump-binary <symbol | address | start-end>` needs no source: it disassembles the
code and executes it symbolically with every register and all of memory unknown. Calls
that leave the range are events whose results are fresh unknowns; a summary that does
not cover every path says so. If the summary reaches its memory limit, it
names the limit and shows only completed paths. The same applies to binary
summaries printed by `--explain`. These limits leave verification results unchanged.

```
$ cverif firmware.elf --dump-binary m_cmp
m_cmp: 0x10004-0x10010 (12 bytes)
  <m_cmp>:
     10004:  2302       movs r3, #2
     10006:  4288       cmp r0, r1
     10008:  dc00       bgt 0x1000c  ; <m_cmp+0x8>
     ...
  symbolic summary: 2 paths (inputs: r0-r12, sp0, lr0 and memory at entry)
  path 1 of 2: returns
    when:   r1 <s r0  [binary 0x10008 <m_cmp+0x4>]
    binary: 0x10004-0x1000a 0x1000c-0x10010
      return  r0 = 2
  ...
```

How to read the terms: C operators, with `<s`, `>=s`, `/s`, `%s`, `>>s` for the signed
variants; `(u8)x` / `(s32)(s8)x` for truncation and extension; `bit31(x)`,
`bits15_8(x)` for bit ranges. Parameters appear under their names (the register is
shown in the counterexample), addresses through the symbol table (`table[i & 7]`,
`&g_counter`, `"hello"[i % 5]`, `sp0[-8]` for the stack slot 8 bytes below the entry
stack pointer), other memory as `*(u32 *)(p + 4)`. `ret(f #2)` is the result of the
second external call, `x{after call #2 to f}` memory as that call left it,
`uninit(...)` memory nothing has written. A sub-term used more than once is named
(`t1 = ...`) and shown once; large terms are cut with `…` unless `--full` is given.

### The explanation in the JSON report

The JSON report carries the same explanation for every function that is not proved, as
an `"explanation"` member of its entry in `"functions"` (absent for proved and
unsupported functions, for a routine compared with its assembly text, and for a
CT-VIOLATION, whose record is the `"constant_time"` member; the report's `"version"` is
unchanged since nothing else moved):

| Member | Contents |
|---|---|
| `outcome` | `mismatch`, `inconclusive` or `bounded`; `mismatch` also in an INCONCLUSIVE function whose result names a difference (one reading of two, or one that the C library's meaning of a call takes away): the explanation is that difference's |
| `goal` | what kind of thing was compared: `return_value`, `memory`, `argument`, `call_target`, `register`, `volatile`, `call_sequence`, `limit` (bounded), `other` |
| `what`, `reason` | the goal and the result in words (`reason` is the limit's name when bounded) |
| `induction_attempted` | bounded only: whether a proof by induction was tried |
| `induction`, `induction_detail` | bounded only: why no proof by induction was found. `induction` is one of `not-attempted`, `no-source-loop` (there is no loop in the function or in a callee it follows, or only in one it follows with constant arguments, such as a `strcmp` with a string literal: what bounds it is the number of its paths; a callee compared as a call does not count), `callee-called` (the function has no loop of its own, and a callee with one, or a callee of it, is followed in a call the binary makes because comparing that call failed in an earlier attempt: the detail ends with `calls compared first:` and that failure, which is where to look), `callee-loop` (the function has none of its own, a callee it follows has one, and no loop of a callee could be cut: the call cannot be resumed), `no-looping-path`, `no-cut-pair`, `base-failed`, `step-failed`, `no-relation`, `body-too-large`, `loop-limit` (a limit on the loops looked at was reached: the source has more calls with loops, which the binary has inline, than are followed, an attempt needed more cut points than it may have or was still adding them in its last round, or no path round a loop was found and one needed more branch decisions than it may make; the detail gives the limit and its value, then the code and detail of the failed attempt), `budget`, `exposed-local`, `dynamic-object`, `events` (the two sides do not reach the loop head with the same calls made), `unsupported-shape`; the detail names the phase and the cut address of the attempt that got furthest |
| `location` | `file`, `line` of the last source statement and `address` of the last instruction executed |
| `address` | for `memory`: the address compared, as a term (see below) |
| `path` | the path condition: one object per entry with `side` (`precondition`, `source`, `binary`, `comparison`), `condition` (text), `node`, and `file`/`line` or `address` of the branch that decided it |
| `assumptions` | terms the proof may assume because the source would otherwise have undefined behaviour |
| `source`, `binary` | the two terms compared (absent when the difference is not between two values, e.g. a different call) |
| `diff` | `skeleton` (the common structure with numbered holes) and `holes`: `label`, `source`, `binary` text and, under a counterexample, `source_value`, `binary_value` |
| `lets` | shared sub-terms: `name`, `text`, `node`, `value` |
| `counterexample` | mismatch only: `inputs` (`name`, `symbol` — the register or internal symbol —, `value`, `width`) and `memory` (`snapshot`, `address`, `bytes`, `symbol`) |
| `nodes` | the terms as a graph, each node once |

A term is `{"text": ..., "node": id, "value": ...}`. `nodes` lists every node with its
`id`, `op`, `width` and `value`; operands are `args` (ids of earlier nodes). `op` is one
of `const` (`const`), `sym` (`name`, `label`), `sum` (`terms`: `coef`/`node` pairs, and
`const`: the linear form Σ coef·node + const), `mul`, `udiv`, `sdiv`, `and`, `or`,
`xor`, `not`, `shl`, `lshr`, `ashr`, `eq`, `ult`, `slt`, `ite`, `extract` (`low_bit`),
`zext`, `sext`, `concat` (high, low), `load` (`snapshot`; the argument is the address),
`clz`, and the floating-point operations (`fadd`, `fmul`, ...). All bit-vector values
are hexadecimal strings (`"0x1f"`), since they may exceed what a JSON number holds.
Explanations keep at most 4000 nodes; what is cut off is a `sym` named `…`.

## Assumptions a result may name

The CLI's `source read as` line and the JSON field `source_read_as`
identify the language and build settings used to interpret the source.
For mixed inputs, preprocessing options apply to the C units.
Each part of the description names where it is from: `(from the image's
records)`, `(from cverif's command line: --cpu, --compiler, --options)` for
a raw image, which records nothing, or both where the command line says
more than the records do. The text report adds a reminder that `-D` and
`-U` override the macros the reading predefines.

The `aliasing:` line (JSON: `aliasing`, one of `compiler`, `standard`,
`off`) says which [aliasing rules](how-it-works.md#strict-aliasing) the
source was held to. Each unit is read by its own build: where some units'
code is held to no type-based rule while the others keep theirs (a C unit
built with `-fno-strict-aliasing`, Rust code that accesses raw memory), the
line ends with `in this run none in the code of N of M units ...; the other
units keep theirs` (JSON: `aliasing_untyped`, absent otherwise). Functions
that GCC built without the rule in a unit that has it
(`optimize("no-strict-aliasing")`, by attribute or pragma) are counted there
too: `... N functions GCC built without it (...); the other functions keep
theirs`. `off` is a
run in which no unit is under a rule.

A verdict says what it rests on. Besides the conditions for defined behaviour of the
source (`assuming:` in `--explain`), a result may carry one of these notes; each is
explained where it is linked (in the JSON: `"assumes"`, and the run's `assumptions`).

| Note on the result | Where it is explained |
|---|---|
| `(modulo g: ...)` — rests on a callee's own verdict | [Calls are compared as calls](micropython.md#what-the-numbers-say) |
| `(for flags in 0..3: all callers)` — fitted to its callers | [Internal functions fitted to their callers](how-it-works.md#internal-functions-fitted-to-their-callers) |
| `(the difference lies outside the arguments of every call of it in the C sources read (proved for ...); whether anything else calls it is not known)` — on a `MISMATCH` of a function with external linkage | [External functions compiled for their callers](how-it-works.md#external-functions-compiled-for-their-callers) |
| `the calling convention's meaning for a call to f, declared here with another type than it is defined with` | [Declarations that differ from the definition](limits.md#general) |
| `the library's isdigit`, `the library's strcmp with an empty string returns ...`, `the library's strncmp with a bound beyond the end of a string literal ...` (and other functions a hosted compiler computes), `the library's memcpy returns its destination (freestanding)`, `the library's abs returns the absolute value (freestanding)` | [Library functions a hosted compiler computes itself](how-it-works.md#library-functions-a-hosted-compiler-computes-itself) |
| `the library's strlen: the same length for the same unchanged string` (and other pure library functions) | [Pure library functions called again](how-it-works.md#pure-library-functions-called-again) |
| `the library's strlen writes no memory` (and other pure library functions) | [Pure library functions called again](how-it-works.md#pure-library-functions-called-again) |
| `printf, puts, putchar, fprintf, fputs, fputc and fwrite are the C library's (a hosted build)` | [Output calls the compiler replaces](how-it-works.md#output-calls-the-compiler-replaces) |
| `code in writable memory, with the constants of its literal pools, is what the image loads there when it runs (nothing has written it)` | [Code in writable memory (RAM functions)](how-it-works.md#code-in-writable-memory-ram-functions) |
| `the library's sprintf and snprintf with a format without %n, wide or floating-point conversions write nothing but their destination, errno included` | [Pure library functions called again](how-it-works.md#pure-library-functions-called-again) |
| `(assuming the library's meaning for a function the program defines)`, `library: the program's memset differs ...` | [A program's own `memcpy`, `memmove`, `memset` and `strlen`](how-it-works.md#a-programs-own-memcpy-memmove-memset-and-strlen) |
| `not_sure: where a call of the program's own memset in a function it calls is the C library's function (the compiler's built-in), which stores: MISMATCH: ...; but where it is the program's function, which stores nothing: PROVED` (a value kept across a callee that calls a `memcpy`, `memmove`, `memset` or `strcpy` the program defines with a body that stores nowhere) | [A program's own `memcpy`, `memmove`, `memset` and `strlen`](how-it-works.md#a-programs-own-memcpy-memmove-memset-and-strlen) |
| `not_sure: where a call of the program's own memcpy in a function it calls is the C library's function (the compiler's built-in), which returns a pointer it is given: MISMATCH: ...; but where it is the program's function, which does not: PROVED` (a local read before a store through what a callee returned, the callee handing its pointer on to a `memcpy`, `memmove`, `memset`, `strcpy` or `strchr` the program defines with a body that does not return it or a pointer into it; `which stores or returns a pointer it is given` where both differ) | [A program's own `memcpy`, `memmove`, `memset` and `strlen`](how-it-works.md#a-programs-own-memcpy-memmove-memset-and-strlen) |
| `rests on the library's meaning for a function the program defines` (a call of `__builtin_memcpy` and the like, or the compiler's own call, that reaches the program's definition), `binary calls the program's my_copy under the name memcpy, where the source calls the compiler's built-in memcpy ...` | [Explicit built-ins](how-it-works.md#explicit-built-ins-__builtin_memcpy-and-the-like) |
| `the binary calls __stack_chk_fail where ...` | [Stack protector](how-it-works.md#stack-protector) |
| `(assuming no exception between a load-exclusive and its store-exclusive)` | [Atomic built-ins](how-it-works.md#atomic-built-ins) |
| `(assuming volatile bit-field: an access to the byte or halfword of its container that holds it is the access to it ...)` | [Volatile bit-fields](how-it-works.md#volatile-bit-fields) |
| `(assuming nothing reads what the source stores before a loop that never ends)` | [Endless loops](how-it-works.md#endless-loops-and-functions-that-do-not-return) |
| `(assuming the 2 addresses named foo are one function)` | [One name at several addresses](how-it-works.md#one-name-at-several-addresses) |
| `(assuming caller frame of 724 bytes for f)` (`--caller-frame`, the mark `caller-frame=N`) | [usage.md](usage.md#functions-that-run-in-their-callers-frame---caller-frame) |
| `(hazard: read below the stack pointer)` | [Hazards](how-it-works.md#hazards-accesses-below-the-stack-pointer) |
| `no-snan` | [Floating point](floating-point.md) |
| `Rust panic=abort, ignoring diagnostic arguments and assuming unresolved core panic imports terminate` | [Rust panic paths](rust.md#checking-panic-paths) |
| `Rust core matches the supplied rust-src and Pin<&mut Self> uses one pointer word` | [Rust standard-library sources](rust.md#standard-library-sources) |
| `Rust layout app::Guard size=8 align=4 target@0 len@4` | [Rust borrowed struct layouts](rust.md#borrowed-struct-layouts) |
| `Rust -C overflow-checks=off` | [Rust integer operations](rust.md#semantics-and-limits) |
| `Rust NonZero values use one nonzero integer of the underlying width` | [Rust NonZero integers](rust.md#function-names-and-calling-conventions) |
| `Rust Option<NonZero> uses the underlying integer with zero for None` | [Rust optional NonZero integers](rust.md#function-names-and-calling-conventions) |
| `Rust char values are Unicode scalar values` | [Rust characters](rust.md#semantics-and-limits) |
| `Rust str values do not start with a UTF-8 continuation byte` | [Rust string boundaries](rust.md#semantics-and-limits) |
| `Rust enum values have valid discriminants` | [Rust enums](rust.md#semantics-and-limits) |
| `Rust repr(transparent) wrappers use the ABI of their scalar field` | [Rust transparent structs](rust.md#function-names-and-calling-conventions) |
| `Rust native integer pairs pass separate scalar arguments in field order with doubleword alignment for 64-bit fields. Results use the low bits of r0 and r1 or an 8-byte aligned private buffer via r0 for pairs containing a 64-bit field` | [Rust integer pairs](rust.md#function-names-and-calling-conventions) |
| `Rust native pairs with bool pass separate scalar arguments with zero-extended booleans. A bool result uses bit 0 of its register or a full byte in a private buffer via r0 for pairs containing a 64-bit field` | [Rust boolean pairs](rust.md#function-names-and-calling-conventions) |
| `Rust native pairs with floats pass separate scalar arguments in field order. Results use ... or an 8-byte aligned private buffer via r0 when either field is 64 bits` | [Rust floating-point pairs](rust.md#function-names-and-calling-conventions) |
| `Rust trait references use data and vtable words, with methods in declaration order after three header words` | [Rust trait objects](rust.md#function-names-and-calling-conventions) |
| `Rust native 8-bit and 16-bit integer arguments and results use only the low bits` | [Rust narrow integers](rust.md#function-names-and-calling-conventions) |
| `Rust native 128-bit integers pass as two aligned 64-bit halves, low half first, and return through an 8-byte aligned buffer in r0` | [Rust 128-bit integers](rust.md#function-names-and-calling-conventions) |
| `Rust 64-bit integers use AAPCS doubleword alignment and word order` | [Rust 64-bit integers](rust.md#function-names-and-calling-conventions) |
| `Rust Option and Result use separate tag and payload words (u8: i1 tag, u16: i16 tag, u32: i32 tag)` | [Rust variants](rust.md#function-names-and-calling-conventions) |
| `Rust Option<()> and Result<(), ()> use a zero-extended boolean tag` | [Rust variants](rust.md#function-names-and-calling-conventions) |
| `Rust core paths and std re-exports refer to the standard core library` | [Rust core operations](rust.md#semantics-and-limits) |
| `Rust atomic operations use the single-threaded access and barrier model` | [Rust atomics](rust.md#semantics-and-limits) |
| `Rust native numeric aggregates with one or at least three fields use declaration order, one core word up to four bytes and distinct private aligned buffers above four bytes (argument copies by pointer, result space in r0)` | [Native Rust structs and tuples](rust.md#function-names-and-calling-conventions) |
| `Rust native array aggregate layout uses one core word up to four bytes and distinct private element-aligned buffers above four bytes (argument copies by pointer, result space in r0)` | [Native Rust arrays](rust.md#function-names-and-calling-conventions) |
| `Rust arrays passed by value use AAPCS aggregate layout` | [Rust arrays](rust.md#function-names-and-calling-conventions) |
| `Rust slice arguments use a data pointer followed by a 32-bit length` | [Rust slices](rust.md#function-names-and-calling-conventions) |
| `Rust word arguments and results use AAPCS` | [Rust calling conventions](rust.md#function-names-and-calling-conventions) |
| `compiler`, `options` (`--compiler`, `--options`: how the source was preprocessed; in the JSON `assumptions` without a `functions` list, as they apply to every function) | [usage.md](usage.md#the-standard-and-the-predefined-macros-of-each-unit) |
| `(assuming GCC 13.2.1 built its unit, which has no record of its compiler: the only one the image names)`, also on a `MISMATCH` line; `compiler of units without a record` for the run | [Which compiler built each unit](usage.md#the-standard-and-the-predefined-macros-of-each-unit) |
| `not_sure: proved where __has_builtin(x) is 0, but where __has_builtin(x) is nonzero: ...` (a function whose source depends on what only the compiler knows, read under each answer) | [usage.md](usage.md#not-sure-what-only-the-compiler-knows) |
| ``not_sure: MISMATCH: ...; but its unit was read with `long` as `int`, which are two types to its compiler (a difference found so may be none with the two apart), because the compiler of pal.c is not identified: name it with --compiler`` (a difference found in a unit whose own compiler is identified, read with `long` as `int` for want of another unit's; also `not_sure: CT-VIOLATION: ...`) | [Which compiler built each unit](usage.md#the-standard-and-the-predefined-macros-of-each-unit) |
| ``the type of a conditional expression of two pointers is not known here ...: convert it to the type meant`` (pointers to two types, which a compiler that accepts them gives the type `void *`) | [limits.md](limits.md) |
| `sp-aligned`, `ret32`, `caller-stack`, `void-r0`, `ext-arity` (`--compare`) | [compare.md](compare.md) |
| `[constant time ...]` notes | [Constant-time results](constant-time.md#results) |
| `constant time not checked under a changed calling interface: ...`, `it rests on f: not checked under a changed calling interface` | [Internal functions the compiler fitted to their callers](constant-time.md#internal-functions-the-compiler-fitted-to-their-callers) |
| `library unproved: ...` | [Library routines without source](how-it-works.md#library-routines-without-source) |
