# Lowering stamps — pre-decided facts codegen reads off the HIR

A family of sema analyses whose only job is to stamp a field on a
HIR node so codegen can read it at lowering time without
re-inspecting the HIR shape. The **decision** lives in sema; codegen
is a strict transcripteur (`match variant → emit IR`).

The passes are scheduled by `hir_analyses::run_all`
(`crates/2-sema/axle_sema/src/hir_analyses/mod.rs`) over the ordered table in
`hir_analyses/schedule.rs`, run in declared order by
`axle_sema_kernel::pass::Schedule` (the `requires` column names the
intra-phase data dependencies; `Schedule::try_new` rejects a violated
order in every build profile). Each row's `on_ran` hook flips its bit
on `HirProgram::analyses_run` so `assert_analyses_ran` (debug build)
catches any pass that didn't execute before codegen consumed the
program.

## Where a stamped fact lives — `axle_hir::facts`

A fact reaches codegen one of two ways, and the choice is not cosmetic.

**On the node.** `axle_hir::facts::*` holds the fact types as **total enums**
the HIR node carries — one module per family: `abi`, `array`, `async_result`,
`call`, `class`, `ctor`, `div`, `range`, `vector`. They live in `axle_hir`
because the HIR *is* the contract between the two crates: a classification
written on the codegen side is a fact codegen derived (CONV-001 forbids it),
and one written on the sema side with no carrier has to travel in a side table.

**In a side table keyed by `HirNodeId`.** Which works until something copies a
subtree. `inline_trivial` splices a callee body into a call site and generic
instantiation copies a template body, both renumbering what they copy — so a
keyed entry does not follow the copy. Depending on the fact's polarity, the
copy then reads as "not proven" (safe, an optimisation is lost) or as "proven"
on an unrelated node (not safe). The remaining keyed tables are listed in
[`../../../roadmap/tooling.md`](../../../roadmap/tooling.md) §16.6 with the
hazard spelled out; they are being retired one reader at a time.

The enum shape carries a second guarantee a set of booleans cannot: a new
variant breaks every exhaustive `match` in codegen, so extending a
classification is a compile error until every consumer has decided what to do
with it — rather than a silent fall-through to whichever boolean happened to be
`false`.

A fact may also carry **who proved it**: `axle_hir::Stamped<T>` wraps a value
with the `PassId` that concluded it and the `Reason` it concluded from. That is
what makes a wrong stamp traceable to a pass instead of merely visible in the
emitted IR.

## `alloc_routing`

Decides the allocation tier for every alloc-shaped HIR node and
stamps the variant.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirAllocation` | `strategy: HirAllocStrategy` | `StackAlloca` / `LibcCalloc` / `HugeCalloc` / `LibcMalloc` / `HugeAlloc` / `ArenaBump` / `SharedAlloc` / `StdlibFfiHandle` |
| `HirArenaAllocation` | `strategy` | same enum |
| `HirMallocArray` | `strategy`, `runtime_check: MallocRuntimeCheck` | `None` / `RequireNonNegative`; downgraded to `None` by `malloc_check_downgrade` once `range` proves the count `>= 0` |
| `HirExprKind::ArrayRepeat` payload | `strategy`, `fill_byte: Option<u8>` | strategy enum; `fill_byte` = the repeating byte or `None` |

Thresholds (`STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`) live in
`axle_common::limits`. The classifier reads them and the runtime
huge-page allocator reads the same constants — no drift opportunity.

For an `ArrayRepeat`, the same pass stamps `fill_byte`: the single
byte-replicability decision (`byte_replicable_fill_byte`) — `Some(b)` when the
constant fill value is one byte replicated across the element width (a zero, a
`-1` → `0xFF`, `+0.0`; `-0.0` is excluded, its sign bit breaks uniformity),
else `None`. Codegen reads the byte to pick the `memset` fast path vs the
open-coded element loop instead of re-classifying the lowered value (CONV-001);
a `uninit_ok` buffer skips the fill entirely and keeps `fill_byte = None`. The
stack-alloca tier and this byte share the precondition (`fill_byte.is_some() &&
total <= STACK_ALLOC_BYTES_MAX`), so the two decisions cannot disagree. The
sibling `headered: bool` on the same node records whether the buffer flows into
a dynamic `T[]` slot (`malloc<T>`-style `[capacity | length]` header) or stays a
headerless local.

Must run **after** the `uninit_alloc` transform so the classifier
sees the final `ArrayRepeat.uninit_ok`.

## `realloc_idiom`

Folds a hand-written `realloc` — allocate a bigger buffer, copy the live
prefix across, release the old one — into a single stamped allocation, and
**deletes the copy and the free** it subsumes.

| Stamps onto | Field | Meaning |
|---|---|---|
| `HirMallocArray` | `supersedes: Option<Box<HirReallocSource>>` | the buffer replaced (`old`) + the element count the deleted copy preserved (`preserved`, the soundness witness) |

Codegen reads the field in `mem::malloc_array` and grows the block through
libc `realloc` on the header base; ignoring it emits an allocation nothing
fills, so this is the one stamp on this page a consumer may not skip. The
fact recognised is *a buffer copied into another and then released* — growth,
shrink-to-fit and compaction are instances; it is not keyed on a grow helper.

The place holding the buffer can be re-pointed on either side of the copy, and
each spelling brings its own proof:

- **the allocation overwrites the place** (`let old = self.data; self.data =
  malloc(n); copy; free(old)`) — the old buffer then survives only in `old`, so
  scanning the block for every other mention of that local is a complete proof
  that nothing reads it afterwards (a local is not reachable from a callee).
  The block **tail** counts as a mention;
- **the allocation is bound to a temp and published afterwards** (`let bigger =
  malloc(n); copy; free(self.data); self.data = bigger`) — the place keeps
  naming the old block until the store, and a place hanging off `self` *is*
  reachable from any callee, so the name-based proof does not hold. The span
  from the allocation to the store is required to be straight-line and inert
  instead: copy, free and store adjacent, and only bindings whose initialiser
  is a pure arithmetic leaf naming nothing of the old buffer between the
  allocation and the copy. No call can observe the stale place, and no path can
  leave the block with it unpublished. The free here is typically the one
  `field_reclaim` splices in ahead of the store, which is the same fact spelled
  by the compiler rather than by hand.

The remaining gates are shared and each defaults to leaving the statements
alone: the copy runs source-to-destination at the same offsets, the free
releases the block only (`ArrayElementCleanup::None`), and the tier is
`LibcMalloc` with `zero_data == false` — no other tier's deallocator pairs with
`realloc`, and `realloc` cannot honour a zeroing contract on the tail it adds.

Three orderings pin the slot. After `drop_insertion` / `field_reclaim` (which
insert the free it subsumes) and `alloc_routing` (which stamps the tier it
gates on); and after `template_body`, which is a **correctness** dependency: on
an un-instantiated generic template every gate is answered by `TypeParam` —
`ArrayElementCleanup::classify` has no arm for it, so the free reads block-only
and the allocation not-zero-filled for *every* element type at once, including
the ones whose substituted clone is refused — on a body codegen never emits.

**Which compilation may rewrite a body.** The rewrite is destructive and
one-shot, and `supersedes` is `#[serde(skip)]`, so a body that is lowered here
*and re-lowered elsewhere* must be left whole: folding it would ship a copy and
a free that are gone with a stamp that did not travel — an allocation nothing
fills, and a shape no later run can recognise again. Exactly one class of body
is re-lowered elsewhere, the one `stdlib_metadata` carries: a generic stdlib
class's method (as `generic_body`, monomorphised per user compile) and a trait's
default method. So the gate is per-function, not per-build, and it proves the
*staying*: in a stdlib build only a **concrete class's method** is rewritten —
lowered once and reaching user programs as bitcode no later pass reads — while a
free function, a generic class's method, a generic function and a trait method
are refused together. A body wrongly thought to stay is the miscompile above; a
body wrongly thought to travel costs one copy. The carry rule itself lives in
`axle_stdlib::build_modules::metadata`; widening it means widening this gate.
In a user compile nothing travels onward and every body is rewritable.

