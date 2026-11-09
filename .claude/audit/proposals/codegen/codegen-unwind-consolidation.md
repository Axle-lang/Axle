# Consolidation `axle_codegen` — reliquat de la chaîne d'unwind

> **VIABLE, réduit** — l'ordre de teardown est une donnée que `return` et `throw`
> partagent (`hir_codegen/ctx/cleanup/steps.rs`, la table `STEPS`), et
> `stmt/break_continue.rs` (`unwind_to_loop_edge`) émet les mêmes étapes dans le
> même ordre. Restent un helper de libération de chaîne FFI recopié, un état mort
> côté sema, la sonde ownership de l'alias d'un paramètre tableau, et le garde
> mécanique qui empêcherait la boucle de dériver de la liste.

## Contexte

Le but est de supprimer les **divergences silencieuses en zone mémoire** — la
classe de défaut qui survit aux linters et produit un double-free ou une fuite
des mois plus tard — et de transformer les invariants documentés en garanties
machine : un seul chemin de cleanup ordonné, un helper unique par ressource,
verrouillés par des watchdogs.

La liste ordonnée existe pour les sorties de **fonction**. La sortie de **boucle**
ne la consomme pas : ses planchers sont ceux de la boucle et elle doit d'abord
ses `finally`, puis elle appelle à la main les mêmes émetteurs. Le commentaire de
`steps.rs` demande qu'une étape ajoutée à la liste le soit aussi dans
`unwind_to_loop_edge` à la même position — une obligation que rien ne vérifie.

---

## Étape 1 — Helpers bas niveau, IR strictement identique

1. **`emit_string_free(cg, ptr)`.** Le motif
   `RuntimeCall::new(cg, symbol::STRING_FREE).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)`
   est recopié sur plusieurs sites :
   `stmt/cleanup.rs` (`lower_string_free`),
   `ctx/cleanup_chain.rs` (`free_owned_ffi_slot`),
   `alloc/array_free.rs` (`emit_free_string_slot`),
   `stmt/drop_enum.rs`, `concurrency/discard.rs`. Un helper unique, consommé par
   tous.
2. **Supprimer l'état mort `DiagnosticToggle`.** L'enum, le champ
   `PipelineConfig::diagnostics`, l'écriture de `for_lsp` et le test associé
   (`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs`) n'ont **aucun
   lecteur** — seulement des écritures.

→ **IR identique** : tous les `compile_pass` / `compile_fail` inchangés.

---

## Étape 2 — La boucle consomme la liste

`unwind_to_loop_edge` émet `emit_finallies_above_depth`,
`emit_cleanups_above_depth`, `emit_owned_ffi_string_frees_above_depth`,
`emit_caught_exception_frees_above_depth` puis `emit_arena_scope_exit` avec les
planchers du `LoopContext`. Faire prendre à `steps::emit` des planchers
(`Bound ∈ { All, AboveSnapshot(LoopUnwindSnapshot) }`, le snapshot étant déjà
porté par `LoopContext` : `cleanup_depth` / `ffi_string_depth` /
`caught_exception_depth` / `arena_mark`) pour que les trois sorties lisent la même
table et qu'une étape ajoutée ne puisse pas être oubliée côté boucle.

**Fixture + test IR** : `synchronized(m) { let s = <ffiString>; if c { break; } }`
et un test `--emit=llvm` sous `crates/6-tools/axle_cli/tests/integration/`
assertant l'ordre `mutex-unlock` puis `STRING_FREE`, calqué sur
`bool_store_width_ir.rs`. Il doit être rouge quand `unwind_to_loop_edge`
réordonne ses appels.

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
  `emit_cleanups_above_depth` / `emit_owned_ffi_string_frees_above_depth` /
  `emit_finallies_above_depth` **hors** du module qui porte la liste (après
  l'étape 2) → force le passage par elle.
- `check_refcount_release_single.sh` : interdit le motif
  `icmp eq …, 1` + `SHARED_FREE` **hors**
  `alloc/refcount/dec.rs::emit_refcount_dec_with_drop`, qui est aujourd'hui le
  producteur du diamant last-drop (`alloc/array_free.rs` y délègue).

Réutiliser `tools/watchdogs/lib/test_boundary.sh` pour exclure les modules
`#[cfg(test)]`.

---

## Fichiers clés

| Zone | Fichiers |
|---|---|
| Liste (É2) | `hir_codegen/ctx/cleanup/steps.rs`, `stmt/break_continue.rs`, `ctx/emit_state.rs` (`LoopContext`), `ctx/scope_stacks.rs` |
| Helpers (É1) | `hir_codegen/stmt/{cleanup,drop_enum}.rs`, `alloc/array_free.rs`, `ctx/cleanup_chain.rs`, `concurrency/discard.rs` |
| Sema (É1.2) | `crates/2-sema/axle_sema/src/hir_passes/pipeline.rs` |
| Tests | `crates/6-tools/axle_cli/tests/integration/` (✦), fixture ownership (É3) |
| CI | `tools/watchdogs/check_*.sh` (2 ✦) + fixtures + `test_watchdogs.sh`, CONVENTIONS.md §11 |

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
- **É2** : le test d'ordre `mutex → ffi` dans l'IR de la sortie de boucle doit
  être rouge quand l'ordre des appels change.
- **É3** : écrire la fixture, observer le verdict, trancher doc-vs-correctif.

## Ordre & livrabilité

Étapes 1 → 3, du plus sûr au plus structurant. Chacune est indépendamment
livrable / testable ; on peut s'arrêter après n'importe laquelle.
