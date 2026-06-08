# Consolidation `axle_runtime` / `axle_stdlib` (reliquat)

> **Contrainte cadre** : aucune feature langage nouvelle ; consolidation pure.
> **Invariant dur** : `tests/samples/compile_pass/**` verts (même `EXPECTED_EXIT`),
> `compile_fail/**` rouges (même code), `cargo test --workspace` vert à chaque
> étape ; aucune régression mémoire/pointeur.

## Déjà landé (pour mémoire, ne pas refaire)

- **E0** — renommage ABI runtime : `axle_thread_spawn` / `axle_thread_await` /
  `axle_spawn_args_alloc` / `axle_spawn_args_free` ; `thread::live_task_count`
  (ex-`outstanding`). (`axle_common::abi::symbol`, `axle_runtime/src/thread.rs`)
- **E1** — `exception_class_name` hissé dans `axle_common::lang::exception_name` ;
  `axle_runtime` / `axle_stdlib` ne dépendent plus d'`axle_hir` pour ces chaînes.
- **E7** — `axle/ffi/libc/{mem,fs,cstr,…}.axle` (bindings + constantes) en place.
- **E8** — `StringBuilder` pur Axle (`axle/text/text.axle`), `Vec<i8>`-like interne.
- **E9/E10 (partiel)** — IO migré en Axle (`axle/io/io.axle` : `File`, flux,
  buffers, `Scanner`) ; natifs `native/io/{file,streams,buffered,scanner}.rs`
  supprimés. **Reste `native/io/path.rs`** (cf. ci-dessous).
- **§7.1** — `absExactI32` → `absCheckedI32` (+ `absCheckedI64`) ; façade `Math`
  et boxing `I32/I64/F64/Bool` délèguent, sans champ `handle` vestigial ;
  dédup libm (`numeric/math.axle` utilise `std::ffi::libm`, plus de `__libm_*`) ;
  `invalid_handle_for` en exemplaire unique (`native/handles.rs`).

---

## Reliquat

### E3 — Façades `System` / `Random` : déléguer au lieu de re-déclarer (§2.2)

`axle/system/system.axle` et `axle/numeric/random.axle` exposent les bonnes
fns libres **mais** la classe statique re-déclare des `native fn` indépendantes
pointant vers le même symbole FFI (deux contrats pour une implémentation).
Aligner sur la forme `Math` / `Console` : la classe **délègue** à la fn libre
homonyme du même fichier, jamais de `native fn` dans la façade. (Le champ
`handle` vestigial est déjà retiré sur ces deux classes.)

### E5 — Chemins d'import courts (alias, zéro churn ABI) (§2.6)

Le mangling ne dépend que du **stem** (nom de fichier) → on peut exposer des
chemins courts sans déplacer aucun fichier ni changer un symbole. Déclarer les
alias (`prelude.toml` et/ou `axle_sema::hir_builder::tables::module_aliases`) :

| Actuel | Alias court |
|---|---|
| `std::numeric::math` | `std::math` |
| `std::numeric::random` | `std::random` |
| `std::system::process` | `std::process` |
| `std::system::{env,sysinfo,cli,log}` | `std::env` / `std::sysinfo` / … |
| `std::text::regex` | `std::regex` |
| `std::text::boxing` | `std::boxing` |
| `std::core::util` | `std::util` |
| `std::io::path` | `std::path` |

Garder les dossiers thématiques sur disque ; n'exposer que l'alias. Anciens
chemins toujours valides. `assert_zero_symbol_change` : aucun mangling ne bouge.

### E9/E10 (fin) — `Path` en Axle, ou justifier qu'il reste natif

Dernier `native/io/path.rs` restant. Deux options :
- **migrer** `Path` en Axle sur `ffi/libc/fs` (factories + méthodes chaînables
  immuables, mêmes énumérations d'errno que `File`) → supprimer `native/io/`
  entièrement ;
- **ou** acter qu'il reste natif (il n'a que des `native fn`, donc reste une
  classe handle correcte) et documenter ce choix.

### E11 — Watchdogs + resserrement de l'allowlist

- `tools/check_file_lengths.sh` : remplacer le joker `crates/axle_stdlib/native/`
  par des entrées individuelles justifiées (puis les retirer à mesure).
- Créer (mécanisation des décisions ci-dessus) :
  - `check_facade_delegates.sh` — interdit un `native fn` dans une classe
    `[builtin_classes]` quand une fn libre homonyme existe (verrouille E3).
  - `check_single_libc_binding.sh` — interdit un `@link_name` dupliquant un
    binding déjà déclaré dans `ffi/libc/*`.
  - `check_no_vestigial_handle.sh` — signale un champ `handle : i64` sur une
    classe sans constructeur ni méthode d'instance.

### Optionnels (dédup / lisibilité — P1/P3, sans impact ABI)

- **E2** — extraire un `native/diagnostics.rs` (messages user-facing) ;
  `errors.rs` ne garde que `AxleError`/`AxleResult`. La dédup elle-même est
  faite (un seul `invalid_handle_for`) ; ne reste que la séparation de module.
- **E4** — helpers `handles.rs` : `HandleOps<T>` (fixe `T` une fois sur les
  ~105 sites `with::<File,…>`) et `runtime::Registry<V>` (factorise `TASKS` +
  les tables process-globales id→valeur). `register_locked` / `with_or_raise`
  existent déjà.
- **E6** — simplifications syntaxiques natives (`let-else`, expression-tail) ;
  valider par `cargo clippy --workspace -- -D warnings`.

---

## Garde-fous (à chaque étape)

`cargo build/test --workspace` + `clippy -D warnings` + `fmt --check` verts ;
`compile_pass/**` même `EXPECTED_EXIT`, `compile_fail/**` même code ; le runtime
reste strictement OS/primitives (la migration déplace la logique *hors* du natif
*vers* l'Axle, jamais vers le runtime) ; CONV-001 (« sema décide, codegen
transcrit ») pour toute opti ouverte par la migration.