`realloc_growth.axle` (bind-the-old), `realloc_growth_published.axle`
(publish-the-new) and the `realloc_idiom_ir` integration tests are the guard —
each sample reads its exit code out of the *grown* buffer, so a fold that drops
the copy without honouring the stamp, or one that leaves the free standing over
a block `realloc` already consumed, is a wrong exit code rather than a green IR
count.

## `len_source` — where an indexed access reads its element count

Two-stage, because the answer has two sources and only one of them is visible at
lowering.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirIndexExpr`, `HirLValue::Index` | `len_source: HirLenSource` | `Const(n)` / `Header` / `Unknown` |

**Stage 1 — lowering.** `bounds::check_index_access` writes it from the same
receiver match that decides `BoundsCheckPolicy`: `Array { Static(n) }` →
`Const(n)`, `Array { Dynamic }` → `Header`, anything else → `Unknown`.

**Stage 2 — the `len_source` analysis.** A heap buffer allocated with a constant
count (`malloc<T>(16)`, `T[16](v)`) carries that count on the **declaring local**
(`HirLocal::static_buf_count`), not on its type. The pass folds it in, for a
receiver that is a bare `Local` — a field / index / call receiver has no
declaring local to consult and keeps whatever its type said.

Which way it folds turns on a second question: **does the body re-bind that
local?** `static_buf_count` is written once, from the declaring initialiser, and
nothing invalidates it, so a local re-bound to a different buffer still carries
the first one's count. The two answers are not symmetric.

| The declaring local is… | Stamp | Why |
|---|---|---|
| single-assignment | `Const(n)` | the count is this buffer's length, and it **wins over `Header`** — the two describe the same buffer and the constant is the more precise description, because a compile-time length lets LLVM's SCEV drop the guard where a loaded one cannot |
| re-bound anywhere in the body | `Header` | the count belongs to the *first* buffer; only the header load tells the truth about the one the local holds |

Trusting the count on a re-bound local is not conservative in the direction it
looks. A re-binding may *shrink* the buffer, and the count is then **larger** than
the real length — the one direction that un-guards an overrun.

The downgrade stopping at `Header` and not at `Unknown` is the point of the
second row, not a detail of it. Such a buffer types as `HeapOwned<T>`, not `T[]`,
so its receiver carries no `Array` marker and the lowering stamp was `Unknown` to
begin with: dropping the count without putting the header in its place would
leave the access with **no length at all**, and an access that emits no guard is
worse than one guarded against a stale bound. A `malloc<T>(n)` buffer always
carries its `[capacity | length]` header, so the true runtime length is always
obtainable — paid for with a load.

The re-binding question is answered by the shared
`hir_shared::local_writes::written_locals` scan — the same one `const_fold`
consults before propagating an immutable `let` like the constant it means. Both
readers fail identically (a value substituted, or a length assumed, that the
running program does not hold), so the scan lives in one place and rides
`HirVisit`, whose descent cannot silently stop covering part of a body.

*Which* expressions write is not the scan's own list: it reads
`HirExprKind::write` (`axle_hir::expr::writes`), a match that names every
variant with no wildcard arm. The enumeration sits there — rather than being
restated by each consumer — because the failure it guards against is invisible
at the point it happens: a per-caller `_ => None` reads as "writes nothing" and
is believed, so a new expression kind carrying a place would silently un-guard
whatever rested on the binding. In the shared form, adding that variant stops
the build instead. The relational engine's kill sets
(`relational::extract::collect_writes`) ride the same answer.

Apart from that downgrade the stamp only ever moves towards a constant, so an
un-run pass costs precision, never a guard.

The point is what codegen then does *not* do. Deriving the guard's length in
`compute_index_gep` takes a four-branch if-chain over `receiver.ty.peel_array()`,
`static_array_len()`, a locals-table lookup for `static_buf_count`, and
`is_dynamic_array()` — four shape decisions taken in codegen, with the precedence
between them expressed as nothing more than the order of the branches (CONV-001).
Codegen instead reads one enum:

```rust
match len_source {
    Const(n) => trap against the constant,
    Header   => trap against the `[capacity | length]` load,
    Unknown  => no length is known; emit no guard,
}
```

`Unknown` is conservative in the only direction available: an access whose
length codegen cannot obtain was already emitted unguarded, and sema stamps
`Checked` there only as a default. Synthesised accesses (an `unsafe`
`getUnchecked`, an owning-array init store) carry `Unknown` because no receiver
match decided anything for them; the reclaim-slot rewrite in
`stdlib_class/instantiate/element_reclaim.rs` carries the original's value
through, like `check` and `idx_signedness` beside it, so the `ReclaimSlot` reads
the identical slot the store wrote.

The same field rides `HirArrayLen` (`arr.length`) and `HirBoundsPrecheck` (the
hoisted once-per-loop check), written through the one classifier
`bounds::len_source_of`, so a program cannot guard an access against one length
while reading another for the same buffer. On the precheck an unstamped source
is a **typed internal error**, not a fallback: that pass hoists only accesses
whose length it could read, and the tempting fallback — load the header anyway —
is exactly the crash a previous attempt produced (`index 13 out of bounds for
length 0`, a header read off a buffer that carries none).

The access facts travel to codegen as one `IndexAccess` spec rather than five
positionals, two of which are same-typed enums (CONV-013/014).

**Why the completion stops at the guard.** The pass writes the two index
surfaces and nothing else: `HirArrayLen` keeps its lowering-time stamp, and no
declaring local's count is folded into `arr.length`. A guard and a `.length` read
want different things from the same number — the guard wants the largest index
the allocation admits, the read wants the value the program observes. Keeping
them apart means a `.length` that is not already `Const` loads the header (the
live value) rather than answering with a compile-time description of the
allocation, so the two can never disagree in a way that silently truncates a loop
over the array. Codegen's `array_len` mirrors the asymmetry: only `Const(n)`
short-circuits, every other source loads. Reading a length is not the same risk
as trusting one — `arr.length` on a receiver carrying no header is already a
malformed program, whereas a guard reading the wrong length silently admits an
out-of-bounds access.

Guarded by the stamp's own unit tests: static / dynamic / non-array at lowering;
and in the completion pass, precedence over `Header`, a non-local receiver, the
write path, the re-bound downgrade to `Header`, and the negative case where
re-binding a *different* local leaves this one at `Const`. The codegen switch was
additionally checked by a whole-corpus IR diff that came back byte-identical —
moving a decision must decide the same thing, or it is a change wearing a
refactor's clothes.

Note for anyone tempted to reuse this as a *gate*: it cannot widen
`loop_bounds_hoist`. Measured over the corpus, there is no access where this
stamp knows a length the receiver type has lost — see
[`relational.md` §9](relational.md), which records that sweep and the other
re-attempts it settles.

## `buf_count` — the same repair, for the readers that have no `Header` to fall back on

`len_source` answers the re-binding question for itself, in the one place it can
express the answer (downgrade the node to `Header`). Three other readers consult
`HirLocal::static_buf_count` **directly**, and none of them has that escape
hatch. `buf_count` therefore repairs the field itself.

| Repairs | Field | Effect |
|---|---|---|
| `HirLocal` | `static_buf_count: Option<u64>` | cleared on every local its function writes |

The four consumers and what a stale count does to each:

| Consumer | Reads the count as | Stale-count failure |
|---|---|---|
| `len_source` | the node's `HirLenSource` | guards the access against the first buffer's size |
| `range` (`range/env.rs`) | the receiver's length, to prove `0 ≤ i < N` | proves an index in range that is not |
| `bounds_dom` | the length a dominating guard covers | treats a guard as covering indices it does not |
| codegen `mem/index/gep.rs` | the `N` of the typed `[N x elem]` GEP | an `inbounds` GEP past the end — UB rather than a trap |

All four fail the same way and in the same direction. `static_buf_count` is
stamped by `hir_builder::stmt::var_decl` from the **declaring initialiser**
(`T[N]` / `T[N](v)` / `malloc<T>(N)` with a constant `N`); nothing else writes it
and nothing invalidates it, so

```text
let a : i32[] = malloc<i32>(64);   // static_buf_count = Some(64)
a = malloc<i32>(4);                // still Some(64)
```

leaves a count *larger* than the real length. Every one of the four then
un-guards an access past the end.

**Why the field and not each gate.** A fifth reader would inherit the hazard by
default — which is how this one reached four. Repairing the field once means the
invariant is carried by the data: **a surviving `static_buf_count` names a
single-assignment binding.**

**Direction of conservatism.** Dropping a count that was in fact stable costs a
compile-time length: the access falls back to the header load it would have used
anyway, and the GEP to the flat `T [i]` shape. Keeping a stale one un-guards a
real overrun. So every write form counts, through the same
`hir_shared::local_writes::written_locals` scan `len_source` and `const_fold`
use, whose `HirLValue` match is exhaustive — a new place kind breaks the build
rather than reading as "not a write".

**Ordering.** Runs immediately **after** `len_source` (`requires =
["len_source"]`), which needs the raw counts in order to decide `Const` vs
`Header` at all, and **before** the other three consumers — `range` and
`bounds_dom` come later in the schedule, and codegen reads the field last of all.
The two passes are adjacent in the asserted `EXPECTED_ORDER`, so an accidental
reorder reddens there rather than in a miscompile.

This pass carries no `AnalysesRun` bit, and it is the one on this page whose
absence is not merely a lost optimisation: most stamps here default to the
conservative answer, whereas skipping this repair restores the stale count and
every consumer with it. What holds it is the asserted `EXPECTED_ORDER` row and
its own unit tests, not a runtime bit — so a schedule edit that drops it must be
read as a correctness change.

## `index_signedness`

Per-expression signedness stamps used by the i32 → i64 widening
codegen emits before every array GEP.

| Stamps onto | Field |
|---|---|
| `HirIndexExpr` | `idx_signedness: IndexSignedness` (`KnownNonNeg` / `Signed`) |
| `HirLValue::Index` | `idx_signedness: IndexSignedness` |
| `HirRangeBinary` | `signedness: RangeSignedness` (`BothNonNeg` / `MixedSigned`) |

Codegen picks `zext` vs `sext` for the GEP index and `ULT` / `SLT` for
the range comparison from the variant. Two-pass per function :
`nonneg::compute_nonneg_locals` collects the known-nonneg local set
(literal-≥-0 init, for-of induction over a non-negative range, for-in
over `0..len`, no later mutating write), then `stamp::stamp_block`
walks the body writing the variant on each index / range node. The
stamp walk rides the canonical `HirVisitMut`, so it descends into
write-path (lvalue) index targets as well — `arr[i] = …` gets the same
stamp as a read `arr[i]`, and an index local later reassigned negative
(including a reassignment performed through a lvalue index target) is
demoted on both surfaces.

The known-nonneg local set is a per-function `HashSet<LocalId>` private
to the analysis (`compute_nonneg_locals` builds it, `stamp_block`
consumes it in the same pass). The `RangeBinary` endpoints consult the same
proven-nonneg set: a range whose `lo` and `hi` are both provably `≥ 0` stamps
`BothNonNeg` (codegen then uses the `ULT` comparison), otherwise `MixedSigned`.
The set is never mirrored onto `HirLocal` or into codegen's `EmitState`; the
only durable output is the per-node `idx_signedness` / `signedness` variant
codegen reads.

## `scalar_signedness`

The scalar mirror of `index_signedness`: it stamps a `signedness:
ScalarSignedness` (`Signed` / `Unsigned`) on every `HirArithBinary`,
`HirCmpBinary`, and `HirCastExpr`, so codegen picks the signed vs unsigned
integer instruction (`sdiv`/`udiv`, the `S*`/`U*` compare predicates,
`sext`/`zext`, `sitofp`/`uitofp`) by reading the field rather than hard-coding
the signed form. The witness is the pure `HirType::scalar_signedness` (the
single producer): arithmetic and comparison read their `unified_ty`, a **cast**
reads its *source* operand type. Rides the canonical `HirVisitMut`, and runs
late in the analyses phase — after every transform that synthesises an
arithmetic / comparison / cast node (`const_fold`, `cse`, `licm`,
`auto_vectorize`, …) — so those nodes are stamped too.

Every Axle scalar integer is signed today, so the stamp resolves to `Signed` at
every node and the emitted IR is unchanged; the pass has **no `analyses_run`
bit** — the stamp defaults to the conservative `Signed`, so an un-run pass
cannot miscompile (it is verified through the emitted instruction, like
`trait_box_synth`). It exists so that an unsigned scalar type, once added, is
honoured with no codegen edit.

## `loop_unroll`

Combines the source-level `@vectorize` / `@unroll` annotation with
the heuristic detectors (small-trip + nested loops, non-affine
indexed reads, strided-scatter shapes) into a single sema-decided
directive.

Stamps `meta.unroll_directive: LoopUnrollDirective` (on the shared
`HirLoopMeta` carried by every loop payload — `HirForOfStmt`,
`HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt`). Variants encode small-trip +
nested loops, non-affine indexed reads, and strided-scatter shapes.
Codegen reads the variant at the latch and translates to
`!llvm.loop.unroll.count` / `!llvm.loop.vectorize.enable` /
`!llvm.loop.unroll.disable`.

The non-affine-read detector counts a **read-modify-write target** —
`a[v] += 1`, `a[v]++`, and the `a[v] = a[v] OP x` long-hand sema rebuilds
into the same node — as one of those reads: the slot is loaded before it is
stored, which is exactly the cache-missing load the boost exists to cover. A
*plain* store target (`a[v] = x`) is not: nothing is loaded through it.

## `loop_arena_scope`

Stamps `meta.arena_per_iteration: bool` (`HirLoopMeta`) on loop variants whose body
allocates into the arena without leaking refs past the iteration
boundary. Codegen wraps the body between `axle_arena_mark()` and
`axle_arena_reset_to_mark(mark)` so peak arena RSS stays bounded by
one iteration's footprint. See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

Conservative : any loop that observably leaks an arena value past the
iteration (returned, thrown, stored in a local declared outside the body,
passed as a call argument, or embedded in an aggregate / behind `&` / through a
cast) does NOT get the stamp — the function-level arena reset still releases it
at function exit. An "arena value" is detected by **origin, not by the
`ArenaRef` type**: `escape::arena::promote` rewrites `HeapAlloc` → `ArenaAlloc`
while keeping the original `HeapOwned<T>` annotation, so a type-only test is
blind to every auto-promoted value (the dominant case). A value is arena when it
flows from an `ArenaAlloc` node (directly or through a `Cast` / `Local` /
`Field` / `Index` / `Deref` / `AddrOf` chain), or carries the explicit
`HirType::ArenaRef` type.

## `trip_count`

Bounds how many times a loop runs, so codegen's back-edge `!prof` weight
follows a proven fact instead of a fixed guess.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirLoopMeta` (all four loop payloads) | `trip_count: HirTripCount` | `Unknown` / `AtMost(NonZeroU32)` |

