# Signedness decisions

**What.** Four stamps that choose between signed and unsigned machine
instructions: the widening of an index, the comparison of a range's bounds, the
scalar arithmetic and comparison instructions, and the interprocedural
non-negativity of a function's parameters.

**Why.** The same bits mean different values under the two readings. A `u8` of
`250` sign-extended becomes `-6`, so an in-bounds index traps. A `u32` range bound
past `i32::MAX` compared signed reads negative, so the loop runs no iteration. The
choice is a fact about the value, so sema decides it and codegen reads it. Codegen
must never guess the sign from the type alone.

**How.** Each stamp is written by one sema pass onto a node or a side table, and
read by the emitter of that node:

```text
index_signedness  ──▶ HirIndexExpr.idx_signedness / HirRangeBinary.signedness  ──▶ mem::index::gep, loops::range::plan
scalar_signedness ──▶ ArithBinary / CmpBinary / BitBinary / Cast .signedness   ──▶ ops::arith and the cast emitters
nonneg_params     ──▶ DivFacts.lhs_range / rhs_range (+ HirProgram.nonneg_values) ──▶ ops::div_guard::plan (udiv / urem / lshr)
```

## The stamps at a glance

| Stamp | Field | Writer pass | Reader (codegen) | Meaning |
|---|---|---|---|---|
| `index_signedness` | `HirIndexExpr.idx_signedness`, `HirLValue::Index.idx_signedness` | `hir_analyses::arithmetic::index_signedness` | `mem::index::gep::widen_index` | `zext` (known non-negative) or `sext` |
| `index_signedness` (range) | `HirRangeBinary.signedness: RangeSignedness` | `hir_analyses::arithmetic::index_signedness` | `loops::range::compare::RangeCompare::reading_of`, `loops::range::latch::InductionNuw::of` | unsigned or signed bound compare, and whether the induction step may carry `nuw` |
| `scalar_signedness` | `signedness: ScalarSignedness` on `HirArithBinary`, `HirCmpBinary`, `HirBitBinary`, `HirCastExpr` | `hir_analyses::arithmetic::scalar_signedness` | the arithmetic and cast emitters | `udiv` or `sdiv`, `ult` or `slt`, `lshr` or `ashr`, `zext` or `sext` |
| `nonneg_params` | `DivFacts.lhs_range` / `rhs_range` on the callee's divisions, plus entries in `HirProgram.nonneg_values` | `hir_analyses::arithmetic::nonneg_params` (through `range`'s stamping) | `ops::div_guard::plan` reads the node ranges; only sema reads the table | the division operands of a callee are non-negative |

Three places carry no node stamp and read the signedness of the type that owns
the answer: compound targets, range patterns and the arithmetic reuse cache.
They are tabled in
[`../../../codegen/optimization/const-div.md`](../../../codegen/optimization/const-div.md),
section "Signedness of an integer operation".

## In the code

| Step | File | Entry point |
|---|---|---|
| index and range stamp | `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/index_signedness/run.rs` | `run` |
| scalar stamp | `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/scalar_signedness.rs` | `run` |
| parameter seeding | `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/nonneg_params/tours.rs` | `run` |
| division plan in codegen | `crates/3-codegen/axle_codegen_lowering/src/ops/div_guard.rs` | `plan` |

## `index_signedness`

Per-expression signedness stamps used by the `i32` to `i64` widening codegen emits
before every array GEP.

| Stamps onto | Field |
|---|---|
| `HirIndexExpr` | `idx_signedness: IndexSignedness` (`KnownNonNeg` / `Signed`) |
| `HirLValue::Index` | `idx_signedness: IndexSignedness` |
| `HirRangeBinary` | `signedness: RangeSignedness` (`BothNonNeg` / `MixedSigned`) |

Codegen picks `zext` or `sext` for the GEP index, and an unsigned or signed compare
for the range, from the stamp. The pass runs in two steps per function:

