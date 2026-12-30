# Asking the compiler why — the introspection surface

**What.** The `axle_mcp` tools, the `--alloc-stats` counter and `axle profile`: how to ask the compiler or a
binary what it did.

**Why.** Each tool reports conclusions and diffs, never a dump.

**How to read.** Pick the question: *why was this refused* (`axle_why`), *what differs between configurations*
(`axle_matrix`), *which path was taken* (`axle_trace`), *what was allocated* (`--alloc-stats`, `axle profile`).

Three `axle_mcp` tools, built on two records the compiler keeps: the
[decision journal](../sema/analyses/decision-journal.md) (what each pass
concluded **and refused**) and the [lowering
attribution](../codegen/introspection.md) (which node produced which SSA value).
Each tool reports conclusions and diffs, never a dump.

## In the code

| Question | File | Entry point |
|---|---|---|
| `axle_why` | `crates/7-dev/axle_mcp/src/introspect/why.rs` | the `target` prefixes |
| `axle_matrix` | `crates/7-dev/axle_mcp/src/introspect/matrix.rs`, `matrix_args.rs` | `Transform::from_label` |
| `axle_trace` | `crates/7-dev/axle_mcp/src/introspect/trace.rs` | `Effect` |
| `--alloc-stats` redirect | `crates/3-codegen/axle_codegen/src/compiler/alloc_stats.rs` | `ALLOC_STATS_REDIRECTS` |

## `axle_why` — the direct question

| target | answers |
|---|---|
| `summary` | where the proofs are failing, per-site verdicts ranked most-refused first, with the schedule-wide effect rows kept apart |
| `not:<subject>` | every refusal, each naming its `Blocker` and `what_would_unblock()`, plus the whole set grouped by blocker |
| `fn:<name>` | every verdict taken inside one function — by node, and by function for a whole-function verdict such as inlining |
| `ir:<ssa-name>` | from an emitted value back to the node that produced it, and from there to what was decided about it |

```
$ axle_why not:bounds        # on `if (i >= 0 && i < a.length) return a[i-1];`
relational | IndexNotProvenNonNegative
           | #0 idx=k1 shift=None off=-1 bound=Key(2) upper=true lower=false
           → prove the index non-negative (a guard, or a non-negative source)
```

`upper=true lower=false` is the whole answer: the guard proves `i < a.length`
and says nothing about `i - 1 >= 0`. Changing the guard to `i >= 1` supplies
exactly the missing premise.

**A refusal set is read as a distribution first.** `not:` also returns
`by_blocker` — every refusal in the set, grouped by the premise that was
missing, most-refused first.

It is folded over the whole set and not over the printed prefix, which is the
point: the per-site list is capped by the request's budget, so a distribution
counted off what was printed reports the cap's shape rather than the program's.
On a program large enough for the question to matter, that cap is always biting.

**A refusal is not an access.** Several passes pose the same obligation about the
same indexed access, and each files its own verdict. So the refusal count is an
upper bound on the number of guarded sites, not a count of them.

`not:` therefore reports `distinct_sites` beside `total`, and each `by_blocker`
row carries its own `sites`.

A verdict with no node is placed by its function instead. A whole-function
conclusion, such as "no local in this function carries a known element count",
names a place to work on just as a per-access verdict does, so it is located.

Both locators are printed on every row: `function` and `node`, either of which
may be absent. A verdict carrying neither is genuinely unplaceable and counts
for no site.

## `axle_matrix` — N sources × M configurations, only what differs

The unit is a cell: one source under one configuration. A configuration is an
optimisation level **and** a set of transforms to run without.

Disabling a pass and re-reading the counts is the only way to *attribute* an
effect to it. Arguing it from the pass's source is not attribution.

| Input | Handling |
|---|---|
| A transform name arriving as JSON, unknown | Rejected: resolved by `Transform::from_label`, so a typo cannot masquerade as "that pass changes nothing" |
| A **mandatory** name (`PassTier::Lower`) | Rejected: there is no "without" build to compare against, because the program is not correct without it |

**The target is an axis too.** A configuration may carry `target_cpu` and
`target_features`, with the meaning the `axle build` flags have.

Sema plans lane widths and the licence to fuse `a * b + c` against the target's
capabilities and codegen emits for the same target, so a cell on `x86-64-v3`
(which has FMA) and one on the baseline are different programs, not two prints
of one. Every compile tool accepts the same two keys.

A source is `inline`, `file` or `project`, so a whole library can be a column of
the grid. A cell whose target codegen refuses (a feature the target does not
define) reports the refusal's own text in its `error`, so a typo in one cell
names itself instead of reading as a failed build.

