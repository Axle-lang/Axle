# Vectorisation engine — whether a counted loop becomes lanes, and how

`axle_sema_kernel::vectorize` (L0, R-09) is the decision a loop vectoriser makes,
written once. A caller states its loop in a small vocabulary that says what the
loop *computes*; the engine answers with a plan that names every choice, or the one
reason the loop stays scalar. It names no Axle type: the caller's opaque ids stand
for its buffers, temporaries and accumulators.

**What it is.** A description (`Loop`), a legality check, a planner and a verdict.
**Why it matters.** The question "is this loop safe to run as lanes?" has several
sound answers that differ in one corner (an aliasing store, a trapping lane, a
reassociated float sum). Held in one place the corner has one answer, tested once,
and a second consumer cannot disagree. **How to read it.** The table of modules,
then the dependence rule, then the plan.

| Module | Carries | Engine guarantees | Caller must guarantee | Consumer |
|---|---|---|---|---|
| `description` | `Loop`: the trip count, the start, the expression arena (`Expr`), the statements (`Stmt`), the proven-distinct buffer pairs | an id that names nothing, or a node that reads a later one, is a refusal (`MalformedDescription`), never a panic | each access index is a `Recurrence` over `INDUCTION_LEVEL` with the induction's first value as origin; a value it broadcasts is one the body never writes; a form it cannot express is `Opaque` | `axle_sema_passes::hir_passes::loops::auto_vectorize::enter` |
| `access` | `Access`: a buffer, an index `Recurrence`, the guard its scalar access owed; `AccessShape` | a stride outside that range, a backward walk or a runtime offset is a refusal (`NonUnitStride`, `OffsetNotConstant`); a member outside its record is `InterleaveOffsetOutsideStride` | the index is the one the scalar access computed, so `3 * i + 1` is member 1 of a record of 3 | the same |
| `lane` | `Lane { bits, class }`: signed, unsigned or float, with its width; `Lane::can_hold` says whether a literal is one the lane represents exactly | a width with no vector form is refused (`LaneNotVectorisable`) | the class is the language's own for the scalar type | the same |
| `operators` | `BinaryOp`, `UnaryOp`, `CompareOp`, `MaskOp`, `TrapRisk`: what a node computes with | a bitwise or shift operator over floats, a remainder over floats and a shift count that varies are refusals | `TrapRisk::May` where a lane the scalar loop skips could trap | `check` |
| `mask` | which nodes hold a mask, how many the loop computes, and where a mask may be read | a mask read as a number is `MaskUsedAsValue`, a non-mask where a mask is expected is `MaskExpected`, masks agree by width alone | masks are only comparisons, joins, negations and temporaries bound to them | `check`, `Plan::is_mask`, `Plan::masks_computed` |
| `check` | every reason a loop stays scalar | the first reason found, as a `Refusal` variant | the `Target`'s float contract is the function's | `plan` |
| `plan` | `Target` in; `Plan` out: lanes, remainder (`Tail`), accumulators, cleanup, fused multiply-adds, guards owed | total — every description gets a `Verdict`; `#[must_use]` | the target's register widths are the code's, not the compiling machine's | `axle_sema_passes::hir_passes::loops::auto_vectorize::leave` |
| `floor` | `TripEvidence` (`Exact` or `Ceiling`): is a loop too short for a floor in iterations | one answer for every reader | what was proven about the count | the plan, the `loop_unroll` directive ladder, the `short_trip` refinement |
| `refusal` | one `Refusal` variant per reason | no text: the consumer words each in its own journal, behind an exhaustive `match` | — | `auto_vectorize/refusal.rs` |

`AccessShape` is one element per iteration at an offset, or one *member* of a record of 2 to `MAX_INTERLEAVE_STRIDE` elements.

```text
caller's loop ──► description::Loop ──► plan(&Loop, &Target) ──► Verdict
                  (one translation in)   check ─► decide           │
                                                          Vectorise(Plan) │ Refuse(Refusal)
                                                                   ▼
                                                          (one translation out)
```

## The dependence rule

A vector iteration loads a whole chunk before it stores one, so a lane may read
what a *later* lane stores, never what an *earlier* one does. For every load at
offset `k` and every store, in body order, whose buffers may overlap (every pair
the caller has not proven distinct, and a buffer with itself):

A member of a record read at a stride counts as carried against any aliasing store.

