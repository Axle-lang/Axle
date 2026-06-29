# Sema — HIR Optimization Passes Audit

**Date:** 2026-06-29

**Scope (read fully):**
- `crates/axle_sema/src/hir_passes/cse.rs`
- `crates/axle_sema/src/hir_passes/licm/{mod,invariance}.rs`
- `crates/axle_sema/src/hir_passes/peephole.rs`
- `crates/axle_sema/src/hir_passes/strength_reduce.rs`
- `crates/axle_sema/src/hir_passes/monotonic_break/{mod,pattern,rewrite}.rs`
- `crates/axle_sema/src/hir_passes/inline_trivial/{mod,substitute}.rs`
- `crates/axle_sema/src/hir_passes/self_tail_call/{mod,rewrite}.rs`
- `crates/axle_sema/src/hir_passes/array_idioms/{mod,alias}.rs`
- `crates/axle_sema/src/hir_passes/slot_class/{mod,mutation_visitor}.rs`
- supporting: `hir_passes/mod.rs` (shared helpers), `hir_passes/pipeline.rs` (ordering),
  `axle_hir::expr::predicates`, `axle_diagnostics::span::SyntheticReason`.

Out of scope (other agent): `auto_vectorize`, `async_lowering`. Referenced only where ordering matters.

CONSOLIDATION audit — read-only. No code edits. Each finding cites `file:line`; uncertain
items are tagged **(à confirmer)** with the exact thing to verify.

---

## Résumé

| Severity | Count | Theme |
|---|---|---|
| **S1** (miscompile / memory corruption) | 0 confirmed | — |
| **S2** (logic / soundness gap / arch) | 3 | alias write-detection gap; overflow-trap assumption; TRE owned-local drops |
| **S3** (convention / debt / drift / duplication) | 5 | is_trivial mirror drift; SyntheticReason misuse; triple HirStmtKind enumeration; alias re-rolls write detection; oversized test fixtures |
| **S4** (naming / idiom / cosmetic) | 3 | break-check span reason; doc wording; fixture duplication |

**Overall verdict.** These passes are unusually disciplined: every one is sound-by-restriction,
the float/NaN and div/mod trap hazards are explicitly gated, the no-overlap memcpy proof exists,
and the `HirNodeId` uniqueness invariant is maintained on every substitution. The exhaustive
statement walkers carry no premature `_` (CONV-003/028). Shared purity/leaf predicates live on
`HirExpr` (L1) — good centralisation. The findings below are a small alias-analysis blind spot
(the one with real teeth), one cross-pass arithmetic-semantics assumption to confirm, and several
maintainability/drift items. **No `.unwrap()`/`panic!`/`Span::dummy()` in production paths** across
the scope (the `.expect` in `next_local_id` states its invariant — CONV-022 compliant).

---

## Findings

### S2-1 — `array_idioms` alias map misses reassignments that are *sub-expressions* (potential memcpy-overlap UB) **(à confirmer reachability)**
**File:** `crates/axle_sema/src/hir_passes/array_idioms/alias.rs:92-123`

`AliasBuilder` decides whether an array local is "reassigned anywhere" (→ collapse to
`Origin::Unknown`, assume aliasing). It implements **only** `visit_stmt` and matches:

```rust
HirStmtKind::Expression(e) => {
    if let HirExprKind::Assign(a) = &e.kind {
        if let HirLValue::Local(dst) = a.target { self.reassigned.push(dst.0); }
    }
}
```

This catches a reassignment **only** when it is the *top-level* expression of an
`Expression` statement. It misses every other place an `Assign` to an array local can occur:

- assignment used as a **sub-expression** — e.g. `let z = (a = otherBuf);`, `foo(a = otherBuf)`,
  a ternary/condition `if ((a = otherBuf) != null) …`. Assignment is an expression kind
  (`HirExprKind::Assign`, `expr/mod.rs:236`), so this HIR shape is constructible.
- a `Compound` / `IncDec` target (`lvalue_write_target` covers all three —
  `predicates.rs:25-35`).

There is **no `visit_expr` override**, and the default `walk_hir_stmt` descent does not record
anything. Consequently a local that is silently rebound to another buffer inside a sub-expression
keeps its `Origin::Fresh(id)`, `provably_distinct` returns `true`, and
`try_rewrite_for_of` (`mod.rs:256`) emits an `ArrayCopy` → `@llvm.memcpy`, whose `dst`/`src` may
now overlap. `@llvm.memcpy` is UB on overlap (the module doc at `mod.rs:44-50` is explicit about
exactly this hazard).

