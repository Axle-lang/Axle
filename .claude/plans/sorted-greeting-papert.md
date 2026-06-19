# Consolidation `axle_sema` & `axle_codegen` — plan d'exécution

## Context

> ⚠️ **Mise à jour 2026-06-15 — re-vérification du code.** Ce plan est **encore très
> majoritairement à faire** (le gros morceau, Étape 3 `ScopeUnwind`, n'est pas entamé :
> pas de dossier `ctx/unwind/`, `cleanup_chain.rs` toujours présent, motif refcount toujours
> dupliqué entre `alloc/refcount.rs` et `alloc/array_free.rs`, `current_function()` toujours
> dans `termination.rs`, `DiagnosticToggle` toujours là, aucun des 3 nouveaux watchdogs).
> **Nuances :** (a) Étape 5 — la structure `BindingState.local_index` **existe déjà**
> (`ctx/emit_state.rs`), seul reste à brancher le lookup O(1) ; (b) Étape 0 — la doc
> `drop_insertion/mod.rs` (E1/A5#1) décrit **déjà** la protection réelle ; restent E2
> (« four » → « five stacks ») et E5 (« both chains agree »). L'audit source
> `.claude/audit/sprint-01/…` **n'existe plus** (répertoire vidé) ; le plan se suffit à lui-même.

Source : audit `.claude/audit/sprint-01/codegen_unification-cleanup_01_06_2026.md` (supprimé).
**Toutes les conclusions de l'audit ont été re-vérifiées contre le code actuel** par
exploration ciblée — voir §"Vérification" ci-dessous : chaque constat est CONFIRMÉ, sauf
corrections notées.

La codebase est mûre (23 watchdogs verts, erreurs/symboles centralisés, dispatchers
exhaustifs). Il n'y a **pas** de feature à ajouter. Le but est de supprimer les
**divergences silencieuses en zone mémoire** (la classe de défaut qui survit aux
linters et produit un double-free/fuite des mois plus tard) et de transformer des
invariants documentés en garanties machine. Objectif : un seul chemin de cleanup
ordonné, une seule source de vérité pour le drop refcount, des invariants vérifiés,
le seul point chaud O(L) ramené à O(1) — sans nouvelle feature, en préservant
l'intégralité des `compile_pass`/`compile_fail`.

Décisions validées avec l'utilisateur : périmètre **complet** (6 étapes) ; **3 nouveaux
watchdogs** anti-régression ; A5#2 **investigué via fixture-sonde** (build tranche
doc-vs-correctif).

### Vérification (état réel du code, corrections vs audit)
- A1/A2/A3/A4/B1/B2/B3/C1/D1/D2/D3/E1/E3/E4 : **CONFIRMÉS** aux lignes citées.
- **E2 / E5** : l'audit les situe correctement dans **`axle_codegen`** (`ctx/emit_state.rs::assert_clean`,
  `ctx/cleanup/unwind_chain.rs`) — fichiers confirmés existants.
- **Harnais de test** : discrimination par **chemin** (`compile_pass/` doit lexer+parser+
  typer+lower ; `compile_fail/` doit échouer avec **code d'erreur stable** déclaré en
  en-tête `// EXPECT_ERROR:`). Codegen ne teste que `compile_pass`
  (`crates/axle_codegen/tests/samples.rs`). Comptes réels : **352** compile_pass /
  **127** compile_fail / 8 pending (≈ chiffres de l'audit).
- **« Golden IR » = assertion sur IR textuelle** via `--emit=llvm` puis lecture du `.ll`
  et `assert!(body.contains(...))`. Précédent exact : `full_init_ctor_skips_memset`
  (`crates/axle_cli/tests/integration.rs:557`). Pas d'`insta`/golden binaire ; on utilise
  ce motif `--emit=llvm` + substring.
- A5#2 : le checker d'ownership existe (`hir_checks/ownership/flow/`, **E0504**
  `own_from_borrow`) — feasibility tranchée en build.

---

## Étape 0 — Documentation seulement (risque nul) — E1·E2·E3·E4·E5·A5#1

Réécrire en *état présent intemporel* (CONV-031/035), aucun changement de code :

