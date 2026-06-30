# Codegen bugs — Arith/cmp & poison/UB

**Date:** 2026-06-29

**Lens:** Deep bug hunt on arithmetic / comparison codegen, focused on
**poison & UB flags**. Targets: unconditional `nuw`/`nsw`, shift past
bit-width, signed/unsigned predicate selection (hardcoded vs stamped),
division/modulo guards, float ordered/unordered predicates, vector
div-by-zero guard, and poison propagating to a branch / address.
Consolidation only — no code edited, no test contract touched. Citations
are `file:line`; uncertain claims are marked **(à confirmer)**.

Scope read in full:
- `crates/axle_codegen/src/hir_codegen/ops/arith.rs`
- `crates/axle_codegen/src/hir_codegen/ops/cmp.rs`
- `crates/axle_codegen/src/hir_codegen/ops/mod.rs` (bit / unary)
- `crates/axle_codegen/src/hir_codegen/ops/float_intrinsic.rs`
- `crates/axle_codegen/src/hir_codegen/ops/vector_div_guard.rs`
- context: `.claude/docs/sema/transforms/arithmetic-folds.md`,
  `runtime/{mod,call_builder}.rs` (guard helper).

---

## Résumé

The **division / modulo** paths are well defended: the scalar signed-div
guard (`emit_signed_div_guard`, arith.rs:254) traps both UB shapes
(`r == 0` and `INT_MIN / -1`), the float-div guard (`emit_float_div_guard`,
arith.rs:342) traps the zero divisor with an *ordered* `OEQ` that
correctly lets `NaN` through, and the vector path
(`emit_vector_div_guard`, vector_div_guard.rs) mirrors both lane-wise with
a correct unsigned/signed split. Float comparison predicates are correct
(`OEQ` / `UNE` / `OLT…`, cmp.rs:95-104) — the `UNE` for `!=` is the right
unordered choice for `NaN != NaN → true`.

The **one real poison hole** is **shifts**: `bit()` (mod.rs:54) reconciles
operand *widths* but never range-checks or masks the shift **count**. An
out-of-range count (`a << 64` on `i64`, or any runtime count `>= width`)
emits a bare `shl`/`ashr`/`lshr` whose result is **LLVM poison** — in
sharp contrast to the div path, which traps the analogous UB. The
in-code comment (mod.rs:125-128) claims truncation "matches the language
semantics", but truncation only equalises widths; `trunc i64 64 to i32`
is `64`, still `>= 32`, so poison still flows. This is the OPS-local
analogue of the "negative-range poison" the prior LOOPS/OPS audits flagged
in addressing code.

Secondarily: `add`/`sub`/`mul`/`neg` are emitted **flag-free** (no
`nsw`/`nuw`) — so, contrary to a possible misattribution, **there is no
unconditional-`nsw` poison inside these `ops/` files**; that class of
poison, if it exists, lives in GEP/index addressing (out of scope here).
Two duplication/placement issues (INT_MIN literal computed in two places;
signed-ness hardcoded rather than stamped) round out the report.

Counts: **1 S2**, **4 S3**, **2 placement notes**, **3 doublons**.

---

## Findings

### [S2-001] mod.rs:54,76-88,129-146 — shift count out-of-range → poison, unguarded
`bit()` lowers `<<` / `>>` / `>>>` via `build_left_shift` /
`build_right_shift`. The count is passed through `match_shift_width`
(mod.rs:129) which only **trunc/zext to match the LHS width** — it does
**not** bound the count to `[0, width)`. LLVM langref: a shift whose count
is `>= bitwidth` yields **poison**. Concretely:

- equal widths (mod.rs:136-138): `a:i64 << count:i64` with `count` a
  runtime value `>= 64` → `shl i64 a, count` → poison, no trim at all.
- wide→narrow (mod.rs:143): `count:i64 = 64`, `a:i32` → `trunc 64 to i32`
  = `64` (not `0`), then `shl i32 a, 64` → still `>= 32` → poison.

