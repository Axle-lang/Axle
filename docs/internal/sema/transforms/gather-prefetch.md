# `gather_prefetch` — anticipating the one load the hardware cannot

**What.** `gather_prefetch` inserts a `prefetch` for the element a loop will read
a few iterations later.

**Why.** The hardware prefetcher cannot predict a gather.

**How to read it.** The problem first, then recognition and the rewrite.

A **gather** is a read whose address comes from another array: `table[index[i]]`.

The hardware prefetcher predicts the sequential `index[i]` walk. It cannot predict
`table[...]`, because the address of the next iteration's load is a value this
iteration has not read yet. The core stalls on that load. Past the last-level cache,
the stall dominates the loop.

`gather_prefetch` looks one iteration far ahead. It inserts a `prefetch` for the
element the loop will read `D` iterations later, so the line is already in cache when
the load arrives.

| Item | Where |
|---|---|
| Pass | `crates/2-sema/axle_sema_passes/src/hir_passes/loops/gather_prefetch/` (`mod.rs`, `recognise.rs`, `tests.rs`) |
| Runs over | every user function, each `for … of` loop |
| Row | post-check table, `PassTier::Optimise`, `requires = ["auto_vectorize"]` |
| Toggle | `TransformsToggle::gather_prefetch` |
| LSP | off under `PipelineConfig::for_lsp()` |

```text
  before                                   after (the hint is the first statement)
  for (i of 0..n) {                        for (i of 0..n) {
      total = total + table[index[i]];         prefetch( table[ index[ clamped(i + D) ] ] );
  }                                            total = total + table[index[i]];
                                           }
```

## What it recognises, and why each half

```axle
for (i of 0..n) {
    total = total + table[index[i]];
}
```

`index[i]` walks in step, and the hardware prefetcher has it. `table[...]` does
not: the address of the next iteration's load is a value this iteration has not
read yet.

The recognised shape is `table[index[j]]`, with **both arrays named by a bare
local**, because each is emitted a second time. The first gather found in the
body is the one hinted. Each half is required for its own reason:

- **The outer index is scattered.** That is what makes the load unpredictable,
  and therefore worth anticipating.
- **The inner index is affine.** That is what makes anticipating it possible.
  The value at `j + D` is a shift of an expression the pass can re-materialise.
  A scattered inner index would have to be run forward to be known.

Both classifications come from `LoopInductions::class_of`
(`axle_sema_facts::place::index`), asked of the loop's own variable. It
answers about the whole index expression, not about whether the index is
spelled as a bare local. `table[seq[i] * 4 + seq[i + 1]]` and
`table[k]` (with `let k = seq[i] * 4 + seq[i + 1]`) classify as the same scatter.

`classify` admits the loop's own variable alone, never a counter the body steps
in lockstep: the lookahead substitutes `variable + D`, which names the later
iteration for the variable and for nothing else.

`table[v]` for a plain non-induction local is also scattered, and it is refused
for a different reason: there is no `v` at `j + D` to read.

### Affine is not enough: the index must survive being asked twice

`classify` was written for `random_access`. That consumer reads a verdict to
stamp an unroll directive and never re-emits anything. Its catch-all, which reads
an unmodelled shape or an argument-less call as `Invariant`, costs only a lost
boost.

This pass re-emits. The lookahead materialises the index expression once inside the
shifted value and once inside the comparison that clamps it.

A recognised gather therefore evaluates its index **three times per iteration**,
counting the real access. Read as a licence to duplicate, the catch-all stops being
benign: `table[index[bump(j)]]` classifies affine, because a call folds over its
arguments, and the hint would call `bump` twice more per iteration.

So `recognise::rematerialisable` asks the question separately, as a closed whitelist.
It admits:

| Admitted | Refused |
|---|---|
| integer literals, locals, parameters, `self` | loads (`Index`, `Field`) |
| unary and binary arithmetic and bit operations over admitted operands | calls, assignments, allocations |
| division and remainder, because a re-emitted divide traps on the same operands the original would | trapping casts (`narrowChecked<T>`), because the lookahead runs against operands the body never narrows |
| non-trapping casts over admitted operands | branching operators |

The default is refusal. Combined with the affine test, the only *local* that can
appear in an admitted index is the induction variable. Parameters and `self` can
appear as loop invariants.

## What it emits

At the head of the loop body, before the gather it anticipates:

```text
prefetch( table[ index[ ((j + D) as u64 < len(index) as u64) ? (j + D) : 0 ] ] );
```

`D` is `axle_common::limits::PREFETCH_DISTANCE`, a count of *iterations*, not a
size. The distance must cover memory latency, which is measured in cycles, so it
is a design constant and not a per-machine tuning value.

The lookahead is **clamped, not guarded**. The clamp is what lets the inner read
carry `Stamped::synthesised_in_bounds()` (value `BoundsCheckPolicy::Elided`, reason
`SynthesisedInBounds`): the index is in `[0, len)` by construction, so
a guard would trap on nothing and cost a basic block.

**One comparison tests both ends, because it is unsigned.** Read as `u64`, a
negative `j + D` is a value above `2^63`. A single `<` against the length then
rejects a lookahead that ran off either end, below the buffer or past it. Signed,
the same lone `<` would accept a negative index and hand it to a read carrying
`Elided`, which is an unguarded load below the buffer.

The request is made by **type**, not by stamp.

`hir_analyses::arithmetic::scalar_signedness` is the declared producer of
`HirCmpBinary::signedness`. It runs in the analyses phase after every transform and
re-derives the field from `unified_ty`. So an `Unsigned` minted on an `i64` node would
be overwritten with `Signed` before codegen reads it.

