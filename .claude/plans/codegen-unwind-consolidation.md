# Consolidation `axle_codegen` — une seule chaîne d'unwind ordonnée

> **VIABLE** — les trois chemins de sortie de fonction ordonnent encore les
> ressources chacun de leur côté, et deux d'entre eux ne sont pas d'accord :
> `stmt/break_continue.rs` libère les chaînes FFI **avant** les unlocks de mutex,
> `exceptions/throw.rs` fait l'inverse. Rien dans l'arbre n'empêche l'étape 3.

## Contexte

Le but est de supprimer les **divergences silencieuses en zone mémoire** — la
classe de défaut qui survit aux linters et produit un double-free ou une fuite
des mois plus tard — et de transformer les invariants documentés en garanties
machine : un seul chemin de cleanup ordonné, un helper unique par ressource,
verrouillés par des watchdogs.

L'ordre de teardown est aujourd'hui ré-écrit à chaque site de sortie :

| Site | Ordre émis |
|---|---|
| `hir_codegen/exit.rs:85,92` (return/tail) | finally → … → ffi |
| `hir_codegen/exceptions/throw.rs:61,65` (throw) | finally → mutex |
| `hir_codegen/stmt/break_continue.rs:66,70,71` | finally → **ffi → mutex** |

`exceptions/post_call_check.rs:104,111` et `exceptions/unwind.rs:114` ouvrent
deux sites de plus. Aucun n'est faux isolément ; c'est leur désaccord qui est le
bug, et il n'existe pas de fichier où l'ordre canonique soit écrit une fois.

---

## Étape 1 — Helpers bas niveau, IR strictement identique

1. **`current_function()` — maison unique.** Le helper existe
   (`crates/3-codegen/axle_codegen/src/hir_codegen/termination.rs:32`) et plus
   aucun site ne réimplémente `get_insert_block().and_then(|b| b.get_parent())`.
   Reste à le **déplacer** vers `ctx/llvm_helpers.rs` (à côté de
   `opaque_ptr_type` / `undef_of` / `zero_of`), puis à poser
   `check_no_inline_current_function.sh` qui verrouille la maison unique.
2. **`emit_string_free(cg, ptr)`.** Le motif
   `RuntimeCall::new(cg, abi::symbol::STRING_FREE, Void).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)`
   est recopié sur **quatre** sites :
   `stmt/cleanup.rs:24` (`lower_string_free`),
   `ctx/cleanup_chain.rs:93` (`free_owned_ffi_slot`),
   `alloc/array_free.rs:223` (`emit_free_string_slot`),
   `stmt/drop_enum.rs:128`. Un helper unique, consommé par les quatre.
3. **Supprimer l'état mort `DiagnosticToggle`.** L'enum, le champ
   `PipelineConfig::diagnostics`, l'écriture de `for_lsp` et le test associé
   (`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs:232,245,263,326,443`)
   n'ont **aucun lecteur** — seulement des écritures.

→ **IR identique** : tous les `compile_pass` / `compile_fail` inchangés.

---

## Étape 2 — Sous-système `ScopeUnwind` (le seul vrai changement)

Nouveau dossier `hir_codegen/ctx/unwind/` (chaque fichier < 450 l,
mono-responsabilité) :

```
mod.rs        façade run_exit(cg, ExitKind, Bound) + UnwindRank + UNWIND_REGISTRY
scoped.rs     trait ScopedUnwind { order(); pending_depth(&ScopeStacks); emit_above(cg, floor) }
finally.rs    impl Finally      (rang 1) ← ex emit_finallies_above_depth
defers.rs     impl Defers       (rang 2)
mutex.rs      impl MutexUnlocks (rang 3) ← ex emit_cleanups_above_depth
ffi_strings.rs impl FfiStrings  (rang 4) ← emit_string_free (partagé, Étape 1)
arena.rs      impl Arena        (rang 5) ← reset | reset_to_mark
```

`run_exit` itère `UNWIND_REGISTRY: &[&dyn ScopedUnwind]` (trié rang 1→5) —
**l'ordre canonique défini UNE fois** : finally → defers → mutex → ffi → arena.
Garde idempotente `current_block_is_terminated()` en entrée et après chaque
ressource (un finally / defer qui sort abruptement supplante le transfert).
Terminateur final selon `ExitKind` :

- `Function(ExitReason)` → réutilise l'enum de `exit.rs` + `zero_for_promoted_return`.
- `Loop(BasicBlock)` → `build_unconditional_branch(target)`.

`Bound ∈ { All (floor=0), AboveSnapshot(LoopUnwindSnapshot) }`. Renommer le
snapshot déjà porté par `LoopContext`
(`cleanup_depth` / `defer_depth` / `ffi_string_depth` / `finally_depth` /
`arena_mark`, `ctx/emit_state.rs`) en `LoopUnwindSnapshot` — regroupement nommé,
zéro donnée nouvelle.