The comment at mod.rs:125-128 ("anything above the LHS bit width is poison
… so trimming high bits matches the language semantics") is **incorrect**:
truncation equalises types, it does not clamp the magnitude, so the poison
the comment claims to avoid is still produced.

Why this is S2 (miscompile / UB), not cosmetic: poison is not a trap. It
silently propagates — and the moment it reaches a branch condition or a
GEP/address it is full UB (the binary can segfault or take an arbitrary
branch). This is exactly the failure mode the div guards exist to prevent;
the shift path is the one arithmetic operator that still lets poison
escape.

Asymmetry with the rest of the file: `Div`/`Mod` trap (arith.rs:201,314),
shift does not. Either the language defines out-of-range shift (mask the
count `count & (width-1)`, the C-on-x86 / Rust-`wrapping_shl` behaviour) or
it traps it (a runtime guard like the div ones) — today it does neither,
so the result is implementation-defined poison.

FIX (choose one, sema decides per CONV-001):
- **mask**: stamp a `shift_masks_count: bool` (or a normalisation) in a
  `hir_analyses` pass and have codegen emit `and count, width-1` before the
  shift; or
- **trap**: emit a runtime guard `if (count >= width) abort` mirroring
  `emit_signed_div_guard`.
Sema-side: confirm whether any pass already rejects/normalises an
out-of-range **runtime** count — `const_fold` + `peephole` only cover
**literal** counts (`x << 0 → x`), and `arithmetic-folds.md` documents no
runtime shift-range rule. **(à confirmer)** that sema does not guard this.

---

### [S3-001] float_intrinsic.rs:55 — `into_float_value()` before the type check → inkwell assertion panic on drift
`lower()` calls `arg.into_float_value()` (line 55) and *only afterwards*
checks `lowered.get_type() != f64_ty` (line 56) to emit a typed
`internal_err`. But `BasicValueEnum::into_float_value()` **asserts** the
value is a float — if a sema↔codegen drift ever fed an int/pointer arg,
inkwell panics *before* the defensive check runs, crashing the compiler
instead of returning `CodegenError` (violates the spirit of CONV-023: an
"impossible" case must surface as a typed error, not a panic). The arity
guard above it (line 47) is the correct shape; the type guard is one line
too late to do its job.

FIX: gate on the enum first —
`let BasicValueEnum::FloatValue(lowered) = arg else { return Err(internal_err(msg::float_intrinsic_operand_not_f64(&symbol))); };`
then the `!= f64_ty` width check. (Same latent pattern exists across
codegen via bare `.into_*_value()`, but here a *defensive check already
exists* and is merely mis-ordered, so it is cheap to make correct.)

---

### [S3-002] mod.rs:54-89 — `bit()` never coerces operands to `result_ty`; result width = wider operand, not the sema-stamped type
Unlike `arith()` (arith.rs:47-48, which `coerce_numeric`s both operands to
`result_ty`), `bit()` only reconciles the **two operands against each
other** (`reconcile_bitop_widths`, mod.rs:98). The op's result therefore
takes the *wider operand's* width, which is not guaranteed to equal the
HIR node's stamped type. If sema widened the `Bit` node (e.g. node typed
`i64` while both operands lower as `i32`), the produced value is `i32` and
a downstream consumer expecting an `i64` load/store/PHI gets a width
mismatch (the same class of bitcode-reader rejection the file's own
docstring warns about for operand mismatch). Likely masked today because
sema inserts explicit casts, but the path is structurally weaker than
`arith()`. **(à confirmer)** whether any `Bit` node arrives with
`result_ty` wider than both operands.

FIX: take a `result_ty: &HirType` like `arith`/`unary` and `coerce_numeric`
the result (or both operands) to it, so the bitop width is the stamped one.

---

