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

> **Landé depuis (vérifié 2026-06-15) — ne pas refaire :**
> - **E3** (façades `System` / `Random` délèguent à la fn libre, plus de
>   `native fn` dans la classe, champ `handle` retiré) — fait, verrouillé par
>   `check_facade_delegates.sh`.
> - **E5** (chemins d'import courts `std::math` / `std::random` / `std::path`
>   …) — fait via `MODULE_PATH_ALIASES` (`axle_hir::stdlib_metadata`).
> - **E9/E10** (`Path` en Axle) — fait : `native/io/path.rs` supprimé,
>   `axle/io/path.axle` en place ; `native/io/` ne garde que l'async
>   (`async_io.rs`).
> - **E11** (watchdogs + allowlist) — fait : `check_facade_delegates.sh`,
>   `check_single_libc_binding.sh`, `check_no_vestigial_handle.sh` existent ;
>   le joker `crates/axle_stdlib/native/` de `check_file_lengths.sh` est
>   remplacé par des entrées individuelles.
>
> Ne reste que les optionnels ci-dessous (dédup / lisibilité, sans impact ABI).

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
