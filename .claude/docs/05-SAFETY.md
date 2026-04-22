# 05 — Memory safety

> **Status** : the dedicated `axle_safety` / `axle_memory` crate
> the original spec called for was retired. What used to be its
> remit now lives in two places:
>
> - **Memory model + ownership + allocation** → see
>   [`09-MEMORY.md`](09-MEMORY.md).
> - **HIR-based safety diagnostics** → live in `axle_sema`, see
>   [`04-SEMA.md`](04-SEMA.md) §5 (HIR walkers).

---

## Why the standalone crate went away

The original design carved seven analyses into a distinct crate
between sema and codegen: use-after-free, double-free, null
dereference, bounds checking, data race, auto-defer, escape. In
practice:

- Five of the seven were `Vec::new()` stubs — no detection.
- The two real walkers (`auto_defer`, `escape`) produced
  best-effort AST results that nothing downstream consumed.
- `SafetyAnalyzer::analyze` returned `Ok(())` for every program.

When the compiler flipped HIR-first (audit v4 / v5), the crate's
AST-walking pipeline became doubly obsolete: even if the stubs
were filled in, they'd need to be rewritten to walk HIR. The
cheap path was to delete the crate outright (commit history:
`1519b39` AST retirement + `b385bb0` full crate removal) and
slot future real analyses into `axle_sema` as `HirVisit` walkers.

---

## What the compiler actually checks today

All of these live in `axle_sema::hir_builder::*` and run on the
HIR after `lower_declarations` finishes:

| Check | Module | Codes | How |
|---|---|---|---|
| Ownership — `own<T>` consumed ≤ 1× | `ownership_check::ParamCounter` | **E0280** | `HirVisit`: count `HirExprKind::Param(id)` + `HirLValue::Param(id)` per `OwnershipKind::Owned` param |
| Ownership — `mut<T>` must mutate | `ownership_check::MutationTracker` | **E0281** | `HirVisit`: mark params that appear as `Assign` / `Compound` / `IncDec` target |
| Checked exceptions | `exception_check::ExceptionVisitor` | **E0005** | `HirVisit`: maintain catch-stack, verify every `HirCallTarget::Function` callee's throws list is covered |
| Return-flow | `type_check::BareReturnChecker` / `ReturnTypeChecker` / `BoolConditionChecker` / `BreakContinueChecker` | **E0001 / E0008 / E0009 / E0013** | 4 focused `HirVisit` impls, each targeting one diagnostic |
| Escape → stack promotion | `escape::EscapeCollector` + `StackPromoter` | — (rewrite, not error) | `HirVisit` finds non-escaping `HeapAlloc`; `HirVisitMut` rewrites them to `StackAlloc` |

All five walkers are exhaustive over `HirExprKind` / `HirStmtKind`
by virtue of `walk_hir_*` — adding a new HIR variant is a compile
error in every consumer until the walker is updated. That's the
invariant v5 Phase J established; the audit notes in
[`04-SEMA.md`](04-SEMA.md) describe it.

---

## What's still imagined, not yet built

The classical "memory safety analyses" from the original spec
(UAF, double-free, null deref, bounds, data race) are **not
implemented today**. Axle's ownership system + type system
prevents most of them **by construction**:

- Use-after-free across functions: caught by E0280 on `own<T>`.
- Double-free: impossible — the compiler inserts at most one
  `axle_shared_free` per `shared<T>` path, and arenas don't free
  individually.
- Null dereference: primitive types are non-nullable; opt-in via
  `Nullable<T>`.
- Bounds on array indexing: a static-bound check would catch
  constant out-of-range indices at compile time; dynamic checks
  fall to a runtime-insert path the codegen doesn't currently
  emit. Roadmap item.
- Data race on `shared<T>`: refcount ops are atomic; racing user
  data is prevented by `synchronized` and ownership flow (you
  can't send a `mut<T>` across `spawn`).

The gaps that *do* need dynamic analysis — mostly bounds checking
on non-constant indices and some fine-grained data-race patterns
around non-shared aliased data — are tracked in
[`roadmap/remaining.md`](../roadmap/remaining.md). They'll land as
`HirVisit` walkers emitting `SemanticError`, in the same
architectural slot as `ownership_check` / `exception_check` /
`type_check`.

---

## Where to look in the code

```
crates/axle_sema/src/hir_builder/
├── escape.rs           // HirVisit (read) + HirVisitMut (rewrite)
├── ownership_check.rs  // ParamCounter + MutationTracker
├── exception_check.rs  // ExceptionVisitor
└── type_check.rs       // 4 focused visitors
```

Each file is ~100–300 lines and is the model to follow when a
new analysis lands. The audit's "Phase J" commits (`9f18bee`) are
worth reading for the refactor that collapsed ~720 lines of
hand-rolled match cascades into these focused `HirVisit` impls.