The two `as u64` casts are `CastKind::Reinterpret`, the same 64 bits read the other
way. They are what make the claim survive. Any other pass that mints an unsigned
operation has to do the same.

The *outer* index is not clamped and does not need to be. Its address is only
hinted at, and codegen forms it with `Addressing::Hint`, which makes no
`inbounds` claim.

## Where the threshold is not

**Nothing in the compiler decides whether the hint fires.** A hint pays above the
host's last-level cache and costs a comparable amount below it. That cliff
belongs to the machine *running* the program, not to the one that compiled it.

So this pass decides only which gathers qualify, by shape. Codegen emits a size
test against a figure that `axle_runtime::host::llc` reads off the host. The
figure can be overridden through `AXLE_LLC_BYTES`. When no figure can be read,
the runtime answers `i64::MAX`. The guard `table_bytes >= llc` is then false for
every table, so the hint is suppressed rather than misapplied. See
[`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md).

## The length, and why it is not simply read off the receiver

The size test weighs `len(table) × sizeof(elem)`. The minted access therefore
carries a `HirLenSource`, and codegen reads that stamp rather than a shape
(CONV-001).

The stamp is copied from the real access that the hint shadows. The two share a
receiver, a buffer and a truth, and nothing else is consulted.

A `new T[n]` binding is typed `T[]`, so its index receiver arrives stamped `Header`,
or `Const(n)` when the count is literal. The constant is the more precise description.
It folds the whole size test at compile time, and it is the same answer
`HirLocal::static_buf_count` carries for that site.

The length that the guard weighs and the length that the GEP shape is picked from
therefore cannot disagree. Codegen reads that one field for both, through
`IndexAccess::hinted`.

`Unknown` is a **refusal**, not a cue to look elsewhere:

- A table whose length nothing establishes has nothing to weigh against the host's cache.
- An index array whose length nothing establishes has no bound to clamp the lookahead into.

Recovering a length from the declaring statement would give a second answer to "how
long is this buffer". A second answer is a second chance to disagree with the guard.
The hint's length comes from the access it shadows, or the hint is not emitted.

## Only what the body runs anyway

The hint is inserted at `body.stmts[0]`, so it may only re-materialise what the
body reaches on its **own** path. `recognise::Scan` descends through
straight-line statements, meaning expression and declaration statements, and
through operators that evaluate every operand. It does not descend into an `if`,
a nested loop, a `try`, a `defer`, or a `return`. Nor does it enter a ternary, a
short-circuit, `??`, a `match`, a block expression or a closure.

A gather under a branch is refused, and the reason is not that the hint would be
wasted. The hint would make a **different program**. For example,
`if (d != 0) { table[index[j / d]] }` divides by zero from a position the guard
does not cover. A buffer the branch declares is also not in scope at the head of
the body. Both shapes are locked by samples in the corpus:
`gather_prefetch_conditional_gather_traps_on_nothing.axle` and
`gather_prefetch_buffer_declared_in_the_loop.axle`.

## The refusals, and where to read them

Ten refusals are filed as `Subject::Prefetch` decisions. There is one verdict per
`for … of` loop, anchored on its iterable. The `axle_why` tool reports them with
`target: not:prefetch`, each naming the missing premise and what would supply it.
The premises are checked in the order listed here, and the first one missing is
the answer:

| Blocker | The premise |
|---|---|
| `LoopNamesNoInduction` | a destructuring `for` names no single variable, and every question is asked of one |
| `NoIndexedReadOverALocalArray` | the body holds nothing shaped like a gather |
| `AccessAlreadyWalksInStep` | the hardware prefetcher already has the line |
| `IndexIsNotAnArrayRead` | `table[v]` has one `v`, not a sequence |
| `IndexArrayNotReadInStep` | the index array is itself read somewhere the loop does not determine, so there is no `j + D` to shift |
| `IndexWalkNotRematerialisable` | it walks in step, but cannot be *evaluated again* |
| `ElementTypeNotScalar` | an owning element opens teardown decisions the hint has no reason to touch |
| `IndexElementNotInteger` | those are not indices |
| `ReceiverDeclaredInsideTheLoop` | the buffer is not in scope where the hint goes: the hint would name a local one statement above its declaration |
| `BufferLengthNotEstablished` | no extent to weigh, no bound to clamp into |

The first premise missing is the answer. The rows are listed in the order the
checks run, from the loop down to the buffer's length.

A gather **outside** a `for … of` loop files nothing. There is no next iteration
to anticipate, so no decision was taken.

## Guards

- `hir_passes/loops/gather_prefetch/tests.rs`: recognition, the ten refusals, the
  length stamps on the minted nodes, the re-materialisation clause, and the
  journal.
- `tests/samples/compile_pass/optimize/gather_prefetch_hints_a_scattered_read.axle`
  and `tests/samples/compile_pass/optimize/gather_prefetch_leaves_an_affine_read_alone.axle`:
  the end-to-end shapes, compiled and run by the CONV-034 corpus and by
  `opt_floor_equivalence`.
- `crates/6-tools/axle_cli/tests/gather_prefetch_opt.rs`: the emitted IR at `-O2`.
  The hint is present on the gather and absent on the refusals, the size test
  travels with it, and the host query sits outside the loop. Every sample also
  runs at `-O0`, `-O1` and `-O2` **with the hint forced on** through
  `AXLE_LLC_BYTES`.

  The forcing is the non-vacuity half. The corpus-wide `opt_floor_equivalence`
  runs each binary without an override, so the size test weighs the sample's table
  against the runner's real cache. A sample large enough to exceed a last-level
  cache would be unfit for a suite that runs on every push. Without the override,
  both optimisation levels take the suppressed path and agree without ever
  exercising the transform.