| Load | Store | Verdict |
|---|---|---|
| `k < 0` | any | `LoopCarriedDependence` — it reads what an earlier iteration wrote |
| `k ≥ 0` | after the load | fine — the load sees the value the scalar order would |
| `k ≠ 0` | before the load | `LoopCarriedDependence` — the chunk's store already changed a lane the scalar loop had not yet reached |
| `k = 0` | before the load | fine — the same lane, the value the scalar loop wrote |

The same argument makes an *overlapping final vector* sound only when no stored
buffer may overlap a loaded one and nothing reduces: replaying an iteration then
changes nothing.

## Records read at a stride

An access whose index advances by `s` elements per iteration (`2 ≤ s ≤
MAX_INTERLEAVE_STRIDE`) reads *member* `m = offset` of record `i`. The vector
loop reads a chunk's records whole — `s · lanes` elements in one wide load — and
keeps one member per access, so the engine accepts a record only when that read
touches nothing the scalar iterations did not:

| Rule | Refusal |
|---|---|
| every member offset is in `[0, s)` | `InterleaveOffsetOutsideStride` |
| the members the body reads, per `(buffer, stride)`, cover `0..s`: a wide read of a record with a member missing would touch the elements of the gap | `InterleaveGroupHasGap` |
| no buffer read at a stride may overlap a buffer the body stores into | `InterleavedBufferMayBeWritten` |
| a store is at the induction's own element | `NonUnitStride` |

The wide read comes before the chunk's stores, where a later lane's read would have followed an earlier lane's write. The proof is the caller's distinct pairs; a buffer is never distinct from itself.

A restated guard of a member walks the record: `OwedAccess` carries the stride, so
the last index checked is `s · (end − 1) + member`. A load under a select arm is
reached only when the same `(buffer, shape)` is read unconditionally, the members
of a record included.

`OwedAccess::elements_read` answers how far a restated guard must reach from the index it names: `stride - member` for a member inside its record, the whole record for a member outside it (below the record, at its end, or at an extreme offset).

The arithmetic never leaves the record width and cannot overflow.

## Masks

A comparison produces a mask: the lanes where a relation holds. The engine
treats a mask as a thing of its own, not as a value of any lane
(`mask.rs`, `Plan::is_mask`, `Plan::masks_computed`).

| Node | Is a mask when |
|---|---|
| `Compare` | always |
| `MaskBinary { And \| Or }` | always; both operands are masks of one lane width |
| `MaskNot` | always; the operand is a mask |
| `Temp` | the `let` that defines it binds a mask |

A mask is read by three things, and refused anywhere else
(`MaskUsedAsValue`):

| Reader | What it takes the mask for |
|---|---|
| a `Select`, as its condition | the lanes that take the first arm |
| `MaskBinary`, `MaskNot` | the masks it joins or negates |
| a `let` | a name for it; later reads are the temporary |

A joined mask evaluates both operands for every lane, where the scalar test
skips the right one after a decisive left one. The right operand is therefore
walked like a select arm: a load under it is *speculative* and is accepted only
when the iteration reads the same `(buffer, offset)` anyway
(`SpeculatedLoadUnreached`).

A mask has a width and no class: the lane of a mask node says how wide its
vector is, masks join, negate and select by width alone (`MaskWidthMismatch`),
and the caller builds a mask node as the integer mask of that width, `-1` where
it holds and `0` elsewhere. A select condition or an operand of a mask operation
that holds no mask is `MaskExpected`, one refusal for one fault.

`Plan::masks_computed` counts the masks the vector loop builds: a comparison, a
join and a negation each count one, and a read of a named mask counts none, so a
mask read by two selects is one mask.

The per-node checks run before the mask-use check, so a loop that breaks both is
refused for the per-node reason first. A temporary defined twice is named by its
first `let`, and the statement checks refuse the second.

## Bounded walks

Every walk over the description's expression tree stops at one visit budget,
`EXPANSION_LIMIT`
(`crates/2-sema/axle_sema_kernel/src/vectorize/legality/loads.rs`), and answers
`Refusal::TooLarge` past it: the load walk of a statement (a chain of joined
tests included: each clause is a few nodes of the budget) and the uniformity
walk of a shift count (`check.rs::is_uniform`).

A shared operand is visited once per path to it, so a description built as
layered sharing is exponential in its depth; the budget makes the cost and the
stack independent of the description.

## The claim about a lane index