Two shapes are proven, one per kind of induction.

**Additive** — `for x of lo..hi` / `lo..=hi` with two integer-literal
bounds, whose iteration count is the span itself: exact, so the weight
derived from it is exact too. The span arithmetic is not this pass's own:
it reads `hir_shared::trip_count::static_trip_count`, the single spelling
shared with the auto-vectoriser's profitability and empty-tail tests, so
the two cannot disagree about which loops are short. An empty or reversed
range (`5..0`) stamps `AtMost(1)`: the header is still visited once and
leaves by the exit edge.

**Multiplicative** — a capacity-doubling `while (cap < need) { cap = cap *
2 }`, bounded by how many times the entry value can be multiplied inside
its own integer type (58 from a floor of 16, in `i64`). The reasoning
lives in `hir_analyses::mul_induction`; the fact that makes it possible is
**positivity**, and it comes from the floor these loops are written with:

```axle
if (newcap < 16) { newcap = 16; }     // both paths leave newcap >= 16
while (newcap < need) { newcap = newcap * 2; }
```

The negated test is the whole proof — the fall-through reaches the loop
only because `newcap >= 16` already — so an `else` arm disqualifies the
shape, and a floor of `0` proves nothing (from `0` the multiplication
never moves and the loop does not terminate, which would make any bound
false rather than loose). A positive literal binding is the other accepted
proof. Two details are load-bearing and both were found by looking at real
HIR: `strength_reduce` has already rewritten `cap * 2` into `cap << 1` by
the time this runs, and lowering parks the body's single expression in
`result` rather than `stmts`.