### [S3-003] arith.rs:271-276 & vector_div_guard.rs:60-65 — `INT_MIN = 1 << 63` is wrong for any width > 64
Both guards compute INT_MIN as `if width >= 64 { 1u64 << 63 } else { 1u64 << (width-1) }`
and feed it to `const_int(_, false)`, which only carries 64 bits. For a
hypothetical `i128`, the true INT_MIN is `1 << 127`, unrepresentable in the
`u64`; the guard would compare against a wrong constant and **fail to trap
`I128_MIN / -1`** (silent poison). Not reachable today (Axle's integer set
appears to top out at `i64`), so this is latent, not live. **(à confirmer)**
that no `i128`/`>64`-bit integer type exists or is planned.

FIX: derive INT_MIN from the type
(`int_ty.const_int_arbitrary_precision` / sign-bit-only pattern) instead of
a `u64` literal, or assert `width <= 64` at the guard so a future wide type
fails loud rather than miscompiling.

---

### [S3-004] arith.rs:333-334 — `is_const_nonzero_float` skips the guard on a constant `NaN` divisor (documented, but worth a sema cross-check)
`is_const_nonzero_float` returns `true` for a constant `NaN` (since
`NaN != 0.0`), so `x / NaN` skips the divisor guard. The docstring
(arith.rs:329-332) justifies this (`x / NaN = NaN`, not a zero-divide).
Correct for the *guard's stated purpose*. Flagged only because it means a
**constant `NaN`** divisor is silently accepted at codegen while a literal
**zero** is rejected at sema (E0019) — asymmetric literal handling. No UB,
no poison; include for completeness. No fix required unless sema chooses to
also reject literal `NaN` divisors for consistency.

---

## Responsabilités mal placées

### R-1 — Signedness is hardcoded in codegen, not read off a stamped field (cmp.rs:118-124, arith.rs:206)
`scalar_cmp` hardcodes the **signed** integer predicates
(`SLT`/`SLE`/`SGT`/`SGE`, cmp.rs:121-124) and `arith_int` hardcodes
`signed = true` (arith.rs:206, "Axle scalars are always signed"). This is
*correct today* because Axle has no unsigned integer types — but it is a
**fact re-derived in codegen** rather than read off the HIR (borderline
CONV-001). The vector path already threads a real `signed` bit
(arith.rs:44, `HirType::Vec { signed }`) precisely because vectors *can* be
unsigned; the scalar path assumes. If an unsigned scalar type is ever
added, every scalar compare/div silently miscompiles (signed predicate on
unsigned data, `sdiv` on unsigned values) with no diagnostic. Right home:
a sema-stamped signedness on the operand type, read by both `scalar_cmp`
and `arith_int`, so the scalar path mirrors the vector path's discipline.
Not a bug now; a drift trap for later.

### R-2 — "What happens on an out-of-range shift" is an unowned semantic decision (mod.rs:125-146)
The shift count's out-of-range behaviour (mask vs trap vs poison) is a
**language semantic** currently decided nowhere: sema doesn't normalise the
runtime count and codegen silently emits poison (see S2-001). The decision
belongs in sema (reject, or stamp a normalisation), not as an implicit
by-product of `match_shift_width`'s width-equalisation. The misleading
comment shows the boundary was never consciously placed.

---

## Doublons

### D-1 — INT_MIN literal computed verbatim in two files
The exact block `if width >= 64 { 1u64 << 63 } else { 1u64 << (width-1) }`
appears in arith.rs:271-276 (scalar guard) and vector_div_guard.rs:60-65
(lane guard). Same magic, same `>= 64` branch, same latent >64-bit bug
(S3-003). This is a shared numeric fact duplicated across modules
(spirit of CONV-007 SSOT). Extract a single
`int_min_for_width(int_ty) -> IntValue` helper (alongside the shared
`build_int_op`/`build_float_op` tables that already centralise the opcode
choice) so a fix lands once.

