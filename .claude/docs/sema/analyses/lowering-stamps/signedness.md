# Signedness decisions

Three stamps drive signed vs unsigned instruction selection for indices, scalars, and interprocedural narrowing.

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
consumes it in the same pass). An index and a `RangeBinary` endpoint are
non-negative either by that proof or by their **type**: a value of an unsigned
type is `≥ 0` whatever the set says, and reading it signed is a wrong answer,
not a slower one — `250u8` sign-extended traps an in-bounds index, and a `u32`
range bound past `i32::MAX` compared signed reads negative, so the loop runs
no iteration. A range whose `lo` and `hi` are both non-negative stamps
`BothNonNeg` (codegen then uses the `ULT` comparison), otherwise `MixedSigned`.
The set is never mirrored onto `HirLocal` or into codegen's `EmitState`; the
only durable output is the per-node `idx_signedness` / `signedness` variant
codegen reads.

### Guards

The risk is asymmetric, and the guards are split along it. A stamp that is
too conservative (`Signed` on a value that is always positive) costs a `sext`
of a positive, which is correct; a stamp that is too generous (`KnownNonNeg`
on a value that can be negative) turns a negative index into a large positive
one — an out-of-bounds access with no diagnostic.

- **The non-negative half**:
  `crates/3-codegen/axle_codegen/src/hir_codegen/mem/tests.rs` (`KnownNonNeg`
  → `zext`, and no `sext`, on a hand-built HIR — proves codegen follows the
  field) and the
  `nonneg_*` integration tests under `crates/6-tools/axle_cli/tests/integration/`
  (`assume`, `udiv` / `urem`, the folded guard). A generous stamp makes every
  one of these greener.
- **The signed half**: `signed_index_widening_ir.rs`, read from
  `tests/samples/compile_pass/optimize/signed_index_widening.axle` — an
  `i % 32` index on a signed dividend and a range over two parameters must
  widen with `sext` and compare `slt`, beside a control function whose
  `for`-of induction widens with `zext` and whose literal range compares
  `ult`. From source, not a hand-built HIR, so it is sema's refusal to raise
  the stamp that is under test; on the raw module, before InstCombine can
  rewrite an extension it range-proves. This is the guard that reddens when
  `nonneg` claims too much.

## `scalar_signedness`

The scalar mirror of `index_signedness`: it stamps a `signedness:
ScalarSignedness` (`Signed` / `Unsigned`) on every `HirArithBinary`,
`HirCmpBinary`, `HirBitBinary` and `HirCastExpr`, so codegen picks the signed vs
unsigned integer instruction (`sdiv`/`udiv`, the `S*`/`U*` compare predicates,
`ashr`/`lshr`, `sext`/`zext`, `sitofp`/`uitofp`) by reading the field rather
than hard-coding the signed form. The witness is the pure
`HirType::scalar_signedness` (the single producer): arithmetic and comparison
read their `unified_ty`, a bitwise node its **left** operand (a shift count
does not join), a **cast** its *source* operand type. The producer answers a
SIMD `Vec` by its lane, so `u32x8 >> n` is stamped `Unsigned` exactly as
`u32 >> n` is. Rides the canonical `HirVisitMut`, and runs
late in the analyses phase — after every transform that synthesises an
arithmetic / comparison / cast node (`const_fold`, `cse`, `licm`,
`auto_vectorize`, …) — so those nodes are stamped too. The three-way peephole
fold (`peephole/three_way.rs`) leans on exactly that: the `CmpBinary` it
synthesises carries a `Default` signedness and no derivation of its own, so
this analysis is the single producer for it as for a source-written
comparison. That order crosses two tables and no `requires` edge can carry
it; `whole_order` pins `peephole_cleanup` ahead of `scalar_signedness` by
position.

`u8`…`u64` are ordinary scalar types, so the stamp decides a real instruction at
every integer node. The pass is therefore **mandatory**, not an optimisation:
a node it does not reach keeps the `Signed` default and codegen sign-extends an
unsigned value, so skipping it is not a lost fold but `4000000000 / 2`
answering `-147483648`. There is nothing downstream to fail either — the IR is
well-formed, it computes something else — which is also why the pass has **no
`analyses_run` bit**: nothing asks whether the stamp was written, every
consumer reads it off the node. It is verified through the emitted instruction
(`compile_pass/enums/unsigned_repr_widening.axle`, which returns the tag it
declared rather than its sign-extended reading).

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
  params), non-native, not `main`, no `@link(symbol = …)`, not a generic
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
form, like `range` / `div_guard`.

**Fixpoint depth.** Seeding repeats until a tour adds neither a non-negativity
mark nor a return summary, under a hard tour budget owned by
`axle_sema_kernel::dataflow::iterate_to_fixpoint` rather than a loop written in
the pass. Each tour carries a proven fact one call **hop** further, so the budget
bounds call-chain depth, not correctness: a helper reached through a few layers
of orchestration (`main → concoct → brew → stir`) is proven only once its
caller's parameter is. Repeating is monotone-safe — a seed is applied only on
proof and `nonneg_values` only ever grows — so a recursive or mutually-recursive
call whose argument no tour proved non-negative simply leaves the parameter
unseeded (correct, unoptimised), and an exhausted budget means the walk stopped
one hop short of a further optimisation, never that an applied seed is in doubt.

## See also

- `../lowering-stamps.md` — the master index
- `bounds-and-length.md` — index bounds checking
- [`../relational.md`](../relational.md) — the full `range` analysis
- [`../../../codegen/lowering/loops.md`](../../../codegen/lowering/loops.md) — GEP widening codegen