This bound is **loose, not exact** — 58 against a truth of one or two
doublings — which is adequate because of the saturation rule below: the
alternative is 1024.

Everything else stays `Unknown` — `do-while`, C-style `for`, a `for-of`
over a runtime bound, and any `while` whose growth or positivity is
unproven. `Unknown` is exactly the weight every loop carried before the
stamp existed, so a prover that gives up forfeits a refinement and never
mis-states one.

Codegen turns the bound into a ratio in
`optimization::metadata::branch_weights` — a loop of `n` iterations
visits its header `n + 1` times and leaves on the last, so a proven bound
of `n` weights the back-edge `(n, 1)`; a bound at or above the `Unknown`
default saturates there, so proving a loop *long* never weights it hotter
than leaving it unproven. That makes the whole mechanism one-directional:
every loop is weighted either exactly as before, or strictly less hot
because a bound was proven. The two attach sites read it through
`HirLoopBuilder::with_trip_count` and `RangeLoopPlan::trip_count` — the
literal bounds are in scope at the range-loop compare, and codegen still
does not read them (CONV-001).

**Ordering.** Sits with the other per-loop stamps, immediately after
`loop_unroll`, and therefore after the `auto_vectorize` transform: it sees
the rewritten vector main loop and its residual tail rather than the
pre-rewrite loop that neither of them is. No `AnalysesRun` bit — the
metadata is advisory, so an un-run pass forfeits a refinement and cannot
miscompile (like `range` / `div_guard`). The `while` stamp is applied from
`visit_block` rather than `visit_stmt`, because the positivity proof lives
in the **preceding sibling statement**, which a per-statement visit cannot
see.