1. `index_signedness/nonneg.rs::compute_nonneg_locals` collects the set of locals known
   to be non-negative: a **seed** that no **write** demotes.

   | Seed | Condition |
   |---|---|
   | a `let` | initialised from a literal `>= 0` |
   | a `for-of` induction over `lo..hi` | `lo` is a literal `>= 0`; any other `lo` seeds nothing |

   Any later write of the local, `&x` included, removes the seed.
2. `index_signedness/stamp.rs::stamp_block` walks the body and writes the variant on
   each index and range node. The walk uses the canonical `HirVisitMut`, so it reaches
   write-path index targets too. `arr[i] = …` gets the same stamp as a read `arr[i]`.
   An index local later reassigned negative is demoted on both surfaces, including a
   reassignment made through an lvalue index target.

**Non-negative by type or by proof.** An index or a range endpoint is non-negative
when any of these says so:

| Witness | Detail |
|---|---|
| the set above | literal seeds |
| its type | a value of an unsigned type is `≥ 0`; reading it signed is a wrong answer, not a slower one |
| the slot's declared window | `index_signedness/window_seed.rs::WindowNonneg`: bounded locals and parameters (`i32<0..28>`) whose floor is `>= 0` and that the body neither writes nor takes the address of |

The window is a premise every store into the slot paid for. A written or
address-taken slot is left out: an address is the one channel that skips the store
check. The window set feeds the stamp only, not `nonneg_locals`, and the pass runs
before `range`, so no interval is a source here.

A range whose `lo` and `hi` are both non-negative is stamped `BothNonNeg` and
codegen uses the unsigned predicate. Otherwise it is `MixedSigned`.

The set is never mirrored onto `HirLocal` or into codegen's `EmitState`. The only
durable output is the per-node variant that codegen reads.

**The set is a seed, not the witness.** `HirFunction::nonneg_locals` records the set, and only
the HIR fingerprint reads the field back. Every analysis that asks whether a local is `>= 0` calls
`relational::proven_nonneg_locals`, which unions these literal seeds with the
relational proof; none reads the stamped set (see
[`relational/invariants.md`](../relational/invariants.md)).

### Guards

The risk is asymmetric, and the guards split along it. A stamp that is too
conservative (`Signed` on a value that is always positive) costs a `sext` of a
positive value, which is correct. A stamp that is too generous (`KnownNonNeg` on a
value that can be negative) turns a negative index into a large positive one, which
is an out-of-bounds access with no diagnostic.

- **The non-negative half.** The unit tests in
  `crates/3-codegen/axle_codegen_lowering/src/mem/tests.rs` build a
  `KnownNonNeg` index by hand and check that it widens with `zext` and never `sext`.
  That proves codegen follows the field. The `nonneg_*` integration tests under
  `crates/6-tools/axle_cli/tests/integration/` cover `assume`, `udiv` and `urem`, and
  the folded guard. A generous stamp would make these greener.
- **The signed half.** `signed_index_widening_ir.rs` reads
  [`signed_index_widening.axle`](/tests/samples/compile_pass/optimize/signed_index_widening.axle).
  An `i % 32` index on a signed dividend, and a range over two parameters, must widen
  with `sext` and compare `slt`. A control function, whose `for-of` induction widens
  with `zext` and whose literal range compares `ult`, sits beside them. The sample is
  compiled from source, so it tests sema's refusal to raise the stamp, not a
  hand-built HIR. It reads the raw module, before InstCombine can rewrite an extension
  it has range-proved. This is the guard that reddens when `nonneg` claims too much.

## `scalar_signedness`

The scalar mirror of `index_signedness`. It stamps a `signedness: ScalarSignedness`
(`Signed` or `Unsigned`) on every `HirArithBinary`, `HirCmpBinary`, `HirBitBinary`
and `HirCastExpr`. Codegen then picks the signed or unsigned integer instruction:
`sdiv` or `udiv`, the `S*` or `U*` compare predicates, `ashr` or `lshr`, `sext` or
`zext`, and `sitofp` or `uitofp`. It reads the field and does not hard-code the signed
form.

