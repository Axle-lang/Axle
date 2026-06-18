# Plan — Reliquat de l'audit `hir_builder` ↔ `hir_codegen` (sprint-02)

## Context

> ⚠️ **État au 2026-06-15** — vérification ligne-à-ligne du code : **Phase B (trio
> stamp-and-read) et Phase C (noalias) sont FAITES**, voir « Déjà fait » ci-dessous.
> Le reliquat actif se réduit à la **Phase A** (hygiène mécanique), la **Phase D**
> (`coerce_numeric`, toujours présente — fallback du plan applicable) et les **Phases
> E/F** (polish optionnel). L'audit source `.claude/audit/sprint-02/…` **n'existe
> plus** (répertoire vidé) ; ce plan se suffit à lui-même.

Le but de l'audit était de rendre `axle_codegen` un pur transcripteur (« sema décide, codegen lit », CONV-001). Ce plan ne traite **que le reliquat réel**, re-séquencé et corrigé pour la structure de code d'aujourd'hui.

### Déjà fait (NE PAS refaire)
- **Auto-hint déplacé en sema** : les walkers vivent dans `crates/axle_sema/src/hir_analyses/loop_unroll/{nested,random_access,small_unroll}.rs` + `index_signedness/strided.rs`. Le dossier `hir_codegen/loops/auto_hint/` **n'existe plus** (§2.5 fait).
- **Dispatcher propre** : `hir_codegen/stmt/dispatcher.rs` lit `unroll_directive` via `super::loops::vectorize_hint_from_directive(...)` — routage pur, aucune décision (§2.1/§2.4 faits).
- **Pipeline d'analyses consolidé** : `hir_analyses::run_all(program)` appelé en une ligne depuis `pipeline/orchestrate.rs::run_analyses`. Les analyses sont dans le module séparé **`hir_analyses/`**, pas dans `hir_builder/analysis/` (réorg §6.2 caduque).
- **Nullness load-side stampé** : analyse `hir_analyses/load_abi_attrs.rs` → `LoadAbiAttrs.nonnull` sur `HirFieldExpr`, lu par `mem/field.rs` via `nonnull_md::attach_from_stamp` (§3.1 fait).
- **Splits déjà faits** : `type_def/` (dossier + `passes/field_layouts.rs`), `hir_passes/escape/arena/` (scope/promote/mod), `passes/` propre.
- **Phase B — trio stamp-and-read LIVRÉ** (variantes, parfois supérieures au plan) :
  - **B.1 `tail_expr_returns`** : champ sur `HirFunction` (`program/function.rs:262`), analyse `hir_analyses/tail_expr.rs`, lu par `functions/emit_body.rs:179`. **Fait.**
  - **B.2 zero-init** : stampé non pas par champ d'alloc mais via la side-table programme `HirProgram.requires_zero_init: HashMap<TypeId, bool>` (analyse `hir_analyses/zero_init.rs`), lue par `alloc/heap.rs:194-195`. `needs_zero_init` subsiste mais **lit le stamp** (contrat respecté). **Fait.**
  - **B.3 call effects** : stampé sur le champ `HirCallExpr.effect { preserves_caller_locals }` (`expr/payloads.rs:192`, analyse `hir_analyses/call_effects.rs`), lu par `expr/calls.rs:36`. La fonction `call_is_pure` est **entièrement supprimée**. **Fait.**
- **Phase C — `noalias` dans `ParamAbiAttrs`** : `ParamAbiAttrs::noalias` (`program/binding.rs:102`) ; `HirParameter` ne porte plus de champ séparé. **Fait.**

### Reliquat réel (ce plan)
La violation cœur encore vivante est **`coerce_numeric`** (Phase D) : elle passe à travers le watchdog `check_no_hir_walker_in_codegen.sh` (prend `TypeId`, pas un `&HirExpr` nu) — violation du *contrat*, pas un gate CI rouge. S'y ajoutent l'hygiène mécanique (Phase A) et le polish optionnel (E/F). Objectif : sans changer aucun comportement observable (samples `compile_pass`/`compile_fail` et `invariants.rs` identiques).

---

## Précondition — baseline verte
Le working tree porte du travail non commité (split `type_def/`, `passes/field_layouts.rs`, `stdlib_class/synthesize.rs`, `invariants.rs`). **Le finaliser/committer et obtenir une baseline verte** (`cargo test --workspace`, `cargo clippy -- -D warnings`, `cargo fmt --check`, tous les `tools/check_*.sh`) **avant** d'entamer une phase. Chaque phase ci-dessous est *gated* : elle doit compiler + passer toute la suite avant la suivante.

---

## Phase A — Hygiène mécanique (zéro changement de comportement)

**A.1 — Supprimer le shim `ctx/runtime_attrs.rs`** (§4.1, 34 LOC)
- Le seul callsite (`ctx/program_codegen.rs`) appelle directement `optimization::runtime_attrs::apply(...)` au lieu de `apply_runtime_purity_attrs`.
- Supprimer le fichier + sa déclaration `mod` dans `ctx/mod.rs`.