## `param_abi_attrs`

Stamps the per-type / structural three of `abi_attrs: ParamAbiAttrs` —
`nonnull`, `noundef`, `noalias` — on every `HirParameter` (the other
three, `readonly` / `writeonly` / `nocapture`, are stamped by the
separate `param_ref_attrs` pass below). Codegen reads the booleans and
applies the matching LLVM `nonnull` / `noundef` / `noalias` parameter
attribute without re-inspecting the HIR type — `ParamAbiAttrs` is the
single ABI-attribute surface a parameter carries.

`nonnull` / `noundef` are type-derived (predicate
`HirType::is_nonnull_pointer`, the single source of truth shared with
the load-side analysis below; `noundef` holds universally). `noalias`
combines two sound sources, OR-ed, and this is the **only** place it is
decided:

- the explicit source `@noalias` annotation, carried into `abi_attrs`
  at parameter lowering and preserved by this pass;
- the **structural** rule: an `own<T>` pointer parameter that is the
  **lone pointer parameter** of its function. With no sibling pointer
  parameter there is nothing for it to alias, so `noalias` holds
  regardless of what the caller passes. A function with two or more
  pointer parameters gets no structural `noalias` — Axle does not reject
  mutable aliasing (`let b = a; f(a, b)` hands two parameters one
  buffer), so stamping every `own<T>` pointer would be a miscompile.

The lone-pointer count is computable here because the pass has the whole
function in hand; the pointer-ness predicate mirrors codegen's
`param_abi_type` lowering (pointer-like / `String` / `Array` / raw `Ptr`
/ function pointer / non-handle `User(class)`; stdlib handle classes
lower to `i64`, not a pointer). Codegen reads the three booleans and
applies the matching LLVM attribute without re-inspecting `HirType`.

## `param_ref_attrs`

Stamps the body-walk three of `ParamAbiAttrs` — `readonly`, `writeonly`,
`nocapture` — from one read-only walk of each function body. These are
**not** derived from an ownership keyword (`OwnershipKind::Borrowed` is
the default and is *not* enforced read-only — every `self` is `Borrowed`
yet a method writes `this.field`), so reading them off the keyword would
be a miscompile. The walk is a conservative over-approximation of
"written-through", "read-through", and "escapes":

- **`readonly`** — no write lvalue roots at the parameter (`p.f = …`,
  `p[i] = …`, `*p = …`, `p.f++`, an `ArrayFill`/`ArrayCopy` into `p`)
  **and** the pointer never escapes (a captured copy could be written
  through an alias later).
- **`writeonly`** — the mirror: the body writes through the parameter,
  reads none of its pointee, and never captures it. A read `Field` /
  `Index` / `Deref` / `TupleAccess` receiver, a read-modify-write target,
  or an `ArrayCopy` source marks it `read` and kills the bit; only a
  direct store is read-free (a deep-projection write is conservatively a
  read). A **dynamic array `T[]`** is excluded outright — codegen's bounds
  guard loads the length header *through* the parameter, a read the HIR
  never carries. Mutually exclusive with `readonly`.
- **`nocapture`** — the pointer never reaches a capturing position
  (returned, thrown, stored, passed to a call, spawned, closure-captured,
  `&p`) **and** its type is an escapable-ref shape (`Array` / `Function` /
  `Task` / `Future` / `Ptr` excluded).

A wrong `readonly` lets `-O2` delete a store, a wrong `writeonly` drop a
load, a wrong `nocapture` reuse a live allocation — all silent
miscompiles — so any unmodelled use defaults to the disqualifying case.

## `load_abi_attrs`

Stamps two load-ABI facts. The `nonnull` fact rides two load paths, both
via the `HirType::is_nonnull_pointer` predicate shared with
`param_abi_attrs`:

- **Field loads** — `load_attrs.nonnull` on every `HirFieldExpr`
  (`Field` and `SafeField`). For `SafeField` (`obj?.field` →
  `expr.ty == Nullable(inner)`), the analysis peels the Nullable wrapper
  before testing, so the inner load — emitted inside the
  receiver-non-null branch — gets the correct `!nonnull`.
