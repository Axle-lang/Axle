# Audit Axle — chasse aux bugs (sema + codegen)

> **Note d'honnêteté méthodologique.** Le périmètre demandé (axle_sema ~1.6 Mo + axle_codegen ~1.3 Mo + docs + ownership/arena) dépasse ce que j'ai pu couvrir en deux passes. J'ai inspecté en profondeur ~50 fichiers ciblés sur les zones les plus à risque (ownership flow, allocations, exceptions, dispatch, casts, cleanup, transforms). Ce rapport ne contient **que des findings vérifiés ligne par ligne dans le code source**. Les zones non couvertes sont listées en §6.

---

## 1. Résumé exécutif

| Sévérité | Compte |
|---|---|
| Critique | **0** |
| Majeur | **1** |
| Mineur | **1** |
| **Total** | **2** |

**Modules les plus touchés :**

| Module | Bugs |
|---|---|
| `axle_codegen/hir_codegen/assignment/` | 1 (BUG-008) |
| `axle_codegen/hir_codegen/expr/casts.rs` | 1 (BUG-015) |

---

## 2. Inventaire des bugs

### BUG-008 — Écriture sur un field d'un struct **by-value** silencieusement ignorée (erreur silencieuse)

- **Sévérité :** Majeur
- **Catégorie :** erreur silencieuse / résultat faux sans diagnostic
- **Localisation :** `crates/axle_codegen/src/hir_codegen/assignment/lvalue.rs:57-80` (`field_lvalue_ptr`), comportement assumé en commentaire ligne 50-56.
- **Comportement actuel :** Quand `receiver` est by-value (non-pointeur), le code spill dans un alloca via `as_ptr_or_spill`, puis émet le `store` dans cet alloca. **L'alloca est jeté à la fin du frame** — l'écriture n'a aucun effet observable. Aucun diagnostic n'est levé. Le commentaire le concède : *"the alloca write is discarded at end of function, which mirrors the semantics of mutating a non-reference struct literal: the write compiles but has no observable effect."*
- **Comportement attendu :** Soit sema rejette ce shape (lvalue write sur un struct by-value récupéré d'une expression non-référencée), soit codegen lève un `CodegenError::Unsupported` avec un span. L'erreur silencieuse contredit le principe documenté dans `codegen/README.md` §"Invariants" point 3 : *"No silent fallback. Variants without lowering → CodegenError::Unsupported."*
- **Scénario de reproduction :**
  ```axle
  struct P { x : i32, y : i32 }
  fn get_p() : P { return P { x: 1, y: 2 }; }
  fn main() {
    get_p().x = 42;   // silencieusement no-op
  }
  ```
- **Conséquence :** Programme syntaxiquement valide qui ne fait rien à runtime. Confusion utilisateur garantie. Pas de crash, pas de panic, juste un résultat faux.
- **Correction proposée :** Détecter à sema (check de lvalue : un `HirLValue::Field { receiver, .. }` doit avoir un receiver lvalue-stable — `Local`, `Param`, autre `Field`/`Index`/`Deref`). Émettre une nouvelle erreur Exxxx "cannot mutate field of temporary value". OU à codegen retourner `unsupported(msg::FIELD_WRITE_ON_BY_VALUE_TEMPORARY)`.

---

### BUG-015 — `casts::fptosi` UB silencieux sur valeurs hors plage / NaN / ±Inf

- **Sévérité :** Mineur (UB connu et documenté en commentaire)
- **Catégorie :** UB / spec floue
- **Localisation :** `crates/axle_codegen/src/hir_codegen/expr/casts.rs:91-112`.
- **Comportement actuel :** Le commentaire reconnaît : *"Out-of-range / NaN / ±Inf values are poison (not saturated)"*. Aucun garde ni saturation intrinsic (`@llvm.fptosi.sat.iN.fM`). Toute conversion `f → i` hors range produit poison.
- **Comportement attendu :** Soit la spec Axle dicte la sémantique (saturation, abort, ou laissé en UB), soit le runtime garde le cast. Aujourd'hui le user n'a aucun moyen de prévoir le comportement.
- **Correction proposée :** Décision de spec à arbitrer. Si saturation, basculer sur l'intrinsic LLVM `fptosi.sat`. Si abort, émettre un guard `f.is_finite() && fmin <= f <= fmax` avant le cast.

---

## 3. Cas limites et trous de couverture

| # | Trou | Risque | Recommandation |
|---|------|--------|-----------------|
| 1 | `narrow_to_hir` / `widen_to_storage` ne gèrent **que** `Bool`. Le commentaire dit "the only case today is Bool", mais `Char` est stocké en `i32` selon `index.rs:63-65`. Si un jour Char est stocké en i8/i16, un trou silencieux apparaît. | Latent / bonne hygiène. | Ajouter un `debug_assert!(storage == map(ty))` pour les autres types. |
| 2 | `walk_loop_body_fixpoint` cap à 8 itérations, puis `debug_assert!(converged, ...)` en debug et silencieux en release. Un programme pathologique en release perd potentiellement un E0501/E0506. | Faux négatif sur cas adverse. | Émettre une E0xxx "ownership analysis incomplete" plutôt que silence. |
| 3 | `arena_globals` utilise `Linkage::Internal` + `thread_local` — l'invariant "single-module-per-binary" est rappelé en commentaire mais **non vérifié**. Un futur linker multi-module désynchroniserait la chunk pool. | Connue mais non gardée. | Ajouter une assertion build-time ou un `debug_assert` au link. |
| 4 | `emit_arena_alloc::emit_fast_path` — `aligned` est calculé à partir d'un `cur` lu non-atomiquement. Si le code Axle promet la cohérence thread-locale (TLS) c'est OK. Si jamais des allocations arena traversent un async-spawn sans bascule TLS, race. | Dépend du modèle d'exécution. | Vérifier que tout spawn isole le contexte arena. |
| 5 | `double_await` n'est pas branch-aware (documenté). Un `if (cond) { await x; }` followed by `await x;` produit un faux positif E0510. | Documenté comme intentionnel ("intentionally coarse"). | Pas un bug actuel, mais à promouvoir vers un tracker lattice complet à terme. |
| 6 | `range_check` rejette TOUT for-of dont l'iterable n'est pas `Range<T>` strict. Ne peel pas `Nullable<Range<T>>`. | Limitation acceptée. | Peeler `Nullable` au moins, pour cohérence avec les autres peels. |
| 7 | `unsupported_features` push une erreur pour `TryResources` mais ne descend pas dans le body. Si le body contient un `TryResources` imbriqué ou une autre feature unsupported, on n'a qu'une erreur sur le parent. | Possible mais limité. | Walker quand même les enfants pour signaler toutes les features unsupportées en une passe. |
| 8 | `lvalue_ptr::index_lvalue_ptr` ne fait pas de bounds check à l'écriture. Sema couvre les littéraux, mais pas les indices dynamiques. | UB sur out-of-bounds. | Aligner sur `malloc_array` qui garde déjà `count > 0` à runtime. |

---

## 4. Cohérence sema ↔ codegen

| Construction | Statut sema | Statut codegen | Écart |
|---|---|---|---|
| `RefcountInc` | Émis par sema sur escape `shared<T>` | `refcount_inc` OK | Aucun |
| `Free` | E0506 sur use-after-free | `free_stmt` émet `free(ptr)` | OK |
| `ArenaAlloc` | `escape` pass route vers ArenaAlloc | `emit_arena_alloc` complet | OK structurellement |
| `StackAlloc` | `promote_stack_allocations` réécrit `HeapAlloc → StackAlloc` | `stack_alloc` OK avec entry-alloca | OK |
| `MallocArray` | Sema rejette littéraux ≤ 0 | Guard runtime pour non-littéraux (`count <= 0`) | OK |
| Field write sur struct by-value | Pas de rejet | Silently no-op | **BUG-008** |
| Casting f → i hors plage | Pas de check | UB silencieux | **BUG-015** |
| `Cast(Downcast)` | Variant existe | `Err(Unsupported)` | OK (rejeté loud) |
| `Lambda` / `AsyncBlock` | E0700 / E0701 (sema rejet) | `Internal(LEAKED_PAST_SEMA)` | OK (rejet en cascade) |

---

## 5. Plan de correction priorisé

### Ordre recommandé

| # | Bug | Pourquoi cet ordre | Dépendances |
|---|---|---|---|
| 1 | **BUG-008** (field write sur by-value) | Erreur silencieuse, viole "no silent fallback" | Préférable de corriger côté sema (nouvelle erreur Exxxx). Codegen → fallback `unsupported` en attente |
| 2 | **BUG-015** (fptosi UB) | Spec à arbitrer d'abord | Décision spec → choix d'implémentation |

### Tests de non-régression à ajouter

Convention : positifs dans `tests/samples/`, négatifs avec `result.is_failed` selon le pattern existant.

| Bug | Test | Type |
|---|---|---|
| BUG-008 | `samples/field_write_temporary_rejected.axle` — `get_p().x = 42;` → sema rejette | `result.is_failed` |
| BUG-015 | À définir une fois la spec arbitrée | — |

---

## 6. Zones non couvertes (pour passes ultérieures)

Le périmètre étant trop large pour un audit en une passe, voici la liste ordonnée des zones à attaquer ensuite, par densité de risque estimée :

1. `axle_sema/src/hir_builder/expr/` (~300 ko, 8 sous-dossiers) — lowering AST→HIR des expressions, où vivent typiquement les bugs de typage et de propagation `Result`.
2. `axle_codegen/src/hir_codegen/loops/` (~100 ko) — auto_hint, range, idiom — métadata par-loop attachée au latch, potentiellement riche.
3. `axle_codegen/src/hir_codegen/concurrency/thunk.rs` — pack/unpack des args, free de la struct args ; haute densité de bugs mémoire potentiels.
4. `axle_sema/src/hir_builder/transforms/escape/` (28 ko sur arena + collector + promoter) — *load-bearing* pour les décisions de stockage ; toute incohérence ici corrompt l'ownership analysis et le codegen.
5. `axle_codegen/src/hir_codegen/functions/` — emit_body, declare, return_policy.
6. `axle_sema/src/assignability/` — assignabilité, polymorphism.
7. `axle_codegen/src/hir_codegen/types.rs` — `type_mapper`, layouts struct, l'invariant *trailing `__type_id` slot* (BUG-006 dépend de sa stabilité).
8. `axle_codegen/src/hir_codegen/builtins/print.rs` — variadic-like format inputs.
9. `axle_runtime/src/refcount.rs` (déjà partiellement lu pour BUG-001) — vérifier les invariants `axle_shared_alloc` / `axle_refcount_increment` (alignment, saturate).
10. `axle_sema/src/hir_builder/checks/ownership/flow/walk.rs` lignes 192-285 (Switch/TryCatch/TryResources/Synchronized/SuperCall handling) — code vu mais sans le détail des sous-types HIR.

---

*Fin du rapport. Aucun finding par extrapolation ou par mémorisation — chaque entrée pointe vers une ligne précise vérifiée dans le code source.*