**Why this is the load-bearing finding:** the *correct* mechanism already exists and is shared —
`crate::hir_passes::record_binding_write` (`mod.rs:39-63`) consults `lvalue_write_target` in
`visit_expr` and is used by both `cse` and `licm`. `array_idioms/alias.rs` re-rolls a weaker
statement-only detector instead of reusing it (see S3-4).

**Fix direction (sema):** in `AliasBuilder`, record reassignments in `visit_expr` via
`expr.lvalue_write_target()` (collapsing `Local`/`Param` targets to `Unknown`), mirroring
`record_binding_write`; drop the statement-only `Assign` arm. Then add a `compile_pass` sample
with `let b = a; … (a = c) …; for i { b[i] = a[i] }` to lock it.

**To confirm:** whether sema actually lets an assignment-to-an-array-local appear as a
sub-expression (some front-ends statement-ify all assignments). If it cannot, this downgrades to
S3 (latent gap + defensive hardening); if it can, it is a live miscompile path.

---

### S2-2 — LICM hoist / CSE materialisation / strength-reduce assume integer arithmetic is **non-trapping** **(à confirmer)**
**Files:**
- `crates/axle_sema/src/hir_passes/licm/invariance.rs:74-95` (`is_hoistable_init`, `contains_div_mod`)
- `crates/axle_sema/src/hir_passes/licm/mod.rs:22-28` (doc: "pure non-trapping value ahead of a possibly-zero-trip loop is observationally free")
- `crates/axle_sema/src/hir_passes/cse.rs:8-21` (materialise once before first use)
- `crates/axle_sema/src/hir_passes/strength_reduce.rs:43-93`

All three reason explicitly that `Add`/`Mul`/`Sub`/bitwise over integers **cannot trap**, and
exclude only `Div`/`Mod` (divide-by-zero). LICM then hoists `let x = a*b` into the pre-header of a
loop that may execute **zero** times — moving the evaluation to a point it would not otherwise
reach. This is sound **iff** signed integer overflow is wraparound (or poison-without-trap), not a
runtime trap.