### D-2 — `emit_runtime_guard` reached through two different module paths
arith.rs:259 imports `crate::hir_codegen::runtime_call::emit_runtime_guard`
while vector_div_guard.rs:27 imports
`crate::hir_codegen::runtime::call_builder::emit_runtime_guard`. The
canonical definition lives in `runtime/call_builder.rs` (per runtime/mod.rs:3-4);
`runtime_call` is evidently a compat alias/re-export. Two import spellings
for the same symbol is a minor naming-drift smell — pick one path (the
`runtime::call_builder::` one matching the module layout) so future readers
don't think they are two different guards. Not a bug; consolidation item.

### D-3 — Scalar vs vector div-guard condition is a hand-mirrored duplicate
The `r == 0 || (r == -1 && l == INT_MIN)` condition is built twice:
scalar (arith.rs:278-285) and lane-wise (vector_div_guard.rs:44-82). This
is an *intentional* mirror (the file docstrings acknowledge it), and the
shapes genuinely differ (scalar `i1` vs `<N x i1>` + `reduce.or`), so this
is the weakest doublon — but it means the unsigned/signed split logic and
the INT_MIN constant must be kept in lock-step by hand. Worth a shared
"div-guard predicate spec" comment cross-referencing the two sites so a
change to one is never forgotten in the other.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S2-001 | 🟠 S2 | mod.rs:54,129-146 | shift count `>= width` → **poison** non gardé (div trappe, shift non) ; commentaire faux | mask `count & (width-1)` **ou** runtime guard, décision **en sema** (CONV-001) |
| S3-001 | 🟡 S3 | float_intrinsic.rs:55 | `into_float_value()` **avant** le check de type → panic inkwell sur drift au lieu d'`internal_err` | `let BasicValueEnum::FloatValue(v) = arg else { Err(...) }` d'abord |
| S3-002 | 🟡 S3 | mod.rs:54-89 | `bit()` ne coerce pas vers `result_ty` ; largeur = opérande le plus large, pas le type stampé | prendre `result_ty` et coercer comme `arith()` |
| S3-003 | 🟡 S3 | arith.rs:271-276 / vdg.rs:60-65 | `INT_MIN = 1<<63` faux si largeur > 64 (latent, pas i128 aujourd'hui) | dériver INT_MIN du type, ou `assert width<=64` |
| S3-004 | 🟡 S3 | arith.rs:333 | divisor `NaN` constant saute le guard (documenté, asymétrie littérale) | aucun (ou rejeter `NaN` littéral en sema) |
| R-1 | note | cmp.rs:118 / arith.rs:206 | signedness **hardcodée** en codegen, pas stampée (OK car pas d'unsigned… aujourd'hui) | stamper la signedness, lire comme le path vecteur |
| R-2 | note | mod.rs:125 | sémantique shift-overflow non possédée | décider en sema |
| D-1 | dup | arith.rs/vdg.rs | calcul INT_MIN dupliqué | helper `int_min_for_width` partagé |
| D-2 | dup | arith.rs:259 / vdg.rs:27 | `emit_runtime_guard` via deux chemins de module | un seul chemin canonique |
| D-3 | dup | arith.rs/vdg.rs | condition div-guard mirroir manuel | commentaire de spec croisé |

**Verdict de la passe:** un seul vrai trou poison/UB (**S2-001, shifts**),
qui est l'analogue OPS-local du "negative-range poison" des audits
LOOPS/OPS antérieurs ; les chemins div/mod (scalaire, float, vecteur) et
les prédicats float sont corrects. Confirmer côté sema : (a) absence de
guard sur le compte de shift runtime, (b) signedness scalaire toujours
signée, (c) pas de type entier > 64 bits.

**Note anti-misattribution:** `add`/`sub`/`mul`/`neg` sont émis
**sans `nsw`/`nuw`** (arith.rs:102-104, mod.rs:184) → pas de poison
d'overflow signé dans ces fichiers `ops/`. Si un poison `nsw` "negative
range" existe, il est dans l'addressage GEP/index (hors scope), pas ici.