The witness comes from the pure `HirType::scalar_signedness`
(`crates/0-base/axle_hir_core/src/ty/classify/scalar.rs`), which is the single producer:

- arithmetic and comparison read their `unified_ty`;
- a bitwise node reads its **left** operand, since a shift count does not join the type;
- a cast reads its **source** operand type, except a float-to-integer cast, whose float source says
  nothing, so it reads the **target**;
- a SIMD `Vec` answers by its lane, so `u32x8 >> n` is `Unsigned` exactly as `u32 >> n` is.

An `enum` operand's type does not say its signedness, so a cast from an enum takes
the **backing type's** signedness, collected from the type table (`E::B = 200` on a
`u8` enum must not arrive as `-56`).

**Other writers.** Two transforms write a signedness while they rewrite a node, and the
analysis restates it afterwards:

| Transform | What it writes |
|---|---|
| `hir_passes/numeric/peephole/narrow.rs` | the source signedness of a folded truncation chain |
| `hir_passes/memory/ptr_offset.rs` | `idx_signedness` of the index node it builds |

**When it runs.** Late in the analyses phase, after every transform that synthesises
an arithmetic, comparison or cast node (`const_fold`, `cse`, `licm`,
`auto_vectorize`, and so on).

- The three-way peephole fold (`hir_passes/numeric/peephole/three_way.rs`) relies
  on this: its `CmpBinary` carries a `Default` signedness, so this analysis is its
  only producer.
- The order crosses two tables, which no `requires` edge can express, so the
  `whole_order` test pins `peephole_cleanup` ahead of `scalar_signedness`.

**The stamp is mandatory, not an optimisation.** `u8` to `u64` are ordinary scalar
types, so the stamp chooses a real instruction at every integer node. An unreached
node keeps `Signed`, and codegen sign-extends an unsigned value: `4000000000 / 2`
would answer `-147483648` in well-formed IR, so nothing downstream fails.

So the pass has **no `analyses_run` bit**: every consumer reads the stamp off the
node. It is verified through the emitted instruction, by
[`unsigned_repr_widening.axle`](/tests/samples/compile_pass/enums/unsigned_repr_widening.axle),
which returns the tag it declared and not its sign-extended reading.

## `nonneg_params`

An interprocedural extension of the `range` stamp `HirProgram.nonneg_values`
(`HashMap<HirNodeId, Interval>`).

`range` analyses each function in isolation. A helper's parameter therefore reads as
⊤, and every internal `/` or `%` whose non-negativity flows *through the parameter*
stays signed. That means `sdiv`, `srem`, and the sign-correcting `/2` sequence
(`ashr …, 63; lshr …, 63; add; ashr …, 1`). `nonneg_params` seeds a fully-visible
function's integer parameters — a free function or a method alike — with the join of their proven call-site argument
intervals. It then re-runs the `range` interpretation on the callee body, in stamping mode.

The internal operands become provably non-negative, and the node carries it in
`DivFacts.lhs_range` / `rhs_range`. `ops::div_guard::plan` then picks `udiv`, `urem`
and the bare `lshr` for a `/2`, as it does for an intraprocedural operand.

A parameter the body assigns, updates or takes the address of is never seeded: the
seed describes the value on entry, and the interpreter reads `Param` as that seed for
the whole body (`range::collect::collect_rewritten_params`).

The same tour also publishes the conditional return summaries of free functions and
class methods (`shared/return_summary.rs`, see
[`../value-range/return-summaries.md`](../value-range/return-summaries.md)),
including when there is no seed to apply.

The pass runs after `range`, which fills the call-argument intervals it reads, and after
`address_taken`, which provides its visibility witness. The remaining analyses rows
(`short_trip`, `array_count_check_downgrade`, `access_bytes` and the rest) come after it.

The same re-interpretation also refreshes `HirProgram.loop_guard_ranges`
(`extend_loop_guard_ranges`): a `while` whose limit is a seeded parameter has its
guard operands tightened there, and `short_trip` turns them into a `NoVectorize`
(see [`loops-and-calls.md`](loops-and-calls.md)).