**`stage` is not a formatting choice.** An `llvm` cell counts what was emitted;
a `hir` cell counts what sema decided. The two answer different questions and
the difference between them is often the answer:

```
stage=hir    no-const-fold   hir_nodes: <before> → <after>, arithmetic: <before> → <after>
stage=llvm   no-const-fold   (identical)
```

The shape is what matters: the `hir` row changes when the pass is off, and the
`llvm` row does not.

The toggle works perfectly. The LLVM pipeline folds the same expression itself,
so the IR cannot tell "this pass does nothing" from "this pass does something
LLVM also does" — opposite facts with the same reading.

Read at the HIR stage, the pair below is one character apart (`i >= 1` versus
`i >= 0`) and the proof shows cleanly; read at the LLVM stage with an index the
pipeline can fold, both variants converge and the comparison measures nothing.
With an opaque index it survives to `-O3`:

Read the two variants at `-O3` on an opaque index: the provable one keeps no
bounds trap, and the unprovable one keeps the guard's trap. That difference is
what a sema proof is worth on a program LLVM cannot constant-fold end to end,
which is the shape a real program has. On a program LLVM can fold completely,
both variants converge and the comparison says nothing.

**`opt` moves the backend, `without` moves sema.** A cell's optimisation level is
handed to the codegen pipeline; the sema schedule runs the same at every level,
so a `hir` row is identical across `-O0`…`-O3` by construction. The sema axis is
`without`, and reading an unchanged `hir` row across opt levels as "no pass
fired" is reading the wrong axis.

**`opt` is an integer from 0 to 3, or absent for `-O0`.** Any other value is
refused with a sentence: the command line saturates a typo upward, but a cell
labelled `O4` that compiled as `O3` would be an answer shaped like a real one.
The cell's label is read off the parsed level, never off the number the caller
wrote.

One reader (`crates/7-dev/axle_mcp/src/opt_arg.rs`) serves the matrix and the
tools that emit IR (`axle_llvm`, `axle_verify`, `axle_run`, `axle_build`), so a
string, a negative, a fraction or a boolean is refused the same way everywhere.

**Every argument of the wrong shape is refused, never dropped.**

| Argument | Refusal |
|---|---|
| A `configs` entry that is not an object | Refused by index |
| An empty `configs` list | Refused with its own sentence |
| A non-string `expect` code or run `args` entry | Refused by index |
| A `timeout_ms` or `emit` of the wrong type | Refused |
| `axle_build` `emit` | Checked before anything is written |

`axle_llvm` `fn:<name>` takes the exact symbol first, then the single symbol
that contains the name. Several candidates are refused with their list.

**An index is an index in either position.** The HIR-stage `checked_indices` /
`elided_indices` / `waived_indices` triple counts the stamped `BoundsCheckPolicy`
of every indexed access, in read **and** in write position: `a[i]`, `a[i] = v`,
`a[i] += v`, `a[i]++`.

The IR side cannot tell them apart, because every guard that survives is one
call to the same trap symbol. A HIR row that counted only reads would sit beside
an IR row that counted both. The two would be incomparable by exactly the number
of indexed stores, with nothing in either row to say so.

**An event counter reads call sites, not declarations.** `bounds_traps`,
`allocations` and `exception_polls` count what the body *does*.

A module declares every runtime symbol it might branch to, and that declaration
outlives the last call site. Counting the declaration reports one trap on a
function whose proof removed them all: a floor the metric can never reach zero
from, on the one question it exists to answer.

`nullable_boxes` is read over the whole module on purpose. It counts a *type*,
and a `{ i1, i64 }` in a signature is a box that crosses the ABI whether or not
this module ever builds one.

`exception_polls` is the narrowest of the three, and says so in its name: it
counts the `axle_has_exception` probe, which is the question a site asks when
its callee raises through the runtime slot.

