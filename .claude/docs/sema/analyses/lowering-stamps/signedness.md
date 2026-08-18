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

- `../lowering-stamps.md` — the master index
- `bounds-and-length.md` — index bounds checking
- [`../relational.md`](../relational.md) — the full `range` analysis
- [`../../../codegen/lowering/loops.md`](../../../codegen/lowering/loops.md) — GEP widening codegen
