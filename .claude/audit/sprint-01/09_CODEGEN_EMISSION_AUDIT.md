# CODEGEN_EMISSION_AUDIT — Axle compiler

> **Périmètre** : qualité d'émission IR par `axle_codegen` — IR redondante, patterns coûteux, caches, runtime call builder, alloc lowering, alignment, exceptions / unwind. NE couvre PAS : metadata/attrs LLVM, passes HIR, bugs critiques.

---

## 1. Statut global

`MAINTENANCE`. Le body original (615 lignes) a été retiré : verification montre que la moitié du Top-10 était déjà landée (A-3, A-6, A-9 ops/cmp.rs:113-114 fast-path direct ptr-icmp, A-10, A-11, A-12, B-1, B-2, B-5, B-6 `AbiResolver<'a>` est déjà un wrapper référence, B-8, C-1 indexing no-clone, C-2, C-5, D-3, D-6, G-2, I-2, A-8 update block déjà gated sur body_has_outer_continue), l'autre moitié restant structural.

---

## 2. OPEN ITEMS

### 2.1 IR shape — refactors structurels

- **A-1** `tuple_init` / `struct_init` / `array_init` (cf `tuple.rs:10-32`, `struct_init.rs:12-41`, `array/init.rs:11-44`) émettent encore alloca + memset + stores + load. Refactor vers `insertvalue` chain (ou const-aggregate quand tous les args sont const) — gate sur escape analysis pour ne pas casser les cas `&tmp`.
- **A-2** `match_expr` (`expr/match_expr.rs:33,80,114-117`) merge les bras via alloca + store + load au lieu d'un `build_phi`. Decision pending : si HIR_OPT-side phi insertion landera, `MergeAlloca` builder devient obsolète.
- **A-5** Multiple LLVM `ret` par fonction. Le dispatcher Rust `exit.rs::emit_function_exit` est unifié, mais chaque clean-exit path appelle son propre `build_return`. Cible : un epilogue block partagé, chaque exit `br epilogue` (roadmap §6.4).

### 2.2 Patterns coûteux

- **B-3** `EmitState.bindings.{locals, params, heap_buf_sizes, local_slot_classes}` toujours `HashMap<u32, T>` (`emit_state.rs:130,134,136,145`). LocalId/ParamId sont denses et monotones → `Vec<Option<T>>` économise le hash. Mechanical mais touche beaucoup de call sites.
- **B-4** `string_concat` O(N²) en chaîne LLVM-IR + runtime calls. `a + b + c + d` lower en `concat(concat(concat(a,b),c),d)` → 3 runtime calls + 3 buffers. Cross-ref HIR_OPT G.12.
- **B-9** `current_cleanup_depth` (`cleanup_chain.rs:25-32`) recompute iter+sum à chaque appel. Micro-opt marginal (call sites peu fréquents) — pas prioritaire.

### 2.3 Runtime call builder

- **D-1** `RuntimeCall::build` ne gère pas le post-call exception polling. Aujourd'hui géré séparément via `emit_post_call_unwind_check`. Surface limitée (2 sites direct-build_call : `heap.rs:226`, `calls.rs:188`) — low ROI sauf si on identifie des runtime FFI fns may-throw qui devraient poller (audit dédié runtime side requis).

### 2.4 Dépendances sema

- **E-3** `stamp_type_id` toujours émis pour les classes (`heap.rs:118-120`), même celles jamais down-castées. Nécessite un flag sema `has_dynamic_dispatch: bool`. Cross-ref LLVM A-24 (`!callees`).
- **E-4** `malloc_array` guard `count <= 0` toujours émis. Si bounds prouvent `count > 0`, peut être skipped. Sema bounds dep.
- **G-1** Constructor calls treated as can-throw même quand le user ctor est nothrow. Nécessite tracking sema `may_throw` per ctor. Cross-ref BUGS D-06, SEMA I6.
