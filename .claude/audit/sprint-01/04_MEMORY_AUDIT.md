# MEMORY_AUDIT — Axle compiler

> **Périmètre** : runtime memory model end-to-end — arena, refcount, escape, ownership flow, FFI marshal, cleanup chain, mutex/spawn, OOM.

---

## 1. Statut global

`MAINTENANCE`. **1 chantier S1 structurel restant** (multi-commit sprint, traverse runtime + codegen + sema) :

1. **A-02 / A-03** — drop insertion `shared<T>` (pass sema entière + codegen branch sur retour `axle_refcount_decrement`).

Plus deux S1 partiels :
- **A-01 partiel** : symbol `axle_string_free` landed, câblage codegen au scope-exit reste à faire.
- **G-01 partiel** : placeholder typé `ExceptionPayload` ; `e.message`, `e.code`, `e.__type_id` réels (code channel wired via `marshal::raise_with_code`) ; reste le heap-malloc cleanup pour les Exception subclasses avec layouts > base.

L'allocation côté arena, refcount, escape, ownership flow est solide.

---

## 2. OPEN ITEMS

### 2.1 A-01 (S1) — câblage codegen de `axle_string_free` *(infra runtime prête)*

Sema/codegen doit insérer `call axle_string_free(ptr)` au scope-exit de chaque binding qui reçoit un `AxleString` retourné d'un `#[axle_native]` shim. Le symbol existe, l'ABI est prête. Nécessite :
- côté sema : tracker quels bindings reçoivent un `AxleString` owned (return d'un native shim).
- côté codegen : emit le call dans la cleanup chain (mêmes ancres que `emit_pending_cleanups`).

### 2.2 A-02 / A-03 (S1) — drop insertion pour `shared<T>`

1. **Sema** : `hir_builder/transforms/drop_insertion.rs` (new) — walk les bodies, à chaque scope-exit (block end / early return / throw), insérer `HirExprKind::RefcountDec(local)` LIFO pour chaque binding `HeapShared` actif.
2. **Codegen** : `alloc/refcount.rs::refcount_dec` doit capturer le retour `i32`, brancher sur `==1 → invoke_dtor + axle_shared_free`.
3. **Pipeline** : drop_insertion AVANT `termination::compute` / `tail_call::compute` (déjà documenté dans `analysis/mod.rs` top doc).

### 2.3 G-01 (S1, partiel) — exception payload : heap-malloc cleanup pour subclasses

Partiel landed : placeholder typé, `e.message` / `e.code` / `e.__type_id` réels (thread-local CString lifetime, code channel via `marshal::raise_with_code`, no leak). Reste :

**Heap-malloc per throw** : nécessaire dès qu'une Exception subclass avec layout > base (ex. `IoError extends Exception { path: string }`) reçoit un native throw — le thread-local typé Exception ne couvre plus. Implique tracking cleanup à la `catch` scope-exit (même infra que A-01 cabling).

### 2.4 Items S2-S4 restants

- **H-01 codegen (S2)** : symbol `axle_mutex_destroy` exposé runtime-side ; reste à câbler côté codegen — émettre `call axle_mutex_destroy(lock_ptr)` au scope-exit du lock owner. Dépend de l'infra ownership-tracking partagée avec A-02/A-03.
- **I-04 codegen (S3)** : Lambda capture-escape analysis dépend de Lambda lowering — réactiver `arena/mod.rs:88-93` + descente collector dès que les lambdas sortent du stub.