The index of a lane access is `counter + base + offset`, a sum the exit door
builds. The plan states what is proven about it for the plain-element accesses
whose scalar guard covered the range (`GuardOwed::Precheck`, restated, or
`GuardOwed::Proven`, a literal span inside the buffer's constant count), and for
no other:

| Offset | First value | Claim |
|---|---|---|
| `0` | a non-negative literal | `NoWrap` |
| `0` | unknown | `NoSignedWrap` — the counter may be negative |
| `< 0` | a non-negative literal | `NoSignedWrap` — mixed signs cannot overflow |
| `> 0` | a non-negative literal and a literal trip count that keeps the last index in the type | `NoWrap` |
| any other | | none: a runtime end may sit within the offset of the type's ceiling |

The claim needs a signed counter: `Loop::counter` says which. The vector loop only
runs a chunk whose last lane is inside the range, which is what makes an offset of
zero or below structurally unable to pass the end.

## Speculated lanes

A `Select` evaluates both arms for every lane, and a joined mask evaluates its right
operand for every lane. A load under an arm or under a right operand, however
deeply nested, is accepted only when the iteration reaches the same
`(buffer, offset)` anyway — an unconditional load or the destination of a store —
so no lane touches memory the scalar loop would not
(`SpeculatedLoadUnreached`). A `Binary` flagged `TrapRisk::May` is refused
anywhere.

## The plan

| Field | Decided by |
|---|---|
| `lanes` | the widest lane in the loop divides the widest register; halved down to the narrowest until a constant trip count fills it (a runtime count fills any) |
| `tail` | `Empty` for a literal trip count that is a multiple of `lanes`; `Overlap` when the replay is sound (`Always` for a literal count, `WhenRoom` for a runtime one); else `Scalar` |
| `accumulators` | a reduction splits across up to `Target::max_accumulators`, fewer when a literal count cannot fill them |
| `cleanup` | a single-vector cleanup loop is `Needed` unless a literal count is a multiple of the interleaved chunk |
| `fused` | float additions with a product operand, when `Target::contraction` is `Fuse` |
| `guards` | the guarded accesses to restate once (deduplicated, each with its stride), and the literal start every guarded index must keep non-negative |
| `exact` | the plain-element accesses whose lane index addition carries a no-overflow claim, and which one ([the claim about a lane index](#the-claim-about-a-lane-index)) |

Every guard reaches the end of the whole range, never the aligned end of the vector span: the scalar remainder traps on the same element, so the check only moves the abort earlier, and the range's own bound is a term a bounds analysis can relate to a length.

## Float contract

A float reduction is refused unless `Target::reassociation` is `Allowed`. A bitwise reduction over floats is always refused.

A float conversion is admitted only where the baseline target has a packed instruction (`Lane::has_packed_conversion_to`). A float into an integer saturates, which none does.

A float negation flips the sign bit of every lane, so it is lane-for-lane the scalar one. Element-wise float operations are lane-for-lane identical to the scalar ones.

## Consumers

- `axle_sema_passes::hir_passes::loops::auto_vectorize` — the entry door
  (`enter/`) describes a `for … of`, the exit door (`leave/`) builds the plan as HIR.
  [`../../simd/auto-vectorize.md`](../../simd/auto-vectorize.md) says what the pass
  recognises and how each refusal is worded.

## See also

- [`../kernels.md`](../kernels.md) — the L0 kernels overview
- [`induction.md`](induction.md) — the `Recurrence` an access index is
- [`../../simd/auto-vectorize.md`](../../simd/auto-vectorize.md) — the pass around the engine
- `crates/2-sema/axle_sema_kernel/src/vectorize/` — `vocabulary/` (`description.rs`, `operators.rs`, `access.rs`, `lane.rs`), `legality/` (`check.rs` with `statements.rs`, `loads.rs`, `interleave.rs` and `mask.rs`), `verdict/` (`plan.rs`, `exact.rs`, `floor.rs`, `refusal.rs`)
- Guard: `crates/2-sema/axle_sema_kernel/src/vectorize/tests.rs` and `mask_tests.rs` beside it

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A shift whose count differs per lane, a remainder over floats, a float into an integer, a 64-bit integer into a float | refused (`ShiftCountVaries`, `RemainderOnFloat`, `ConversionWithoutPackedForm`) | a per-lane count rule in `legality/check.rs::is_uniform`; a target that has the packed instruction (AVX-512DQ `vcvtqq2pd`) in `Lane::has_packed_conversion_to` |
| A store at an offset from the induction | refused (`StoreNotAtInduction`) | an offset on `Stmt::Store` and the matching dependence rows |
| Loops with more than one induction level | not describable (one `INDUCTION_LEVEL`) | a nest description over the `Recurrence`'s other levels |
