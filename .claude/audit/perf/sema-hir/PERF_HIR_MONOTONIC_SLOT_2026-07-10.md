# Perf HIR — Monotonic / slot / uninit

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/loops/monotonic_break/`, `hir_passes/memory/slot_class/`, the unzeroed-allocation pass (`hir_passes/memory/unzeroed_alloc/`), `hir_analyses/loops/loop_unroll/`

---

## Status per finding

| # | Finding | State |
|---|---|---|
| S1 | No alloca coalescing | **OPEN, L** — structural prerequisite |
| S2 | Mutated scalars forced to `Alloca` | **NOT RECOMMENDED** |
| S3 | Lambda locals never `Direct` | **BLOCKED** — structural prerequisite |
| U1 | Dynamic-count buffers keep their zero-fill | **PHANTOM FINDING** |

The C-style `ForLoop` is recognised by `monotonic_break`, guarded by `header_owns_its_induction` (`hir_passes/loops/monotonic_break/mod.rs:134`): `init` must **declare** the induction and `update` must write that sole local with a read-only right member (a header reusing an enclosing induction would change its value after the loop on an early `break`). `unzeroed_alloc` covers non-adjacent decl/`for` pairs and the inclusive ranges `0..=N-1`; the multi-store cover stays refused (the index-coverage proof is not worth its cost).

---

## M2 — accepted residue of `monotonic_break`

Captured flags are tracked per local (`lambda_captured`, `monotonic_break/pattern.rs:41`), and an opaque fallback (`opaque_lambda`) covers the rest. The residue below is accepted, not a remaining action: an **opaque** `HirExprKind::Lambda` (a function value with no materialised capture set — its body lives offline in `HirProgram.lambdas`) falls to the conservative fallback that disqualifies the whole local set of the function, for lack of a way to read its free variables without re-analysing that body. Tightening this case would require resolving the `LambdaId` and scanning its body for its own free variables — a marginal gain (the opaque `Lambda` is rare next to the materialised `Closure`) for a real regression risk if the capture analysis diverges from the actual body. Left as it is, semantically identical.

## U1 — a phantom finding

Removing the `memset` of a dynamic-count buffer (`let buf = i32[n]`) has no target: this case does not exist. Sema **rejects** `T[n]` with a non-literal count (`SemanticError::array_repeat_non_const`, `error/msg/types.rs:262`, raised at `hir_builder/expr/mem/array_repeat.rs:124`); the dynamic array is written `malloc<T>(n)` → `NewArray`, and `decide_new_array` (`hir_analyses/memory/alloc_routing/strategy.rs:190`) takes `LibcUnzeroed` for a dynamic count; a zeroed buffer narrows to `LibcZeroed` there (`strategy.rs:263`, `fill_tier.rs:14`), so a zero-fill of that shape is a `calloc`, not a `memset` to delete. No zero-fill to remove. (The real double write existed for literal counts — see `hir_passes/idioms/array_idioms/`.)

---

## Missing prerequisites

**S1 (alloca coalescing).** `HirLocal` carries **no** group field — `slot_group` appears nowhere in `crates/`. The fix requires a stamped `slot_group: SlotGroupId`, a liveness analysis, and a read on the codegen side (`stmt/var_decl.rs`). A real gain at the "-O0 edge" (LLVM does no stack colouring before -O1), effort L.

**S3 (lambda locals).** `HirLambda` (`axle_hir/src/program/model/lambda.rs:13`) is exactly `{id, params, return_type, body, is_async, span}`: **structurally no** `locals: Vec<HirLocal>`, unlike `HirFunction`. The locals of a lambda body therefore have no `HirLocal` entry to annotate, and codegen has no `slot_class` to read. It first needs a local table on `HirLambda`, populated at lowering. Small gain.

**S2 (SSA in sema).** mem2reg in sema: dominance + phi insertion. Disproportionate for kernels dominated by array traffic. Not recommended.

---

## Remaining order of attack

1. **S1** (L) — the only real gain left; to be planned with its liveness analysis.

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| S1 alloca coalescing (`slot_group`) | Not started | a `slot_group` field stamped by a sema analysis with liveness, read by `stmt/var_decl.rs` in codegen | `optimisations.md` §7 (row `slot_class` : coalescing d'allocas) |
| S3 lambda locals `Direct` | Not started | a local table on `HirLambda` (`program/model/lambda.rs`), populated at lowering | `optimisations.md` §7 (row `slot_class` : locals de lambda) |
