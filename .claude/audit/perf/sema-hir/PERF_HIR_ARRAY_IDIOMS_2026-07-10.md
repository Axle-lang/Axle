# Perf HIR — Array idioms

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/idioms/array_idioms/` (`mod.rs`, `alias.rs`, `calloc_elision.rs`, `array_move.rs`, `fission.rs`, `for_loop.rs`, `recognise.rs`), `axle_hir/src/query/array_fill.rs`

---

## Established facts

The pass order lives in `crates/2-sema/axle_sema/src/hir_passes/transforms_schedule/`. **`const_fold` precedes `array_idioms`** in the pre-check half (`pre_check.rs:76` → `:89` peephole → `:107` array_idioms), so `const N = 256; for i in 0..N` is already seen as an `IntLiteral`. `array_idioms` runs in the pre-check, `unzeroed_alloc` (`post_check.rs:144`) and `auto_vectorize` (`post_check.rs:164`) in the post-check.

The C-style `for` is recognised (`try_rewrite_for_loop`, `array_idioms/for_loop.rs:43`, called from `mod.rs:215`: it normalises `init: i=lo` / `cond: i<hi` / `update: i=i+1` to the same `HirRangeBinary` + induction, non-unit ascending, hoistable bound). Byte-wide runtime-value fill is covered: `HirArrayFillStmt.fill_byte` (`axle_hir/src/stmt/payloads/arrays.rs`) is an `enum FillByte { Const(u8), Runtime(HirExpr) }` (`:45`), the `Runtime` arm guarded by byte size == 1, a loop-invariant value **and** no side effect (`recognise.rs:156-160`, guard documented at `recognise.rs:237-241`).

---

## Status per finding

| # | Finding | State |
|---|---|---|
| P1-c | Param→param copy never memcpy | **BLOCKED** — the `noalias` fact exists on parameters, the alias map does not read it yet |
| P2-a | Non-byte-replicable fill | **LARGELY MITIGATED** |
| P2-b | Affine copy + memmove | **DELIVERED** — `HirArrayMoveStmt` |
| P2-c | Uncoalesced 2D fill/copy | **OPEN, M** |
| P2-d | Multi-statement body rejected | **RESOLVED** — `fission.rs::try_peel` |
| P3-a | Reduction absent from the catalogue | **OUT OF SCOPE** |
| P3-b | `ArrayFill` without `lower_mode` | **OPEN, S** — needs a codegen path |

`ArrayMove` → `memmove` is delivered: `HirArrayMoveStmt` (`axle_hir/src/stmt/payloads/arrays.rs:131`, semantics documented beside it), pass `array_idioms/array_move.rs`, visitor arms in `visitor/{visit,visit_mut,rewrite}.rs`, lowering `hir_codegen/loops/idiom.rs`. `lower_mode` is still **absent** from `HirArrayFillStmt`: the field `ArrayBulkMode lower_mode` exists only on `HirArrayCopyStmt` (`axle_hir/src/stmt/payloads/arrays.rs:72`, inside the struct opened at `:61`).

---

## P1-c — the guard is correct, the fact is missing

The freshness test of `array_idioms/alias.rs` marks `Fresh` only the `ArrayRepeat` / `NewArray` / `ArrayInit` origins; a `Param` falls to `Origin::Unknown` (`alias.rs:56`, collapsed at `:70`), and `provably_distinct` (`alias.rs:121`) returns `false`. Two `T[]` params **can** alias at the call: emitting `memcpy` would be UB. The fix **enriches the analysis**, never relaxes the guard. The fact is now half-present: a parameter `noalias` is stamped (`axle_hir/src/program/model/binding.rs:126-150`, from the `@noalias` annotation or the structural lone-`own`-pointer rule), but the `AliasMap` does not read it. The missing piece is the read door, not the stamp.

## P2-a — largely mitigated

When `extract_fill_byte` (`axle_hir/src/query/array_fill.rs:58`) returns `None` — it tiles the low byte and compares with the masked raw value, so an `i32` filled with `42` gives `0x2A2A2A2A != 42`, doc `:56-57` — the loop stays a `ForOf` and `auto_vectorize` splat-vectorises it (`build_vec`, `loops/auto_vectorize/emit.rs`, accepts `IntLiteral` in `Splat` at the arm `:99`). Residual gap: bounds not statically provable, non-SIMD element type, or a trip count under the threshold.

## P2-d — resolved by fission

A body of several statements — `for i of 0..n { a[i] = 0; count = count + 1; }` — now reaches the memset: `fission.rs::try_peel` (`array_idioms/fission.rs:49`) isolates the statement that matches the idiom, checks that every OTHER statement is built on `HirExpr::is_pure_arith_leaf` (defined at `crates/0-base/axle_hir/src/expr/predicates.rs:192`, used at `fission.rs:148` — no memory read, no call, no allocation, no `if` / nested loop / `break` / `continue` / `return` / `throw`) and does not rewrite the induction variable nor the root local(s) of the buffer, then extracts the idiom into `ArrayFill` / `ArrayCopy` + a residual loop over the same interval carrying the other statements. The whitelist removes the soundness question by construction: no other statement can leave the loop earlier (neither call nor branch), so the residual loop always runs the same `N` iterations as the bulk idiom — the relative order of the two becomes unobservable. Zero or more than one candidate in the same body stays ambiguous and does not fission (rule documented at `:57`, locked by `test_try_peel_two_idiom_candidates_is_ambiguous` and `test_try_peel_single_statement_body_returns_none`).

## P3-a — out of scope

`for i { sum = sum + a[i] }` is **not** a target of `array_idioms`: `auto_vectorize::analyze` (`loops/auto_vectorize/mod.rs:312`) required an `HirLValue::Index` lvalue; a reduction has a `Local` lvalue. **Integer** reductions are delivered on the auto-vectorise side (`analyze_reduction`, `loops/auto_vectorize/reduce.rs:96`, integer accumulators only).

---

## Cross-cutting invariant — soundness of copies

`ArrayCopy` → `memcpy` **only** on proven non-overlap. A deliberate overlap (a buffer shift) goes through `ArrayMove` → `memmove`, which tolerates it — never extend `memcpy` to a case that may alias. `ArrayFill` → `memset` is unconditional (a single buffer, no alias constraint): the fill misses have no soundness question; the copy misses have all of them.

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| P2-c 2D contiguous fill/copy (nested `ForOf` pair, affine index proof) | Not started | `array_idioms/` (a nest recogniser) and `axle_hir/src/query/array_fill.rs` | `optimisations.md` §7 (table row "2D fill/copy coalescé") |
| P1-c param→param copy as `memcpy` | Not started (the `noalias` stamp exists; the `AliasMap` read door does not) | `array_idioms/alias.rs` (`AliasMap`, `Origin`), reading the parameter `noalias` fact | §934 |
| P3-b `ArrayFill` `lower_mode` | Not started | `HirArrayFillStmt` (`axle_hir/src/stmt/payloads/arrays.rs`), then `hir_codegen/loops/idiom.rs` (the memset lowering, `emit_memset_for_range`) | §933 |