- ~~`crates/axle_sema/src/hir_passes/drop_insertion/mod.rs` (doc « Aliasing trap »)~~ —
  ✅ **déjà à jour** : le doc décrit la protection réelle (`owned_origins`/`origins.resolve`).
  Rien à faire. **(E1/A5#1)**
- `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs::assert_clean` : « four stacks »
  → **cinq** (loop, defer, try_catch, finally, cleanup). **(E2)**
- `.claude/docs/sema/pipeline/overview.md` Phase 4 : intercaler **`auto_vectorize`** entre
  `monotonic_break` et `slot_class` (ordre réel : pipeline.rs:222). **(E3)**
- `.claude/docs/overview/pipeline.md` : la fence Acquire est dans le **runtime**
  (`crates/axle_runtime/src/refcount.rs:165`), pas « émise » en IR par codegen. **(E4)**
- `crates/axle_codegen/src/hir_codegen/ctx/cleanup/unwind_chain.rs` : retirer « both chains
  agree » (deviendra **vrai par construction** après Étape 3). **(E5)**

---

## Étape 1 — Helpers bas niveau, IR strictement identique — B1·B2·A4·D3

1. **`current_function()` (B1/B2) — dédup ✅ FAITE, reliquat cosmétique.** Le helper
   `current_function()` existe (`hir_codegen/termination.rs:33`) et est consommé par 16+
   sites ; **plus aucune réimplémentation inline** de
   `get_insert_block().and_then(|b| b.get_parent())` ne subsiste (anti-drift atteint).
   Reste seulement, si on veut clore B1/B2 à la lettre : **déplacer** le helper de
   `termination.rs` vers `ctx/llvm_helpers.rs` (à côté de `opaque_ptr_type`/`undef_of`/
   `zero_of`) et renommer le message `REFCOUNT_DEC_NO_INSERT_BLOCK` mal nommé
   (→ `NO_ENCLOSING_FUNCTION`). Le watchdog `check_no_inline_current_function.sh` (infra)
   verrouillera alors la maison unique.
2. **`emit_string_free(cg, ptr)` (A4).** Helper unique (corps =
   `RuntimeCall::new(cg, abi::symbol::STRING_FREE, Void).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)`).
   Appelé par les 3 sites : `stmt/dispatcher.rs::lower_string_free`,
   `ctx/cleanup_chain.rs::emit_owned_ffi_string_frees` (+ `…_above_depth`). Déléguer
   `emit_owned_ffi_string_frees()` → `…_above_depth(0)` (sémantiquement équivalent, vérifié).
3. **Supprimer l'état mort `DiagnosticToggle` (D3).** Retirer l'enum + champ
   `PipelineConfig::diagnostics` + les écritures `for_opt_level`/`for_lsp` + le test associé
   (`hir_passes/pipeline.rs`). Aucune passe ne le lit (grep : écritures seules).

→ **IR identique** : tous les `compile_pass`/`compile_fail` inchangés.

---

## Étape 2 — Drop refcount unifié — A3  (🔴, mais IR bit-à-bit identique)

Créer `hir_codegen/alloc/refcount_release.rs` :
```rust
pub(in crate::hir_codegen) enum DropAction { SharedFreeOnly, DtorThenSharedFree(TypeId) }
pub(in crate::hir_codegen) fn emit_refcount_release(
    cg, ptr: PointerValue, drop: DropAction) -> Result<(), CodegenError>
```
Motif **unique** (extrait tel quel de `refcount.rs:67-124`) : `REFCOUNT_DECREMENT` →
`icmp eq i32 %rc, 1` → `br drop/end` → `match drop { SharedFreeOnly ⇒ {}, DtorThenSharedFree(c) ⇒ dtor si présent }` → `SHARED_FREE` → `br end`. Réutilise `current_function()` (Étape 1)
et les labels `LL_REFCOUNT_*` existants.
- `alloc/refcount.rs::emit_dec_with_drop` ⇒ délègue (`class_id.map_or(SharedFreeOnly, DtorThenSharedFree)`).
- `alloc/array_free.rs::emit_refcount_dec_slot` ⇒ délègue (`SharedFreeOnly`).

→ Refactor pur. **Test IR `--emit=llvm`** sur un noyau `Shared<T>` qui drop + un `T[]`
qui free : IR identique avant/après.

---

## Étape 3 — Sous-système `ScopeUnwind` — A1·A2·B3·E5  (🔴 seul vrai changement)

Nouveau dossier `hir_codegen/ctx/unwind/` (chaque fichier < 450 l, mono-responsabilité) :
```
mod.rs        façade run_exit(cg, ExitKind, Bound) + UnwindRank + UNWIND_REGISTRY
scoped.rs     «trait» ScopedUnwind { order(); pending_depth(&ScopeStacks); emit_above(cg, floor) }
finally.rs    impl Finally      (rank 1) ← ex emit_finallies_above_depth
defers.rs     impl Defers       (rank 2) ← ex flush_pending_defers*
mutex.rs      impl MutexUnlocks (rank 3) ← ex emit_cleanups_above_depth
ffi_strings.rs impl FfiStrings  (rank 4) ← emit_string_free (partagé, Étape 1)
arena.rs      impl Arena        (rank 5) ← reset | reset_to_mark
```
`run_exit` itère `UNWIND_REGISTRY: &[&dyn ScopedUnwind]` (trié rank 1→5) — **ordre canonique
défini UNE fois** : finally → defers → mutex → ffi → arena. Garde idempotente
`current_block_is_terminated()` en entrée + après chaque ressource (un finally/defer qui sort
abruptement supplante le transfert). Terminateur final selon `ExitKind` :
- `Function(ExitReason)` → réutilise l'enum de `exit.rs` + `zero_for_promoted_return`.
- `Loop(BasicBlock)` → `build_unconditional_branch(target)`.

`Bound ∈ { All (floor=0), AboveSnapshot(LoopUnwindSnapshot) }`. Renommer le snapshot déjà
porté par `LoopContext` (`cleanup_depth`/`defer_depth`/`ffi_string_depth`/`finally_depth`/
`arena_mark`) en `LoopUnwindSnapshot` (regroupement nommé, zéro donnée nouvelle).

Précédent de registre à trait-objects : `hir_builder/pipeline/checks_run.rs`
(`Vec<Box<dyn HirCheck>>`) — même squelette idiomatique.

**Migration des 3 (→1) chemins de sortie** :
- `exit.rs` (return/tail) ⇒ `run_exit(Function(reason), All)`.
- `ctx/cleanup/unwind_chain.rs` (throw) ⇒ `run_exit(Function(reason), All)` (dispatch try-scope
  inchangé en amont).
- `stmt/break_continue.rs` ⇒ **fusionner** `lower_break`/`lower_continue` en
  `lower_loop_exit(cg, LoopExitKind)` (message + bloc cible), corps = `run_exit(Loop(target),
  AboveSnapshot(snap))` + branch. **(B3)**
- Supprimer `cleanup_chain.rs` (contenu réparti dans `unwind/*`).

**⚠ Seul changement de comportement** : break/continue passent de (ffi→mutex) à (mutex→ffi).
C'est exactement la correction d'A1. → IR des autres chemins inchangée.

**Fixture + test IR (fige A1)** : `tests/samples/compile_pass/exceptions/unwind_order_break.axle`
exerçant `synchronized(m){ let s = <ffiString>; if c { break; } }`, plus un test
`--emit=llvm` dans `integration.rs` asserttant l'ordre `mutex-unlock` **avant** `STRING_FREE`.

---

## Étape 4 — Invariants & symétrie — D1·D2  (refactor pur, ordre préservé)

1. **D1 — arêtes `requires` manquantes.** Dans `hir_builder/pipeline/checks_run.rs`, ajouter
   `impl HirCheck for ExceptionCheck { fn requires() { &[CheckId::DropInsertion] } }` (+ toute
   arête doc-promise non encodée : `Flow`/`ReturnType` si dépendances réelles). `assert_topological`
   (déjà présent, `#[cfg(debug_assertions)]`) protège alors **tous** les invariants documentés.
   Coût ≈ 1 ligne/arête, garantie machine au lieu de prose.
2. **D2 — `AnalysisRegistry` symétrique.** Nouveau `hir_analyses/registry.rs` : trait
   `HirAnalysis { id(); run(&mut HirProgram); marks(&mut AnalysesRun); requires() }`, un `registry()`
   ordonné, et `run_all()` = boucle `a.run(p); a.marks(&mut p.analyses_run)`. Les **17** analyses
   (`may_throw`…`subclass_closure`) deviennent des unit-structs `impl HirAnalysis`. Le bit
   `analyses_run.X` est posé **dans la boucle** → oubli structurellement impossible. `assert_analyses_ran()`
   reste le filet debug. Ordre d'exécution **identique** → IR identique.

---

## Étape 5 — Perf compile-time — C1  (IR identique)

**État** : le champ `BindingState.local_index` (`Vec<u32>`) **existe déjà** (`ctx/emit_state.rs`) ;
le reste à faire est de **brancher** la construction + le lookup O(1) ci-dessous.

Dans `BindingState` (`ctx/emit_state.rs`, à côté de `current_fn_id`), `local_index`
(réutilise le `DenseMap`/`Vec` déjà employé pour `locals`/`params`).
À l'entrée de `emit_body` (passe 3, quand `current_fn_id` est posé), `build_local_index(cg, f)` :
`for (pos, l) in f.locals.enumerate() { local_index.insert(l.id.0, pos) }` — O(L) une fois.
`current_local()` (`program_codegen.rs:261`) : remplacer `f.locals.iter().find(...)` (O(L), seul
appelant chaud connu `mem/index/gep.rs:120`) par `f.locals.get(*local_index.get(&id.0)?)` (O(1)).

**Conformité CONV-004** : on n'indexe que des **positions** (`LocalId→usize`), pas les *faits*
sémantiques ciblés par `check_no_state_mirror_in_emit_state.sh` (`known_nonneg`/`slot_class`/
`owns_ffi_string`/`static_buf_count`, lus directement sur `HirLocal`). À expliciter dans le
message de commit. Exécuter le watchdog après l'étape.

---

## Étape 6 — Edge ownership A5#2  (🔴 tranché en build)

Écrire une fixture-sonde `let a : T[] = param;` (alias non-`own` d'un paramètre tableau) et
observer le verdict du checker d'ownership (`hir_checks/ownership/flow/`, E0504 `own_from_borrow`) :
- **Rejetée** (`is_failed`) ⇒ couvert en amont : figer par `compile_fail/ownership/alias_param_array.axle`
  (en-tête `// EXPECT_ERROR: E0504`) et corriger seulement le doc.
- **Acceptée** ⇒ vrai double-free/use-after-free transfrontalier : supprimer le cleanup de l'alias
  de paramètre dans `drop_insertion/handle_stmt.rs` (les params ne sont jamais enregistrés —
  l'origine doit être traitée comme non-collapsible/non-ownée) et figer par `compile_pass/`.

---

## Nouveaux watchdogs CI (anti-régression) — `tools/check_*.sh`

À ajouter (et lister dans `.claude/docs/overview/pipeline.md` §"CI watchdog scripts" +
CONVENTIONS.md §11) :
- `check_single_unwind_chain.sh` : interdit tout appel direct à `emit_cleanups_above_depth` /
  `flush_pending_defers_above_depth` / `emit_owned_ffi_string_frees_above_depth` **hors**
  `ctx/unwind/` → force le passage par `run_exit` (verrou anti-A1/réapparition d'une 2ᵉ chaîne).
- `check_no_inline_current_function.sh` : interdit `get_insert_block().*get_parent` **hors**
  `ctx/llvm_helpers.rs` (verrou anti-régression B1).
- `check_refcount_release_single.sh` : interdit le motif `icmp eq …, 1` + `SHARED_FREE` **hors**
  `alloc/refcount_release.rs` (verrou anti-A3).
Réutiliser `tools/lib/test_boundary.sh` pour exclure les modules `#[cfg(test)]`.

---

## Fichiers clés touchés (récapitulatif)

| Zone | Fichiers |
|---|---|
| Unwind (É3) | `hir_codegen/ctx/unwind/{mod,scoped,finally,defers,mutex,ffi_strings,arena}.rs` (✦), `ctx/cleanup_chain.rs` (supprimé), `exit.rs`, `ctx/cleanup/unwind_chain.rs`, `stmt/break_continue.rs`, `ctx/emit_state.rs` (`LoopUnwindSnapshot`) |
| Refcount (É2) | `hir_codegen/alloc/refcount_release.rs` (✦), `alloc/refcount.rs`, `alloc/array_free.rs` |
| Helpers (É1) | `hir_codegen/ctx/llvm_helpers.rs`, `termination.rs`, `stmt/dispatcher.rs`, `error/msg/invariants.rs` (B2), + 6 sites bypass |
| Sema (É4) | `hir_builder/pipeline/checks_run.rs`, `hir_analyses/{mod,registry}.rs`, `hir_passes/pipeline.rs` (D3) |
| Perf (É5) | `hir_codegen/ctx/emit_state.rs`, `ctx/program_codegen.rs`, `functions/emit_body.rs` |
| Tests | `tests/samples/compile_pass/exceptions/unwind_order_break.axle` (✦), `crates/axle_cli/tests/integration.rs`, fixture A5#2 |
| Docs/CI | `.claude/docs/{sema/pipeline/overview,overview/pipeline}.md`, `tools/check_*.sh` (3 ✦), CONVENTIONS.md §11 |

---

## Vérification (à chaque étape)

```bash
cargo build --workspace
cargo test --workspace                      # 352 compile_pass verts, 127 compile_fail (codes stables)
cargo clippy --workspace -- -D warnings
cargo fmt --check
for s in tools/check_*.sh; do bash "$s"; done   # tous verts, + les 3 nouveaux
```
- **Refactors purs (É1, É2, É4, É5)** : prouver l'IR identique via `--emit=llvm` + substring
  (motif `full_init_ctor_skips_memset`) sur 3 noyaux : `Shared<T>` drop, `T[]` free,
  `synchronized`+`return`.
- **É3 (changement réel)** : `unwind_order_break.axle` + assertion d'ordre `mutex→ffi` dans l'IR.
- **É5 (CONV-004)** : `bash tools/check_no_state_mirror_in_emit_state.sh` doit rester vert.
- **É6** : écrire la fixture, observer `is_failed`, trancher doc-vs-correctif.
- Bench compile-time (C1) : `cargo run --release -p axle_bench -- bench tests/debug/intensive.axle`
  (baisse attendue, jamais de régression IR).

## Ordre & livrabilité
Étapes 0→6, du plus sûr au plus structurant. Chacune est indépendamment livrable/testable et
bénéficie des helpers de la précédente — on peut s'arrêter après n'importe laquelle.