**A.2 — Supprimer les compat re-exports** (§3.5)
- Bloc `hir_codegen/mod.rs:78-88` (`#[allow(unused_imports)] pub(crate) use ...` : `dispatcher as dispatch_expr`, `dispatcher as dispatch_stmt`, `free as free_stmt`, `heap as allocation`, `stack as alloca`, `calls`, `casts`, …).
- Search/replace mécanique des ~28 sites : `super::dispatch_expr` → `super::expr::dispatcher`, `super::dispatch_stmt` → `super::stmt::dispatcher`, `super::allocation` → `super::alloc::heap`, `super::alloca` → `super::alloc::stack`, `super::free_stmt` → `super::alloc::free`, `super::runtime_call` → `super::runtime::call_builder`, et les alias `numeric/calls/casts/...` repointés sur `super::expr::*`.
- Vérifier par `grep -rn` zéro résidu, puis retirer le bloc + `#[allow(unused_imports)]`.

**A.3 — `generic_instances` : virer le `&'static str` de la clé** (§3.6)
- `ctx/lower_ctx.rs:98` : `HashMap<(TypeId, Vec<&'static str>), TypeId>` → `HashMap<(TypeId, Vec<MonoDim>), TypeId>`.
- Définir `pub enum MonoDim { I32, I64, F64, String, … }` (set fini, cf. `crates/axle_stdlib/README.md`) à côté du site d'instanciation `hir_builder/stdlib_class/instantiate/mod.rs` (clé construite en `:216`, insérée en `:332`).
- Adapter la construction de `cache_key` pour mapper les dims source → `MonoDim`. Supprime le besoin de `Box::leak`/set hardcodé.