A callee that carries the failure in its own return is asked about by a tag test
instead, so a module compiled whole-program can answer `0` here and still ask at
every site —
[`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md) has the
two transports.

## `axle_trace` — the path the compiler took

The profiler's ordered samples joined to the journal's verdicts, per pass:
sequence, cost, `effect`, and the per-site tallies.

`effect` is the schedule-level observer's answer and is reported apart from the
tallies — folding it in gives every pass in the schedule one decision it never
took. Its four values are four different situations: *changed something*, *ran,
changed nothing*, *gated out* (a configuration, not a program), and *not
observed* (a lowering phase, which is timed like a pass but decides nothing).

## `--alloc-stats` — what the program actually asked the allocator for

Everything above is static: a tier stamped on the HIR, a symbol resolved from a
table. None of it says how many times a site *ran*, and a site that allocates
once and a site that allocates three times per iteration are the same stamp.

`axle build --alloc-stats` closes that. The build redirects the **linked**
module's allocator declarations onto counting stand-ins in
`axle_runtime::alloc_stats`, which print at exit. Twelve allocator entries, not four:

- the libc `malloc` / `calloc` / `realloc` / `free`;
- the huge tier's sized trio (`__axle_runtime_huge_alloc` / `_huge_calloc` /
  `_huge_free`);
- the array-buffer grow (`__axle_runtime_buffer_realloc`), whose `realloc`
  happens inside the staticlib;
- the string-buffer recycler's pair (`axle_string_pool_alloc` /
  `axle_string_pool_free`), and the owned-string drop in front of it
  (`axle_string_free`), which releases from inside the staticlib. A string
  release is counted only for a buffer the pool shim handed out, so a string the
  runtime built itself is counted at neither end and the tally never holds a
  release with no allocation behind it;
- the exception free (`axle_exception_free`), the release of an object the
  module `malloc`ed and the runtime hands back.

Past the redirect, the runtime's own releases of a block the module allocated
(a task's owned result or string result, an owned coroutine-frame slot, a join's
children buffer) go through one door, `axle_runtime::module_release`, which tells
the counting shims of each; one counts it only for a block they counted out. An
ordinary build pays one relaxed load there.

Some blocks are runtime-internal and are **counted at neither end**: the
coroutine and spawn-argument frames (`axle_spawn_args_alloc` / `_free`) and the
arena blob of each execution context (`axle_arena_blob_alloc` / `_free`). The
blob is a per-context cache held until its context is dropped, and the main
thread's frame drops its own only at process end, after the tally is written;
counted, it would read as a leak the program does not have.

The authoritative list is
`axle_codegen::compiler::alloc_stats::ALLOC_STATS_REDIRECTS`, which a test holds
complete. Each of the last three families is listed because an entry left out
reads as a program that allocates less. The string pool counts as its own family
rather than under `malloc` because it *is* the allocator for string buffers
([`../memory/runtime/block-cache.md`](../memory/runtime/block-cache.md)), and
string buffers are the volume.

```text
linked module (user + stdlib.bc + runtime.bc)
  |  redirect_symbols(ALLOC_STATS_REDIRECTS)   declarations renamed,
  |                                            call sites follow the value
  v
malloc / free / huge trio / buffer grow / string pool  -> counting stand-ins
__axle_exit                                            -> tally writer
  |
  v  at exit: "axle-alloc-stats: allocs=... hist ..."
```

The diagram's `__axle_exit` row is not an allocator: it is swapped for
the entry that writes the tally. Deciding that at compile time is what lets the
linker discard the reporter — and the formatting and panic path behind it —
from a build that did not ask to be measured, so `--alloc-stats` off is
byte-identical to a compiler that had never heard of the flag.

The rewriting itself names no language and is the kernel's
(`module::redirect_symbols`); what lives in `compiler/alloc_stats.rs` is the
table of Axle runtime symbols and the flag that installs it.

It runs on the **linked** module, after the stdlib and runtime bitcodes are
folded in, so the tally covers their allocations too — and a refusal is an error
rather than a shrug, because a half-instrumented binary looks exactly like a
whole one and reports fewer allocations than were made.

The report has a fixed format (the values below are placeholders):

```
axle-alloc-stats: allocs=<n> bytes=<n> frees=<n> reallocs=<n> mean_bytes=<n> sized_freed_bytes=<n>
axle-alloc-stats: hist <band_start>=<count> ...
axle-alloc-stats: live_blocks=<n> live_bytes=<n>              only when a block is still out
axle-alloc-stats: live size=<n> count=<n> kind=block|string   one per size, the largest holding first
axle-alloc-stats: live_other groups=<n> live_blocks=<n> live_bytes=<n>   the groups past the listing's bound
```

A release counts only for a block a shim handed out, so one that belongs to no
counted allocation never hides a leak. What each event adds to the tally, how a
freed block is filled and what the live listing groups are on one page:
[what the tally counts](../runtime/modules/memory.md#what-the-tally-counts).

Fixed shape, so a bench harness can parse it without the format becoming a
negotiation: the prefix and every key are constants in
`axle_common::abi::alloc_report`, which the runtime prints from and the
integration tests parse with.

A line of its own, `foreign_frees=N`, appears between the first two only when a
block was freed through the counted shim without having been handed out by one.

The second is a histogram of *requested* sizes over 32 power-of-two bands
(`bucket(size) = 64 - size.leading_zeros()`, saturating at the last band); each
entry is printed as `band_start=count` and only non-empty bands appear, so
`8=2000` means two thousand requests in `[8, 16)`. A zero-byte request has its
own band.

`report` needs no flag of its own — only a measured build reaches it — and it
always answers, a zero tally included (`allocs=0 … mean_bytes=0`, an empty
`hist`). A program whose allocations all happen inside the staticlib makes no
call the redirect can count, and silence there read as a flag that was never
wired.

One column is a floor rather than a total: `free` alone cannot recover the size
it releases, so `sized_freed_bytes` counts only the ends that are sized (the
huge tier's and the string pool's). `frees` is exact for the blocks the shims
handed out.

Three properties are deliberate:

- **It redirects the declaration, not the call sites.** A `call` references the
  callee value, so renaming the declaration moves every reference at once —
  there is no per-site walk that could miss one
  (`axle_codegen_llvm_kernel::module::redirect_symbols`). The declaration keeps its `allockind` /
  `alloc-family` attributes, so LLVM still reasons about it as an allocator.
- **It runs after the stdlib and runtime bitcodes are folded in**, so a
  collection's allocations are counted, not just the user's. That is where the
  interesting numbers live.
- **Off costs nothing.** The redirect *is* the instrumentation: without the
  flag the emitted code calls `malloc` exactly as before and the linker drops
  the shims. Nothing is gated at runtime because nothing is compiled in.

The counts are exact; the **duration is not the program's** — each allocation
pays a call and two atomics. Time is measured with the flag off, shape with it
on. Guarded end-to-end by `axle_cli`'s `alloc_stats` integration tests: one
that the tally matches what the program did, one that a measured build with
nothing to count still reports its zero, one that a plain build says nothing.

## What this does not cover

- **The LLVM pipeline.** Everything above is what *Axle* decided. Why
  `instcombine` did or did not fire is outside the record.
- **Runtime-internal allocations, in the tally.** The redirect renames what the
  *module* declares, so it reaches every allocator entry the module calls —
  including the ones inside a native leaf folded into it, which is why a string
  buffer's release is counted rather than invisible.

  What it cannot reach is an allocation performed by Rust code *inside* the
  staticlib, where the module makes no call to rename: the arena's chunks,
  `Shared<T>`'s blocks (the shared cache), a spawn's argument block and a
  coroutine frame (the frame pool), a task's stack, the buffer
  `axle_string_concat_n` assembles.

  So `arena_micro` and `shared_rc_micro` report a zero tally — they are not
  allocation-free, they are allocation-elsewhere.

  Counting them needs either a redirect per runtime door or a counter the
  measured build arms at startup; the shared cache's door is a declaration only
  where the native leaf was folded (`-O ≥ 2`, host target), so a redirect there
  would count by optimisation level.
- **`why ir:` is `-O0` by construction** — SSA names do not survive `-O3`.
- **Depth follows instrumentation.** Every pass reports *whether* it changed
  anything; a subset reports *why* it refused. The second tier grows one pass at
  a time and its members are listed in
  [`../sema/analyses/decision-journal.md`](../sema/analyses/decision-journal.md)
  — named there rather than counted here, because a count in two places is a
  count that disagrees with itself. The first tier is total by construction.

## `axle profile` — where a run's time and memory went

Everything above answers about the compiler's decisions or counts a run's
allocations. The question "which call path spent the time" is
[`profiler.md`](profiler.md): an instrumented build, a per-thread call tree and two
flamegraphs. It rides the same allocator redirect as `--alloc-stats`, so the blind
spot below is its blind spot too, and `axle_mcp` exposes no tool for it.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Allocations made by Rust code inside the staticlib (arena chunks, the `Shared<T>` block cache, spawn argument blocks, coroutine frames, task stacks, the `axle_string_concat_n` buffer) | Not counted. The redirect renames only what the linked module declares. | A redirect per runtime door, or a counter the measured build arms at startup (`axle_runtime::alloc_stats`). |
| Shared-cache door redirect | Only meaningful where the native leaf is folded in (`-O ≥ 2`, host target), so counting there would depend on the optimisation level. | Same as above, decided per door. |
| Why a sema pass refused, for passes outside the second tier | Not recorded. Only the second tier of passes reports refusal reasons. | `axle_hir_core` decision journal, one pass at a time. |
| `why ir:` at optimisation levels above `-O0` | Not supported: SSA names do not survive the optimiser. | Lowering attribution in `axle_codegen`. |

## See also

- [`profiler.md`](profiler.md) — `axle profile`, the call-path view of a run.
- [`../sema/analyses/decision-journal.md`](../sema/analyses/decision-journal.md) — what each pass records.
- [`../codegen/introspection.md`](../codegen/introspection.md) — the lowering attribution behind `ir:`.