- If Axle lowers `mul`/`add` as plain LLVM `mul`/`add` (2's-complement wrap) → **sound**; the
  hoist/materialisation produce a bit-identical value and `strength_reduce`'s `Mul(x,2^n)→Shl`
  and `x + x*c → x*(c+1)` are modular-equivalent (verified algebraically, including the narrow-type
  `c+1` overflow case: `x*(c+1) ≡ x + x*c (mod 2^width)`).
- If Axle traps on signed overflow (e.g. a checked-arithmetic mode / sanitizer build) → LICM
  introduces a trap on a zero-trip loop, and CSE could surface a trap "once" that the original
  evaluated lazily. That would be a behaviour change (a green sample turning red).

The `checked_add`/`checked_sub` calls in `strength_reduce.rs:120-132` and `array_idioms/mod.rs:358`
guard the *compiler's own* i64 constant fold from panicking — they say nothing about runtime
overflow semantics.

**To confirm:** the runtime semantics of signed integer overflow in Axle (wrap vs trap). If a
trapping mode exists or is planned, LICM's `is_hoistable_init` and CSE's candidate gate need an
"operands' product/sum provably in range, or arithmetic is wrapping" condition, exactly as they
already special-case `Div`/`Mod`. Document the assumption in `licm/invariance.rs` either way.

---

### S2-3 — TRE eligibility restricts only **params** to scalars; owned-heap **body locals** ride on `drop_insertion` placement **(à confirmer with a sample)**
**File:** `crates/axle_sema/src/hir_passes/self_tail_call/mod.rs:84-92` (`is_eligible`)

`is_eligible` gates on `f.params.iter().all(|p| p.ty.is_by_value_scalar())` — but a tail-recursive
function may still declare **owned heap locals in its body** (`let s = new Thing(); …; return f(n-1)`).
TRE converts the tail `return` into a `continue` (`rewrite.rs:211-225`), so each "recursion level"
now reuses one stack frame across iterations. Correctness of those body locals' lifetimes depends
entirely on `drop_insertion` (a blocking-check transform that runs **before** `self_tail_call` in
`run_post_check`, `pipeline.rs:240-249`) having inserted explicit `DropOwnedObject` /
`StackDtor` / `DropArray` statements **before** the tail `return`. `expand_block` re-emits those
drop statements verbatim (they fall through the enumerated pass-through arm,
`rewrite.rs:108-135`) and only rewrites the `Return` itself into the continue-sequence — so on
paper the drop runs before each `continue`, and the next iteration re-initialises the local. No
leak, no double-free **if** the drop was placed.

The module doc (`mod.rs:18-32`) justifies the *param* scalar restriction ("clear of the
ownership/refcount drop machinery") but is silent on owned body locals — the gate does not exclude
them.

**To confirm:** add a `compile_pass`/integration sample with an owned heap local (e.g. an array or
`new`-allocated object) created and used inside an accumulator-style tail-recursive function, run
it through the anti-double-free integration corpus (`cargo test -p axle_cli --test integration`),
and confirm no leak / SIGSEGV. If drop placement before a tail self-return is *not* guaranteed in
all shapes, either extend the gate ("all body locals by-value scalar too") or document the invariant
that `drop_insertion` covers tail-return sites.

---

### S3-1 — `inline_trivial` mirrors codegen's `is_trivial` with no SSOT (drift channel)
**File:** `crates/axle_sema/src/hir_passes/inline_trivial/mod.rs:104-121` (`trivial_return_expr`)

The doc states `trivial_return_expr` "Mirrors `axle_codegen::hir_codegen::inline_hint::is_trivial`
so a function tagged `alwaysinline` at codegen is the same set we inline at HIR." Two predicates,
two crates, no shared definition. This is the classic drift hazard CONV-001 exists to prevent — if
codegen's `is_trivial` and sema's `trivial_return_expr` diverge, the inlined set and the
`alwaysinline`-tagged set stop matching. The blast radius is bounded (worst case: a body emitted
but never inlined, or inlined-but-not-tagged — a perf/IR-cleanliness issue, not a miscompile,
because each path is independently correct), so this is S3 not S2.

**Fix direction:** factor the trivial-shape predicate into a single function on `axle_hir`
(L1, shape-only — it inspects `is_native`/`is_async`/`body.stmts`/`is_pure_arith_leaf`, all HIR
data) and have both sema and codegen call it. That makes "same set" mechanical rather than
maintained-by-comment.

### S3-2 — `SyntheticReason::StrengthReduce` reused by two passes that are not strength reduction
**Files:**
- `crates/axle_sema/src/hir_passes/monotonic_break/rewrite.rs:43-47` (`build_break_check`)
- `crates/axle_sema/src/hir_passes/self_tail_call/mod.rs:183-188` (`synth`)

`SyntheticReason::StrengthReduce` is documented (`axle_diagnostics/src/span.rs:101-103`) as
specifically "Literal synthesised by an HIR strength-reduction rewrite (e.g. the shift-amount n in
`Mul(x, 2^n)` → `Shl(x, n)`)". Both the monotonic-flag `if (flag) break` node and **all** TRE
synthetic nodes (shadow seeds, the `continue`, the `while(true)` condition, shadow commits) are
stamped with this reason. Any diagnostic that traces a synthetic node's origin will mis-attribute
these to strength reduction. Per CONV-031/035 the metadata should describe the true current origin.

**Fix direction:** add `SyntheticReason::TailCallElim` and `SyntheticReason::MonotonicBreak`
variants and use them. Cheap, removes a misleading provenance.

### S3-3 — Full `HirStmtKind` enumeration duplicated **three times** in `self_tail_call`
**File:** `crates/axle_sema/src/hir_passes/self_tail_call/`
- `mod.rs:200-247` (`count_in_stmt` — count pass)
- `rewrite.rs:84-137` (`expand_stmt` — rewrite pass)
- `rewrite.rs:160-195` (`expand_else_if` — else-if link)

Each enumerates the entire ~30-variant `HirStmtKind` with no wildcard (correctly satisfying
`check_no_manual_full_hir_walk.sh` / CONV-003). But the "everything else passes through / counts 0"
arm is the same ~28 variants written out three times. This is enforced duplication: a new
`HirStmtKind` variant must be added in three places in this one pass. The non-pass-through arms
differ (`count_in_stmt` special-cases `Return(tail)`+`If`; `expand_stmt` special-cases the same two
but mutates; `expand_else_if` only special-cases `If`), so a naive single-helper merge is not
trivial.

**Fix direction:** since the three share the *descent skeleton through `If` branches*, consider a
single private helper that classifies a statement into `{ TailReturn, IfBranch(..), Other }`
(one exhaustive match, breaks the build on a new variant) which all three consume. Keeps
exhaustiveness in one place instead of three.

### S3-4 — `array_idioms/alias.rs` re-rolls write detection instead of reusing `record_binding_write`
**File:** `crates/axle_sema/src/hir_passes/array_idioms/alias.rs:92-123`

Direct corollary of S2-1: the canonical, correct, shared write-set collector
(`hir_passes::mod.rs::record_binding_write`, already consumed by `cse` and `licm`) exists, but
`AliasBuilder` hand-rolls a narrower statement-only variant. This is both the duplication and the
source of the soundness gap in S2-1 — consolidating onto the shared helper fixes both at once.

### S3-5 — Test fixtures dominate several files (raw totals high; production lines under the cap)
Raw line counts cited in the audit brief (array_idioms/mod 599, inline_trivial/mod 561,
self_tail_call/mod 555, peephole 498, cse 497) are **mostly inline `#[cfg(test)] mod tests`**:

| File | total | `mod tests` starts | est. production |
|---|---|---|---|
| `array_idioms/mod.rs` | 599 | ~391 | ~390 |
| `inline_trivial/mod.rs` | 561 | ~216 | ~215 |
| `self_tail_call/mod.rs` | 555 | ~249 | ~248 |
| `self_tail_call/rewrite.rs` | 296 | (no inline tests) | 296 |
| `peephole.rs` | 498 | ~255 | ~254 |
| `cse.rs` | 497 | ~353 | ~352 |
| `licm/mod.rs` | 391 | ~133 | ~132 |

**No CONV-017 violation** — `check_file_lengths.sh` excludes the inline test module (via
`tools/lib/test_boundary.sh`), and every production half is well under 450. Flagging only so the
raw totals aren't mistaken for oversized files. The repeated fixture builders (`local()`, `arith()`,
`lit()`, `param()`, `while_loop()` …) are near-identical across these test modules — a shared
`hir_passes/test_fixtures` helper would shrink the totals and the copy-paste (S4).