**A.4 — `ScopeGuard` RAII pour `with_scope`** (§4.6)
- Nouveau `hir_builder/ctx/scope_guard.rs` : guard `Drop` qui pop `null_scope`/`bounds_scope`/`scope` en ordre LIFO inverse de leur push.
- `with_scope(f)` devient un thin wrapper créant le guard. (`scope.rs::push/pop` restent ; le guard garantit l'appariement.)

*Gate A : tests verts + watchdogs verts. Aucun diff de comportement.*

---

## ~~Phase B — Trio « stamp-and-read »~~ — ✅ FAIT (voir « Déjà fait »)

B.1 `tail_expr_returns`, B.2 zero-init (side-table `HirProgram.requires_zero_init`),
B.3 call effects (`HirCallExpr.effect`, `call_is_pure` supprimée) sont **tous livrés**.
Rien à refaire.

## ~~Phase C — `noalias` dans `ParamAbiAttrs`~~ — ✅ FAIT

`ParamAbiAttrs::noalias` (`program/binding.rs:102`) est en place ; `HirParameter` ne
porte plus de champ séparé. Rien à refaire.

---

## Phase D — `coerce_numeric` → Cast explicite en sema (§2.2) — **le plus risqué, isolé en dernier**

**Constat précis** : sema stampe déjà `unified_ty` sur `HirArithBinary`/`HirCmpBinary` (cf. `hir_builder/expr/binary/arith.rs:116`). `coerce_numeric` (codegen `expr/numeric.rs`, 131 LOC) ne *décide* rien : il émet mécaniquement sext/zext/trunc/sitofp/fpext/fptrunc pour amener l'opérande au `unified_ty`. La cible de l'audit est la **déduplication** avec `casts::lower` (`expr/casts.rs`), pas une fuite de décision.

- Sema : dans `expr/binary/arith.rs::check` (et `cmp.rs::check`), envelopper chaque opérande dont le type ≠ `unified_ty` dans un `HirExprKind::Cast { expr, target: unified_ty, kind: <CastKind approprié> }`. Réutilise la machinerie `Cast` existante (vérifier `CastKind` dans `axle_hir`). Les payloads `unified_ty` peuvent alors être retirés (ou conservés inertes le temps de la transition).
- Codegen : supprimer `expr/numeric.rs::coerce_numeric` ; `ops/arith.rs` (`:46-47`) et `ops/cmp.rs` (`:37-38`) n'appellent plus rien — les opérandes arrivent déjà au bon type LLVM via les nœuds `Cast` lowés par `casts::lower`.
- **Pièges à couvrir** (sinon régression) : (a) opérande SIMD `Vec` — pas de Cast, shapes déjà égales ; (b) le passage tolérant `null`/pointeur-dans-slot-numérique que `coerce_numeric` laisse passer (lignes 46-49, 59-61) — `casts::lower` doit reproduire ce pass-through ou sema ne pas insérer de Cast dans ce cas ; (c) `i1`/bool → zext (pas sext).
- **Tests** : snapshots `pretty/*` à régénérer (la HIR contient désormais des `Cast` explicites). Tous les `tests/samples/compile_pass/arith_*` doivent produire un binaire identique.
- **Fallback** : si l'insertion de Cast s'avère trop invasive (cas tolérants ci-dessus), conserver `coerce_numeric` et documenter que la décision (`unified_ty`) est déjà en sema — le contrat est alors respecté en esprit. Décision à prendre à l'impl selon l'ampleur du diff snapshot.

*Gate D : binaire/IR observable-identique ; samples arith verts.*

---

## Phase E — Dédup structurelle (optionnel, valeur moyenne)

**E.1 — `ForRangeView` pour `ForOf`/`ForIn`** (§5.1)
- L'or-pattern `ForOf | ForIn` (dispatcher + `loop_shape`) duplique le traitement de deux structs identiques (`axle_hir` hors périmètre ⇒ pas de fusion HIR). Introduire une vue commune `ForRangeView { pattern, iterable, body, vectorize_hint, has_outer_continue, unroll_directive }` consommée des deux côtés.

**E.2 — Enum `LoopShape` complet** (§4.4) — *nice-to-have*
- `hir_analyses/loop_shape.rs` ne stampe aujourd'hui que `has_outer_continue`. Enrichir vers `LoopShape { Affine | Strided | RandomAccess | Generic }` stampé sur les loops, factorisant les détecteurs `loop_unroll/*`. Gros chantier ; à évaluer seulement si E.1 le rend naturel.

*Gate E : tests verts.*

---

## Phase F — Splits de fichiers (polish, **pas de gate CI rouge**)

⚠️ Le cap CONV-017 / `check_file_lengths.sh` est **450 lignes de prod** (hors tests inline). Aucun fichier ne le dépasse aujourd'hui (`error/msg/invariants.rs` 450, `ctx/program_codegen.rs` 447, `expr/match_expr.rs` 445, `loops/range.rs` 412, `ctx/emit_state.rs` 397, `alloc/heap.rs` 361, `ctx/cache_api.rs` 359). Le seuil de 350 de l'audit est une préférence, pas la règle. **À faire uniquement si le temps le permet**, par sous-thème (cf. §8.2 de l'audit) : `range/{header,body,update,induction}`, `emit_state/{bindings,scopes,caches,cache_keys}`, `program/{new,compile,api}`, `cache_api/{locals,heap_ptr,gep,arith,cast}`, `alloc/{kinds,init,ctor,stdlib_handle}`, `error/msg/invariants/{expr,stmt,types,runtime}`.

---

## Fichiers critiques

| Zone | Fichiers |
|---|---|
| Sema (Cast — Phase D) | `hir_builder/expr/binary/{arith,cmp}.rs` |
| Codegen (suppressions — Phase D/A) | `expr/numeric.rs` (suppr. `coerce_numeric`), `ctx/runtime_attrs.rs` (suppr.), `hir_codegen/mod.rs` (compat re-exports), `ops/{arith,cmp}.rs` |
| Sema (hygiène — Phase A) | `ctx/lower_ctx.rs` + `stdlib_class/instantiate/mod.rs` (MonoDim), `ctx/scope_guard.rs` (nouveau) |

## Réutilisation (existant à ne pas réinventer)
- Side-tables : suivre le pattern `HirProgram.tail_call_sites` / `loop_shape: HashMap<HirNodeId, LoopShapeInfo>` pour `call_effects`.
- Stamp lu en codegen : modèle `LoadAbiAttrs.nonnull` → `nonnull_md::attach_from_stamp` (mem/field.rs) ; `unroll_directive` → `vectorize_hint_from_directive` (loops).
- `CastKind` + `casts::lower` (codegen `expr/casts.rs`) déjà en place pour Phase D.
- `hir_analyses/loop_unroll/*` montre comment une analyse déplacée-en-sema est structurée.

## Vérification (par phase, gated)
1. `cargo build --workspace && cargo test --workspace`
2. `cargo clippy --workspace -- -D warnings && cargo fmt --check`
3. Tous les `tools/check_*.sh` (notamment `check_no_hir_walker_in_codegen.sh`, `check_no_panic_family.sh`, `check_file_lengths.sh`, `check_layers.sh`, `check_no_handwritten_hir_function_literal.sh`).
4. `tests/samples/{compile_pass,compile_fail}` + `crates/axle_sema/tests/invariants.rs` : **identiques** (CONV-034).
5. Après Phase D : diff binaire/IR nul sur `arith_*` ; régénérer snapshots `pretty/*` et inspecter que seuls des nœuds `Cast` apparaissent.
6. Greps de non-régression finaux pour le reliquat : `coerce_numeric`, `apply_runtime_purity_attrs`, `dispatch_expr` ⇒ zéro hit (hors docs). (`call_is_pure` est déjà à zéro ; `needs_zero_init` subsiste mais lit le stamp `requires_zero_init`.)
7. CONV-035 : mettre à jour la doc d'aire concernée (`.claude/docs/sema/analyses/*`, `codegen/*`) **dans le même commit** que le comportement.

## Risques
- **Phase D** (Cast) : seul changement de forme HIR ; risque snapshot + cas tolérants (null/SIMD/bool). Isolé en dernier, fallback documenté.
- **Phase A** : mécanique, faible risque (suppression de shim + repointage de re-exports + MonoDim + ScopeGuard).