- **Local loads** — `HirLocal::load_nonnull: bool`. The bare `Local(id)`
  read carries no access-node payload, so the fact lives on the binding;
  codegen reads `cg.current_local(id).load_nonnull` and stamps `!nonnull`
  on the local-load instruction (mirror of the field-load path, §6.2).

The `dereferenceable` fact rides the field-load path only:
`load_attrs.dereferenceable: Option<TypeId>` holds the **pointee class
id** when the field materialises an `own` / `shared` / `borrow` /
`arenaref` of a user class (`weak` excluded — its payload may already be
freed). The eligibility mirrors the parameter-side
[`attrs/param_attrs/dereferenceable.rs`](../../codegen/optimization/attrs-param.md)
gate. The *size* `N` is deliberately **not** stamped here: codegen
projects `abi_size` off its authoritative `TargetData` layout, so sema
and codegen cannot drift on an over-stated `N` (which would be a UB
speculative read). Codegen attaches `!nonnull` / `!dereferenceable(N)`
from the stamps instead of testing the HIR type. The `noundef` slot
still needs a witness the load site doesn't always carry.

## `call_effects`

Stamps two per-call-site facts on `HirCallExpr.effect`:

- `tail_position` — a projection of `program.tail_call_sites` (computed
  by `tail_call`) onto the owning call node (`TailPosition::No` →
  `::Tail`). Codegen reads the local field to apply the LLVM `tail`
  qualifier rather than consulting the `HirNodeId`-keyed set per call.
- `preserves_caller_locals` — whether this specific call provably
  cannot clobber the caller-visible state codegen caches (locals via
  `local_load_cache`, heap pointers via `heap_ptr_cache`), so the
  caches survive across it. `true` for a non-throwing `Function` target
  whose args are all by-value scalars (no pointer could alias a caller
  local), a side-effect-free `Builtin`, or a pure `VectorBuiltin`;
  conservatively `false` for methods / ctors / throwing / pointer-arg
  calls. Codegen clears the caches exactly when this is `false`.