Précédent de registre à trait-objects :
`crates/2-sema/axle_sema/src/hir_builder/pipeline/checks_schedule.rs` — même
squelette (une table de lignes typées, le moteur les exécute dans l'ordre).

**Migration des chemins de sortie** :
- `exit.rs` (return/tail) ⇒ `run_exit(Function(reason), All)`.
- `ctx/cleanup/unwind_chain.rs` + `exceptions/throw.rs` (throw) ⇒
  `run_exit(Function(reason), All)` (dispatch try-scope inchangé en amont).
- `exceptions/post_call_check.rs`, `exceptions/unwind.rs` ⇒ `run_exit(…, AboveSnapshot(scope))`.
- `stmt/break_continue.rs` ⇒ **fusionner** `lower_break` / `lower_continue` en
  `lower_loop_exit(cg, LoopExitKind)` (message + bloc cible), corps =
  `run_exit(Loop(target), AboveSnapshot(snap))`.
- Supprimer `ctx/cleanup_chain.rs` (contenu réparti dans `unwind/*`).

**⚠ Seul changement de comportement** : break/continue passent de (ffi → mutex)
à (mutex → ffi), l'ordre que throw et return tiennent déjà.

**Fixture + test IR** :
`tests/samples/compile_pass/exceptions/unwind_order_break.axle` exerçant
`synchronized(m) { let s = <ffiString>; if c { break; } }`, plus un test
`--emit=llvm` sous `crates/6-tools/axle_cli/tests/integration/` asserttant
l'ordre `mutex-unlock` **avant** `STRING_FREE`. Modèle exact du motif
(lecture d'IR brute + `assert!(ir.contains(...))`) :
`crates/6-tools/axle_cli/tests/integration/bool_store_width_ir.rs`.

---

## Étape 3 — Sonde ownership : alias non-`own` d'un paramètre tableau

Écrire une fixture-sonde `let a : T[] = param;` et observer le verdict du
checker d'ownership (`crates/2-sema/axle_sema/src/hir_checks/ownership/flow/`,
E0504) :

- **Rejetée** ⇒ couvert en amont : figer par
  `tests/samples/compile_fail/ownership/alias_param_array.axle`
  (en-tête `// EXPECT_ERROR: E0504`, à côté de `own_from_borrow.axle` et
  `edge_own_arg_from_borrowed.axle` qui verrouillent les cas voisins).
- **Acceptée** ⇒ double-free / use-after-free transfrontalier : supprimer le
  cleanup de l'alias de paramètre dans `hir_passes/drop_insertion/` (les params
  ne sont jamais enregistrés — l'origine doit être traitée comme
  non-collapsible / non-ownée) et figer par un `compile_pass/`.

---

## Nouveaux watchdogs — `tools/watchdogs/check_*.sh`

Chaque gate arrive avec sa fixture de rejet **et** sa fixture d'acceptation sous
`tools/watchdogs/fixtures/<gate>/`, câblées dans
`tools/watchdogs/test_watchdogs.sh` ; le motif est écrit contre la forme
**formatée** de ce qu'il interdit (une chaîne longue que rustfmt éclate sur
trois lignes échappe à un grep mono-ligne). Lister dans CONVENTIONS.md §11.

- `check_single_unwind_chain.sh` : interdit tout appel direct à
  `emit_cleanups_above_depth` / `flush_pending_defers_above_depth` /
  `emit_owned_ffi_string_frees_above_depth` / `emit_finallies_above_depth`
  **hors** `ctx/unwind/` → force le passage par `run_exit`.
- `check_no_inline_current_function.sh` : interdit
  `get_insert_block().*get_parent` **hors** `ctx/llvm_helpers.rs`.
- `check_refcount_release_single.sh` : interdit le motif
  `icmp eq …, 1` + `SHARED_FREE` **hors**
  `alloc/refcount/mod.rs::emit_refcount_dec_with_drop`, qui est aujourd'hui le
  producteur unique du diamant last-drop (`alloc/array_free.rs:94` y délègue).

Réutiliser `tools/watchdogs/lib/test_boundary.sh` pour exclure les modules
`#[cfg(test)]`.

---

## Fichiers clés

| Zone | Fichiers |
|---|---|
| Unwind (É2) | `hir_codegen/ctx/unwind/{mod,scoped,finally,defers,mutex,ffi_strings,arena}.rs` (✦), `ctx/cleanup_chain.rs` (supprimé), `exit.rs`, `ctx/cleanup/unwind_chain.rs`, `exceptions/{throw,post_call_check,unwind}.rs`, `stmt/break_continue.rs`, `ctx/emit_state.rs` (`LoopUnwindSnapshot`) |
| Helpers (É1) | `hir_codegen/ctx/llvm_helpers.rs`, `termination.rs`, `stmt/{cleanup,drop_enum}.rs`, `alloc/array_free.rs`, `ctx/cleanup_chain.rs` |
| Sema (É1.3) | `crates/2-sema/axle_sema/src/hir_passes/pipeline.rs` |
| Tests | `tests/samples/compile_pass/exceptions/unwind_order_break.axle` (✦), `crates/6-tools/axle_cli/tests/integration/` (✦), fixture ownership (É3) |
| CI | `tools/watchdogs/check_*.sh` (3 ✦) + fixtures + `test_watchdogs.sh`, CONVENTIONS.md §11 |

---

## Vérification (à chaque étape)

```bash
cargo build --workspace
cargo build -p axle_stdlib -p axle_runtime
cargo test --workspace
cargo test -p axle_cli --test integration
cargo clippy --workspace -- -D warnings
cargo fmt --check
for s in tools/watchdogs/check_*.sh; do bash "$s"; done
bash tools/watchdogs/test_watchdogs.sh
```

- **Refactor pur (É1)** : prouver l'IR identique via `--emit=llvm` + substring
  sur `synchronized` + `return` et sur un `String` local possédé.
- **É2 (changement réel)** : `unwind_order_break.axle` + assertion d'ordre
  `mutex → ffi` dans l'IR. Le test doit être rouge sans le fix.
- **É3** : écrire la fixture, observer le verdict, trancher doc-vs-correctif.

## Ordre & livrabilité

Étapes 1 → 3, du plus sûr au plus structurant. Chacune est indépendamment
livrable / testable ; on peut s'arrêter après n'importe laquelle.
