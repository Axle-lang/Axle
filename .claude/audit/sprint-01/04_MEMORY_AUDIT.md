# MEMORY_AUDIT — Axle compiler

> **Périmètre** : runtime memory model end-to-end — arena, refcount, escape, ownership flow, FFI marshal, cleanup chain, mutex/spawn, OOM.

---

## 1. Statut global

`MAINTENANCE` côté petits items. **3 chantiers S1 structurels restent ouverts** parce qu'ils traversent runtime + codegen + sema et exigent leur propre multi-commit sprint :
1. **A-02 / A-03** — drop insertion `shared<T>` (pass sema entière + codegen branch sur retour `axle_refcount_decrement`).
2. **F-01** — unification ordering clean exit vs unwind exit dans cleanup chain.
3. **G-01** — payload exception réelle (vs placeholder 24B zeroed thread-local).

L'allocation côté arena, refcount, escape, ownership flow est solide.

---

## 2. Items fermés (référence)

### 2.1 Refcount / handles / shared (B + H)

- **B-01** saturate-or-abort sur `axle_refcount_increment` overflow.
- **B-03** `_weak` field dead retiré + padding alignment.
- **B-04** Acquire fence avant last refcount drop.
- **B-05** `(user_ptr % 16 == 0)` debug_assert dans `refcount_increment` / `decrement`.
- **H-02** `NEXT_HANDLE` négatif → abort (post `i64::MAX` wrap).
- **H-03** `ArenaBorrowGuard` reentrance guard (debug builds) pour `with_state`.

### 2.2 Arena (C)

- **C-02** `axle_arena_reset` null-pointer guards.
- **C-03** `legacy_try_alloc` utilise `checked_add` (anti wrap usize).
- **C-04** freelist plafonné à `MAX_FREELIST_CHUNKS = 8`.
- **C-16** `huge_calloc` malloc fallback honore le flag `zeroed`.
- **I-03** `axle_arena_allocate(0)` retourne null sans consommer de header.

### 2.3 Escape analysis / ownership flow (D + E)

- **D-01** escape collector peel `Field` / `Index` / `Deref`.
- **E-01 → E-05** ownership walker descend dans `Throw` / `TryCatch` / `TryResources` / `Synchronized` / `SuperCall` / `Defer`.

### 2.4 Exception runtime (F + G + J)

- **A-05** `axle_unhandled_exception` appelle `axle_arena_free_all` avant `exit(1)`.
- **F-03** `axle_unhandled_exception` reverse-lookup le nom de classe via `EXCEPTION_REGISTRY` (plus de `class_id=42` orphelin).
- **F-04** `eprintln!` dans `axle_native_throw` gated sur `AXLE_VERBOSE` (catch silent par défaut, unhandled toujours imprimé).
- **G-04** `last_raised::set` gated `cfg(test)` / `test-mirror` feature.
- **J-01** `axle_shared_alloc` `HEADER_SIZE + user_size` via `checked_add`.
- **J-05** `axle_native_throw` diagnostic dédié pour classe non-registered (eprintln spécifique, dispatch fallback `u32::MAX`).

### 2.5 FFI marshal (G partiel)

- **G-03 OOM silencieux** : `AxleString::from_rust` raise `IllegalStateException` (pending `OutOfMemoryError` dédiée) au lieu de retourner silencieusement un null.

### 2.6 A-01 partiel — symbol `axle_string_free` exposé

`axle_runtime::marshal::axle_string_free(ptr)` + `axle_common::abi::symbol::STRING_FREE` ajoutés. Le drop côté codegen — émission d'un call à scope-exit de tout binding qui reçoit un `from_rust`-shaped value — reste à câbler (cf. §3). **Drop impl sur `AxleString` rejeté** : le type est `repr(transparent)` et l'ABI overload borrowed (param) vs owned (return) → un `Drop` unconditionnel double-free sur tous les paramètres.

---

## 3. OPEN ITEMS

### 3.1 A-01 (S1) — câblage codegen de `axle_string_free` *(infra runtime prête)*