| Writes | Through | Read by |
|---|---|---|
| `DivFacts.lhs_range` / `rhs_range` of each re-interpreted division | `range::carry::div_operands` | `ops::div_guard::plan`: `udiv`, `urem`, `lshr` |
| `HirNodeId → Interval` entries of `HirProgram.nonneg_values` | `extend_nonneg_values` | sema only: `positive_range`, `assume_utility`, later tours |

**Soundness.** The default is "parameter not seeded", which keeps the signed lowering,
and that is always correct. A wrong seed is a silent miscompile, because `udiv` on a
negative value is wrong. A parameter is seeded only on proof that no caller can pass a
negative:

- every call into the function is one the walk lists (`shared/enumerated_calls.rs`).
  It is non-native, is not `main`, has no `@link(symbol = …)`, and is not a generic
  template, a carried body or a machine. A **method** qualifies like a free
  function, and the same answer additionally rules out an override in a subclass and a
  slot of an implemented trait, which a `(class, method)` search cannot see;
- it is **not** `address_taken`. That set captures every reference other than a direct
  call: a vtable slot, a `spawn` thunk, a machine resume, a function value. Its absence
  proves the only references are the enumerated direct `Call(Function)` /
  `Call(Method)` sites;
- the compilation is a final binary with a `main` entry, so every other user function
  has internal linkage and no separately compiled unit can call it. The stdlib blob is
  excluded.

The seed is the join of the callers' proven `nonneg_values` intervals, or a
non-negative literal. A single unproven site drops the whole parameter. Non-negativity
is never inferred from an argument's *shape*. `a * a` is not treated as non-negative,
because it wraps negative for large `a`. Its non-negativity, when it is real, arrives
through `range`'s interval on the argument, which bounds `a`.

Scope is signedness only: `sdiv` ↔ `udiv`, and the signed `/2` sequence ↔ `lshr`. These
are equal on non-negative operands. The divide-by-zero guard is untouched, because
`>= 0` does not imply `!= 0`. The pass has no `analyses_run` bit. An un-run pass keeps
the signed form, as `range` and `div_guard` do.

**Fixpoint depth.** Seeding repeats until a tour adds neither a non-negativity mark nor
a return summary. The tours run under a hard budget (`MAX_SEED_TOURS`) through
`axle_sema_kernel::dataflow::iterate_to_fixpoint`, rather than through a loop written in
the pass. Each tour carries a proven fact one call **hop** further, so the budget bounds
the depth of a call chain and not correctness. A helper reached through several layers
of orchestration is proven only once its caller's parameter is. The repetition is
monotone-safe: a seed is applied only on proof, and `nonneg_values` only grows. A
recursive call whose argument no tour proves non-negative leaves the parameter unseeded.
An exhausted budget means the walk stopped one hop short of a further optimisation,
never that an applied seed is in doubt.

A tour recomputes only what the tours grow. The shape of the program — which function
each call site enters, which arguments it passes, which functions a body names — is read
once into a plan and evaluated against the intervals proven so far. A body is
interpreted again only when its inputs moved, and a return summary is derived again on
the same terms (`axle_sema_kernel::dataflow::last_inputs`):

| Read by the interpretation of a body | Moves when |
|---|---|
| the seed of each of its parameters | a tour proves a tighter interval at the call sites |
| the return summary of each function it names | that function's summary is published |

`range` counts as the first visit, under no seed and no summary, so a body the tours
prove nothing for is never read again.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`bounds-and-length.md`](bounds-and-length.md): index bounds checking
- [`../relational.md`](../relational.md): the full `range` analysis
- [`../../../codegen/lowering/loops.md`](../../../codegen/lowering/loops.md): GEP widening and the range compare in codegen

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A `for-of` induction over a range whose `lo` is not a literal | Not seeded here: a missed seed is conservative. The relational proof can still prove the local `>= 0` | `hir_analyses::arithmetic::index_signedness::nonneg::compute_nonneg_locals`; `relational::proven_nonneg_locals` |