This is a per-call-site fact (it depends on *this* call's args), not a
per-function one — hence it belongs on the node, not the callee. Sema
stamps it so codegen reads the field instead of re-deriving the alias
safety (CONV-001, §6.2). Must run after `tail_call` and `may_throw`.

## `tail_expr`

Stamps `HirFunction::tail_expr_returns: bool` — `true` when the body
ends in an implicit tail expression (`body.result`) whose value must be
routed into a real `ret`, i.e. both the declared `return_type` and the
promoted `effective_return_type` are non-Unit. Codegen's `lower_body`
reads the field to choose the tail-return path vs the fall-through
default-return path, instead of re-deriving the shape from
`body.result` + the two return types. Must run **after**
`main_signature` (it reads `effective_return_type`; `void main`
promoted to `i32 main` still keeps `return_type == Unit`, so the tail
of `fn main() : void { … }` stays a statement, not a return value).

## `zero_init`

Stamps the program-level `HirProgram::requires_zero_init:
HashMap<TypeId, bool>` — for every class type, whether a fresh
allocation needs a pre-ctor `memset(self, 0)` (`true` when no
registered ctor or `!ctor_inits_all`). The fact is per-*type* (it
depends only on the allocated type's ctor, not the allocation site),
so one map keyed by `TypeId` serves both the `*Alloc` HIR nodes and the
bare-`Foo(args)` constructor-call path. Codegen's `alloc/heap.rs` reads
the map (absent key → `true`, conservative) instead of re-combining its
`constructors` index with `ctor_inits_all`. Must run **after**
`ctor_init` (it reads `ctor_inits_all`).

## `subclass_closure`

Per-**exception** transitive subclass list (catch dispatch is
exception-only), populated once after the type table is finalised.

| Stamps onto | Field |
|---|---|
| `HirProgram` | `subclass_closure: HashMap<TypeId, Vec<TypeId>>` |

Each entry `subclass_closure[parent]` lists `parent` itself followed
by every **exception** whose `base` chain reaches `parent`, in
declaration order. Codegen's exception dispatch reads it through the
`HirProgram::catch_closure(expected) -> Vec<TypeId>` query (O(1) per
catch, falling back to `[expected]` for an unregistered id) instead of
recomputing the transitive exception subclass closure per catch arm (O(N×K)
for N exceptions and K catches) or holding its own `catch_id_set` in codegen
state.

## `rtti_layout`

Which classes may **drop** their leading `__type_id` RTTI header. A
class's tag is read at exactly two sites — an `x is T` check and a trait
method dispatch, both loading the leading word off the object pointer — so
a class whose objects reach neither never has its tag read and can lay out
with no header, halving a small leaf (`{ i32 tag, i64 v }` → `{ i64 v }`)
and eliding its per-allocation tag store.

| Stamps onto | Field |
|---|---|
| `HirProgram` | `tagless_classes: HashSet<TypeId>` (the **negative** set) |

A class is tagless iff it is a non-throwable `Class` that is: not in any
inheritance relationship (no `base`, not a base), not a trait implementer
(absent from `trait_dispatch_rows` / `trait_impl_closure`), never the receiver of
a `TypeCheck`, and **not a stdlib class** (`stdlib_classes` — its layout is
frozen in `stdlib.bc`, so the user unit must reproduce the header). Stored
as the negative set so an un-run pass keeps every header (the safe
default); the pass is a **no-op during the stdlib self-build**
(`is_stdlib_build`) so `stdlib.bc` and every user unit agree on the shared
layout. Codegen reads it only through `ProgramCodegen::class_has_rtti_header`
/ `class_carries_tag` (`rtti_tag`), which gate the slot, the field-index
shift, and the tag stamp together.

## `shared_weak_usage`

Whole-program proof that no `Weak<T>` can exist, unlocking the direct
last-strong-drop free.

| Stamps onto | Field |
|---|---|
| `HirProgram` | `program_weak_free: bool` |

`true` iff no `HirExprKind::Downgrade` node and no `HeapWeak` type appear
anywhere in the program. A `Weak` only comes from `Shared::downgrade`, and the
stdlib is itself `Weak`-free, so a program with neither can never hold a weak
reference: every shared object's weak count is invariably `1`. Codegen's
last-strong drop (`alloc::refcount::emit_refcount_dec_with_drop`) then releases
the block through `axle_shared_dealloc` (a bare `dealloc`) instead of
`axle_shared_free` (an atomic weak decrement + `Acquire` fence) — the codegen
`Acquire` fence guarding the cross-thread strong hand-off is unchanged, so only
*which* free runs differs, never the synchronisation. Conservative and stored
positively, so an un-run analysis leaves it `false` (the full weak-aware free —
the safe default).

## `ffi_string_ownership`

Per-function flag on every `HirLocal` that holds an owned `AxleString`
returned from a `#[axle_native]` shim. Stamps
`HirLocal::owns_ffi_string: bool`. Codegen emits the runtime
`axle_string_free` of the underlying buffer at function exit for
stamped locals.

A candidate is disqualified (flag dropped) when it is reassigned,
returned, parked in a longer-lived aggregate / non-local lvalue, or
**moved into a callee `own` parameter**. The move case resolves the
callee through the shared `hir_shared::ownership_facts::OwnershipFacts`
— the same table `drop_insertion` and the escape promoter consult — so
a string handed to an `own` parameter is never freed both by the callee
and by this pass's scope-exit `axle_string_free`. Two conservative
widenings sit on top (`arg_is_moved`): an unresolved callee (no static
parameter list) is treated as a move, and **any `Method` target** is
treated as a move regardless of its declared convention — a user-class
method can park a borrowed argument in a field it owns with no
ownership annotation to capture it. Dropping the flag leaks
(memory-safe); the conservative direction is always to drop.

The ownership flag lives on the HIR (`HirLocal::owns_ffi_string`),
read off the field — codegen keeps no `EmitState` mirror set.

## `intrinsic_lowering`

Per-function stamp on every faithful-libm `native fn` binding. Reads
`HirFunction::link_name` and, when the symbol is one of the
whitelisted 1:1 IEEE operations (`sqrt` / `fabs` / `floor` / `ceil` /
`trunc` — the single source of truth is `axle_common::abi::libm_symbol`),
stamps `HirFunction::intrinsic: Option<IntrinsicLowering>` with the
matching variant; every other function keeps `None`.

Codegen's function-call lowerer reads `callee.intrinsic` off the
resolved callee: a `Some(kind)` emits the `@llvm.<op>.f64` intrinsic on
the single `f64` argument (one native `sqrtsd` / `vroundsd` / …)
instead of a `call @<sym>` into libm — the `clang` / `gcc` / `rustc`
lowering. Codegen never inspects the symbol name to pick the intrinsic
(CONV-001); the choice is the stamped fact.

Scope is deliberately narrow: only the faithful single-`f64` rounding /
sign / root operations, where the LLVM intrinsic is a
correctness-preserving identity for the libm symbol. The
transcendentals (`sin` / `exp` / `pow` / …) are excluded — their
`@llvm.*` forms still lower to a libm call **and** carry distinct errno
/ precision contracts, so there is no speed win and a real risk of
semantic drift.

## `thread_locality`

Per-**class** proof that a `Shared<T>` handle never crosses a `spawn`
boundary, so its strong-count traffic can drop from an atomic
increment/decrement to a plain load/add/sub/store. Runs **after**
`trait_dispatch_rows` (it resolves a `spawn` through a trait-typed receiver to
every concrete override via the finalised dispatch table).

| Stamps onto | Field |
|---|---|
| `HirExprKind::RefcountInc` / `RefcountDec` | `atomicity: RefcountAtomicity` (`Atomic` default / `Plain`) |
| `ArrayElementCleanup::RefcountDec` (a `FreeArray` / `ReclaimSlot` slot cleanup) | the same `atomicity` field |
| `HirProgram` | `thread_local_shared_classes: HashSet<TypeId>` — the raw per-class set, for the handful of codegen sites with no HIR refcount node to stamp (a bare-pointer inc/dec on a value already in hand: a closure capture, an env-drop, `Shared::try_unwrap`) |

The stamp is per-**class**, not per-allocation: two aliases of the same
class read the same fact, so aliasing / reassignment can never inc
atomically at one site and non-atomically at another — the same
CONV-001 discipline as `idx_signedness`.

**Algorithm** (`hir_analyses/thread_locality/`): compute an `escaping`
class set, then `thread_local = universe \ escaping`.

1. **Seed from every `Spawn` site** (`seed::seed_spawn_sites`) — the
   spawned argument's own static class, plus every param / return /
   receiver class of the spawn's resolved target(s): a direct call
   (resolved through the shared `OwnershipFacts`), a virtual/trait
   dispatch (every concrete override in `trait_dispatch_rows`), an explicit
   constructor target, or a `spawn new Class(args)` allocation (recovered
   via `HirExpr::allocation_ctor_type`, since it lowers directly to a
   `HeapAlloc`, never a `Call`).
2. **Seed from every `native`-bodied function's signature**
   (`seed::seed_native_functions`) — the FFI boundary is a thread channel
   this analysis cannot see through (the runtime side may hand the value
   to an OS thread the HIR has no view of), so every `native fn`'s
   params/return are conservatively escaped.
3. **Close over the class-field graph** (`seed::close_over_field_graph`)
   — a bounded worklist walk from every seeded class over its fields
   (including inherited ones, via `HirProgram::base_chain`) and enum
   variant payloads. A field that is (or is an array of) a class pushes
   that class onto the worklist; a field that is specifically
   `Shared<D>` / `Weak<D>` additionally marks `D` itself as escaping (the
   shared block is reachable from an already-escaping object graph).
4. **Bound to the `universe`** (`stamp::collect_universe`) — every class
   named by a `RefcountInc` / `RefcountDec` / `SharedAlloc` node, an
   `ArrayElementCleanup::RefcountDec` slot cleanup (including the cloned
   statements in `HirProgram::call_site_unwind_cleanups`, the synthesized
   post-call unwind edge), or a `Shared<D>` / `Weak<D>` field type
   anywhere in the program. A class outside this set is never looked up
   by codegen, so including or excluding it is a no-op — bounding to it
   just keeps the stamped set small.

`thread_local = universe \ escaping` is then stamped in place
(`stamp::stamp_atomicity`) onto every refcount node and slot cleanup —
including the `call_site_unwind_cleanups` copies, so a class's normal-exit
and unwind-edge decrements never disagree — and the raw set is stored on
`HirProgram::thread_local_shared_classes`.

**Conservative by construction**: the seeds and the field-graph closure
only ever *add* to `escaping`, never remove from it, so a class this pass
cannot fully account for stays on the safe (atomic) path. No
`analyses_run` bit — an empty output (an un-run pass, or a program with
no `Shared<T>` at all) keeps every class on the atomic path, which is
always correct, merely unoptimised, like `range` / `div_guard` /
`trait_box_synth`.

**Soundness precondition**: `spawn` and `native fn` are the only thread
channels this analysis models. A covert channel — any other mechanism
that could hand a `Shared<T>` handle to a second thread outside those two
surfaces — would make a `Plain`-stamped class unsound.

## `address_taken`

Program-level stamp: `HirProgram::address_taken: HashSet<FunctionId>` —
the functions referenced **other than as the callee of a direct call**,
which codegen must keep on the C calling convention. Runs last (after
`trait_dispatch_rows` fills the dispatch table and async lowering stamps
`async_frame`) and unions the three indirect-reference edges the current
HIR surface admits:

- every `FunctionId` in a `trait_dispatch_rows` slot — trait dispatch selects
  the concrete body by the receiver's `__type_id` and calls it `ccc`;
- every `spawn` target (the walked `Spawn` inner call / `new Class`
  ctor) — the synthesised `__axle_spawn_thunk_*` calls it `ccc`;
- every async resume function (`async_frame.is_some()`) — driven only
  through the runtime's `axle_coro_create` function pointer.

Codegen's calling-convention policy reads this set: an `Internal`,
non-address-taken **free** function is stamped LLVM `fastcc` on its
definition (`functions/declare.rs`) AND every direct call site
(`expr/calls.rs`), through the single `is_fastcc_eligible` predicate — a
decl↔call convention mismatch is UB, so both sides gate on the identical
fact (CONV-001). Constructors / destructors / methods stay `ccc` (they
are invoked through direct paths outside the call lowerer); a function in
`address_taken` stays `ccc` on both sides. An empty set (un-run pass)
keeps every function `ccc` — correct, merely unoptimised.

## `nonneg_params`

Interprocedural extension of `range`'s `HirProgram::nonneg_values` stamp
(`HashMap<HirNodeId, Interval>`). `range` analyses each function in
isolation, so a helper's parameter reads as ⊤ and every internal `/` /
`%` whose non-negativity flows *through the parameter* stays signed
(`sdiv` / `srem`, and the sign-correcting power-of-two `/2` sequence
`ashr ..., 63; lshr ..., 63; add; ashr ..., 1`). `nonneg_params` seeds a
fully-visible free function's integer parameters with the join of their
proven call-site argument intervals, then re-runs the `range`
interpretation on the callee body — proving the internal operands
non-negative, so codegen's `ops::arith` picks `udiv` / `urem` (and the
bare `lshr` for a `/2`), exactly as for an intraprocedural non-negative
operand. Runs last, after `range` (which fills the call-argument
intervals it reads) and `address_taken` (its visibility witness).

| Stamps onto | Field | Effect |
|---|---|---|
| a callee's internal `Div` / `Mod` operand nodes | added `HirNodeId → Interval` entries in `HirProgram::nonneg_values` | codegen picks `udiv` / `urem` / `lshr` |

**Soundness.** The default is "parameter not seeded" → signed lowering
stays → always correct; a wrong seed is a silent miscompile (`udiv` on a
negative). A parameter is seeded ONLY on proof that no caller can pass a
negative:

- the function is a plain **free** function (call args map 1:1 to
  params), non-native, not `main`, no `@link_name`, not a generic
  template / carried / async body;
- it is **not** `address_taken` — that set captures every non-direct-call
  reference (vtable slot, `spawn` thunk, async resume, function value), so
  its absence proves the only references are the enumerated direct
  `Call(Function)` sites;
- the compilation is a final binary carrying a `main` entry (so every
  other user function has LLVM-internal linkage — no separately-compiled
  unit can call it) and is not the stdlib blob.

The seed is the **join of the callers' proven `nonneg_values` intervals**
(a sound over-approximation of each argument's runtime value) or a
non-negative literal; a single unproven site drops the whole parameter.
Non-negativity is never inferred from an argument's *shape* — `a * a` is
not treated as non-negative (it wraps negative for large `a`); its
non-negativity, when real, arrives through `range`'s interval on the
argument, which actually bounds `a`. Scope is signedness only
(`sdiv`↔`udiv`, the signed `/2` sequence ↔ `lshr`) — value-equivalent on
non-negative operands; the divide-by-zero guard is untouched (`>= 0` does
not imply `!= 0`). No `AnalysesRun` bit — an un-run pass keeps the signed
form, like `range` / `div_guard`. Single tour (pessimistic start, seed
only on proof), so recursion / mutual calls are handled soundly.

## See also

- [`value-range.md`](value-range.md) — the guard-elision siblings
  `div_guard` + `range` (the bounds-check-elision counterpart to
  `index_signedness`'s GEP path)
- [`effects.md`](effects.md) — `may_throw` + `purity` + `termination`
- [`shape.md`](shape.md) — `arena_usage` + `ctor_init` + `loop_shape` + `main_signature`
- [`tail-call-inline.md`](tail-call-inline.md) — `tail_call` + `inline_decision`
- [`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md) — codegen consumer for most stamps above
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — `HirAllocStrategy` lowering matrix
- [`../../memory/tiers/shared-refcount.md`](../../memory/tiers/shared-refcount.md) — `Shared<T>` / `Weak<T>` lifecycle codegen reads `thread_locality`'s stamp against