Sema/codegen doit insérer `call axle_string_free(ptr)` au scope-exit de chaque binding qui reçoit un `AxleString` retourné d'un `#[axle_native]` shim. Le symbol existe, l'ABI est prête.

### 3.2 A-02 / A-03 (S1) — drop insertion pour `shared<T>`

1. **Sema** : `transforms/drop_insertion.rs` (new) — walk les bodies, à chaque scope-exit (block end / early return / throw), insérer `HirExprKind::RefcountDec(local)` LIFO pour chaque binding `HeapShared` actif.
2. **Codegen** : `alloc/refcount.rs::refcount_dec` doit capturer le retour `i32`, brancher sur `==1 → invoke_dtor + axle_shared_free`.
3. **Pipeline** : drop_insertion AVANT `termination::compute` / `tail_call::compute` (cf. I-02).

### 3.3 F-01 (S1) — ordering divergent clean exit vs unwind exit

`flush_pending_defers → emit_pending_cleanups → emit_arena_reset` (clean) vs ordre inverse defers/cleanups en unwind. **Différence sémantique observable** : `try { sync(mutex) { throw; } }` libère le mutex AVANT le defer ; le path return libère le mutex APRÈS le defer. Fix : single LIFO stack mêlant defers + acquired resources, popped en ordre vrai LIFO.

### 3.4 G-01 (S1) — payload exception réelle

Le 24-byte placeholder thread-local est zeroed → `e.message` / `e.code` toujours `""` / `0` quand l'exception vient d'un natif. Fix : `axle_native_throw` alloue un vrai Exception object (libc::malloc + Vec tracking pour cleanup à `axle_take_exception`).

### 3.5 Items S2-S4 restants

- **A-04 (S2)** : vérifier que `escape/arena.rs` rejette `return arena Foo()` (promotion vers HeapAlloc ou erreur sema explicite).
- **B-02 (S2)** : storer `size` dans le header de `axle_shared_alloc` (16→24B) OU debug_assert layout validity au free. Aucun trade-off clair.
- **C-01 (S2)** : doc top-level "ArenaRef ne survit pas à la fonction où il a été alloué".
- **C-05 (S4)** : `axle_arena_free_all` ne reset pas les inlined fast-path globals (TLS). Bénin tant que le seul caller est `axle_unhandled_exception` (terminal). À documenter si un autre caller apparaît.
- **D-02 (S2)** : escape collector — vérifier `Compound Assign Local` ne perd pas l'escape du 1er allocation.
- **D-03 (S3)** : `local_origins` build par block — vérifier rebind inner-scope ne shadow pas le mapping.
- **F-02 (S2)** : exception carrying ArenaRef field (future) — tripwire à documenter.
- **F-05 (S4)** : `axle_panic_msg` walk 4096 bytes sans validation per-page (cas rare).
- **G-02 (S2)** : exception registry lock + iterate par throw → contention multi-thread. Migrer vers `OnceLock<HashMap>` write-once + read-only après init.
- **H-01 (S2)** : `KEYS` HashMap mutex registry croît sans bound — pas de `axle_mutex_destroy`. Codegen-side fix.
- **H-04 (S4)** : `axle_thread_id` Atomic wrap (similar H-02).
- **I-01 (S2)** : pas de `axle_runtime_init` / `axle_runtime_shutdown` global hook.
- **I-02 (S2)** : ordre pipeline `drop_insertion AVANT termination / tail_call` à documenter une fois drop_insertion landé.
- **I-04 (S3)** : escape ne visite pas les captures de `Lambda` / `Closure`. À tester via fixture si Lambda lowering avance.

---

## 4. Métriques

| Métrique | Avant | Maintenant |
|---|---:|---:|
| Items closed (S1-S4) | 17 | 25 |
| Items S1 restants | 4 | 4 (3 structurels + A-01 partiel câblage codegen) |
| `axle_string_free` FFI symbol | absent | landed |
| `AxleString` OOM silencieux | oui | raise `IllegalStateException` |
| `EXCEPTION_REGISTRY` reverse-lookup au unhandled | non | oui (class name imprimé) |
| `eprintln` dans `axle_native_throw` | toujours | gated `AXLE_VERBOSE` |