---

## Doublons

| # | Duplication | Locations | Recommendation |
|---|---|---|---|
| D1 | Write-set detection logic | `array_idioms/alias.rs:92-123` vs canonical `hir_passes/mod.rs:39-63` (`record_binding_write`, used by `cse`/`licm`) | Reuse `record_binding_write` in `AliasBuilder` (also fixes S2-1). |
| D2 | Full `HirStmtKind` pass-through enumeration | `self_tail_call/mod.rs:200-247`, `rewrite.rs:84-137`, `rewrite.rs:160-195` | One `classify_stmt` helper feeding all three (S3-3). |
| D3 | Trivial-function shape predicate | sema `inline_trivial/mod.rs:104-121` vs codegen `inline_hint::is_trivial` | Single `axle_hir` predicate (S3-1). |
| D4 | Test fixture builders (`local`/`arith`/`lit`/`param`/`while_loop`/`mul`/`add`) | every pass's `mod tests` | Shared `hir_passes` test-fixtures module. |
| — | Purity / leaf predicates **(already centralised — good)** | `is_pure_arith_leaf`, `trivial_leaf_children(_mut)`, `same_pure_leaf`, `is_pure_leaf` all on `axle_hir::expr` (L1) | No action — this is the model the rest should follow. |
| — | `next_local_id` temp-minting **(already shared — good)** | `hir_passes/mod.rs:74-79`, used by `cse`/`self_tail_call`/`drop_insertion` | No action. |

---

## Fichiers trop longs / découpage

No CONV-017 violation in scope (see S3-5 — production-line halves are all < 450; the watchdog
excludes inline tests). Observations:

- `array_idioms/mod.rs` (~390 production) is the closest to the cap and mixes two responsibilities:
  the `for-of` → `ArrayFill`/`ArrayCopy` matcher **and** the dead-zero-fill-after-calloc peephole
  (`is_dead_zero_fill_after_calloc`, `is_zero_initialised_alloc`, `mod.rs:98-185`). If it grows,
  split the calloc peephole into `array_idioms/dead_fill.rs` (clean responsibility boundary —
  CONV-018).
- `self_tail_call/rewrite.rs` (296, no inline tests) is dense but cohesive; the triple enumeration
  (S3-3) is the only structural smell.
- The large raw totals are test-fixture mass (D4) — addressing D4 brings every total comfortably
  down without touching production code.

---

## Centralisation / SSOT

| Item | Status | Note |
|---|---|---|
| `MEMCPY_INLINE_MAX_BYTES` | ✅ good | `array_idioms/mod.rs:56,376` reads `axle_common::limits` (CONV-007). No local copy. |
| Temp-local id minting | ✅ good | `next_local_id` shared (`mod.rs:74`). |
| Binding write-set | ⚠️ partial | shared `record_binding_write` (`mod.rs:39`) used by `cse`/`licm`, **not** by `array_idioms/alias.rs` (D1/S2-1/S3-4). |
| Purity/leaf shape predicates | ✅ good | all on `axle_hir::expr` (L1) — `is_pure_arith_leaf`, `trivial_leaf_children`, `same_pure_leaf`, `lvalue_write_target`. |
| Trivial-fn shape | ❌ no SSOT | mirrored across sema/codegen by comment only (S3-1/D3). |
| Synthetic span provenance | ⚠️ inaccurate | `SyntheticReason::StrengthReduce` overloaded for TRE + monotonic_break (S3-2). |
| Pass on/off + ordering | ✅ good | single `TransformsToggle`/`pipeline.rs`; `for_lsp()` disables span-rewriting passes (inline_trivial, dce, peephole, strength_reduce, self_tail_call, licm, cse) in one place — matches the memory note that LSP runs `inline_trivial` OFF. |
| No magic thresholds | ✅ good | `MAX_ITERATIONS=3` in `inline_trivial/mod.rs:82` is a local defensive belt with a stated rationale (single bottom-up walk already converges) — acceptable; not a shared threshold. |

---

## Synthèse priorisée

1. **S2-1 / S3-4 / D1 — `array_idioms` alias write-detection gap.** The one finding with real
   miscompile potential (`@llvm.memcpy` overlap UB) *and* a clean fix that also removes duplication:
   route `AliasBuilder` through the existing `record_binding_write`. **First, confirm** whether an
   assignment-to-an-array-local can appear as a sub-expression; if yes, treat as urgent.
   `crates/axle_sema/src/hir_passes/array_idioms/alias.rs:92-123`.

2. **S2-2 — Confirm integer overflow semantics (wrap vs trap).** Gates the soundness of LICM hoist,
   CSE materialisation, and strength-reduce. Likely sound (wraparound), but it is an unstated
   cross-pass assumption that should be documented in `licm/invariance.rs` and pinned by a sample.

3. **S2-3 — TRE + owned body locals.** Add an integration sample (owned heap local in an
   accumulator tail-recursive fn) to the anti-double-free corpus; confirm `drop_insertion` covers
   tail-return sites or tighten `is_eligible`.

4. **S3-1 / D3 — Hoist the trivial-fn predicate into `axle_hir`** so sema and codegen share one
   definition (kill the comment-maintained mirror).

5. **S3-2 — Add `SyntheticReason::{TailCallElim, MonotonicBreak}`** and stop overloading
   `StrengthReduce` (cheap correctness-of-metadata fix).

6. **S3-3 / D2 — Collapse the triple `HirStmtKind` enumeration** in `self_tail_call` behind one
   classifier.

7. **S3-5 / S4 / D4 — Extract shared test fixtures**; brings raw file totals down (no production
   change).

**Note on what is already right (preserve it):** the float/NaN gates in `peephole` (reflexive folds
and De Morgan inversion restricted to non-float, `peephole.rs:171-225`), the div/mod trap exclusion
in `licm`/`cse`/`strength_reduce`, the memcpy no-overlap proof in `array_idioms/alias.rs`, the
`HirNodeId` re-allocation on every inlined/substituted subtree (`inline_trivial/substitute.rs`), the
simultaneous-update temp-staging in TRE (`rewrite.rs:211-225`), the monotonic-flag forbidden-set
(false-assign / dynamic-value / address-of / lambda — `monotonic_break/pattern.rs:71-110`), and the
exhaustive no-wildcard statement walkers are all correct and load-bearing. Do not regress them
during the consolidation.
