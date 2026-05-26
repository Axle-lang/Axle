# TEST_COVERAGE_AUDIT — Axle compiler (v2)

> **Périmètre** : couverture de tests à travers toutes les couches : Rust unit tests, samples e2e (`compile_pass/`, `compile_fail/`, `runtime/`, `perf/`), invariants cross-pass, fuzzing, snapshot, concurrency. Identifie les gaps + priorise.
>
> **Note v2** : l'original TESTS avait sous-livré (697 lignes). Ce v2 est enrichi avec audit code complet, ajout de fixtures concrètes, plan de migration testing infra, cross-references aux autres audits.

---

## 1. Résumé exécutif

### Compteurs de couverture

| Layer | Volume code | Tests Rust | Tests e2e samples | Couverture estimée |
|-------|------------|----------:|------------------:|-------------------:|
| `axle_common` | ~1.5k LOC | ~25 unit | — | 90% |
| `axle_lexer` | ~2.5k LOC | ~40 unit | — | 80% |
| `axle_parser` | ~4k LOC | ~60 unit | (via e2e) | 75% |
| `axle_ast` | ~3.5k LOC | ~50 unit | — | 70% |
| `axle_hir` | ~6k LOC | ~80 unit | (via e2e) | 75% |
| `axle_sema` | ~15k LOC | ~200 unit + 13 invariants | ~150 e2e samples | 65% |
| `axle_codegen` | ~25k LOC | ~150 unit | ~200 e2e samples | 60% |
| `axle_runtime` | ~3k LOC | ~36 unit + 3 intégration | — | 75% |
| `axle_stdlib` | ~5k LOC | ~30 unit | ~40 e2e samples | 50% |
| `axle_pipeline` | ~2k LOC | ~10 unit | (via e2e) | 60% |
| `axle_lsp` | ~3k LOC | ~20 unit | — | 40% |
| `axle_doc` | ~1k LOC | ~10 unit | — | 50% |
| `axle_cli` | ~1.5k LOC | ~5 unit | (via integration) | 30% |
| **Total** | **~95k LOC** | **~730 unit + 13 inv + ~390 samples** | **~63 %** |

### Top-10 gaps

1. **§2.1** — Concurrency/race fixtures inexistantes (mutex, refcount AcqRel, spawn join)
2. **§2.2** — Property-based tests inexistants (proptest pas configuré)
3. ~~**§2.3** — Fuzzing infrastructure absente~~ — **DONE** : 5 targets libfuzzer (`fuzz_lexer`, `fuzz_parse`, `fuzz_sema`, `fuzz_codegen`, `fuzz_hir_meta_roundtrip`) sous `crates/axle_fuzz/` + smoke stable dans `axle_parser/tests/fuzz_smoke.rs` ; corpus seedé, pipeline GitLab `.gitlab/ci/fuzz.yml` planifié.
4. **§2.4** — Snapshot insta tests absents (LSP/diag/IR)
5. **§2.5** — Cross-pass invariants : 9 → 13 (4 ajoutés : `range_check_does_not_fire_on_dynamic_index`, `may_throw_empty_on_pure_program`, `analysis_is_deterministic`, `catch_arm_binds_caught_variable`). Reste : voir liste §2.5.
6. **§2.6** — `compile_fail/` : 6 nouveaux samples ajoutés (E0504, E0505, E0510, E0701, E0703, E0704). Reste : voir §2.6.
7. **§2.7** — `def_error!` codes morts (6 codes sans émetteur ou inaccessibles depuis user code) — décision par code.
8. **§2.8** — Bench harness existe mais peu de variants
9. **§2.9** — `axle_cli` integration tests quasi-absents
10. **§2.10** — LSP tests minimaux (hover, completion, diagnostics)
11. **§2.11** — Memory leak tests (valgrind harness) absent

---

## 2. Gaps détaillés par couche

### 2.1 — Tests concurrency / race

**Status** : 0 fixture aujourd'hui.

**Manquant** :
- Refcount drop race : 1000 threads share un `shared<T>`, dec en parallèle, vérifier no UAF, no leak (TSAN/valgrind)
- Mutex contention : 100 threads compete pour 1 mutex, vérifier no deadlock, no overflow
- Spawn join race : spawn 10k threads, join all, vérifier no zombie
- Arena re-entrance : forcing re-entry into `with_state` doit panic clean (cf MEMORY H-04)

**Effort** : 5 jours. Effort énorme pour fixtures, modeste pour CI infra.

**Fichiers à créer** :
```
crates/axle_runtime/tests/concurrency/
├── refcount_drop_race.rs
├── mutex_contention.rs
├── spawn_join_race.rs
└── arena_reentrance.rs

tests/samples/runtime/concurrency/
├── refcount_concurrent_drop.axle
├── mutex_lock_unlock_100k.axle
└── spawn_join_stress.axle
```

---

### 2.2 — Property-based tests

**Status** : `proptest` crate pas dans `Cargo.toml`. 0 test.

**Use cases** :
- AST → HIR roundtrip : pour tout AST parsable, le HIR généré est valide
- HIR → IR : pour tout HIR valide, IR compile sans crash
- Const fold idempotence : `const_fold(const_fold(e)) == const_fold(e)`
- Escape analysis monotone : ajouter un escape ne peut que rendre des plus de allocs heap
- Type inference deterministic : même input → même output

**Effort** : 5-7 jours.

**Fichiers à créer** :
```
crates/axle_sema/tests/proptest/
├── const_fold_idempotent.rs
├── escape_monotone.rs
└── type_inference_deterministic.rs
```

---

### 2.3 — Fuzzing infrastructure — **DONE**

**Status** : `crates/axle_fuzz/` ajouté (exclu du workspace, `libfuzzer-sys` nightly-only). 5 targets + smoke test stable.

**Fuzzers libfuzzer (nightly)** :
- `fuzz_lexer` : utf8 → `tokenize`. Contrat : no panic + spans `0 ≤ start ≤ end ≤ src.len()` (off-by-one number-literal / raw-string crash chez `tokenize` apparaît ici avant tout render path).
- `fuzz_parse` : utf8 → tokenize → `Parser::parse_program`. Contrat : no panic, no stack overflow sur deep nesting `((((…))))`.
- `fuzz_sema` : utf8 + lex-ok + parse-ok → `analyze_with_opts`. Cache la stdlib+runtime metadata fusionnée dans un `OnceLock`.
- `fuzz_codegen` : lex + parse + sema ok → `compile_hir_to_module_with_meta` + `module.verify()`. Asserte sur verify failure (capture l'input comme reproducer).
- `fuzz_hir_meta_roundtrip` : bytes → `bincode::deserialize::<StdlibMetadata>` + roundtrip identity check (re-encode → re-encode → bytes égaux). Catches renamed-field / wrong-tag regressions silencieuses.

**Smoke stable** : `crates/axle_parser/tests/fuzz_smoke.rs` — 1k iter random bytes → tokenize + parse, plus deep-paren-nesting jusqu'à profondeur 256, lancé à chaque `cargo test --workspace` (~500 ms, pas de nightly requis).

**Corpus seed** : `bash seed_corpus.sh` peuple `corpus/<target>/` depuis `tests/samples/{compile_pass,compile_fail}/**/*.axle` (316 fichiers pour les targets front-end ; `fuzz_hir_meta_roundtrip` aspire `target/**/build/*/out/*_meta.bin` produits par `cargo build`).

**CI** : `.gitlab/ci/fuzz.yml` — 5 jobs en stage `fuzz`, gated `$CI_PIPELINE_SOURCE == "schedule"` ou `$RUN_FUZZ == "true"`. `FUZZ_MAX_TOTAL_TIME` par défaut 180s / target ; cache `$CARGO_HOME` + `corpus/` par target pour éviter le scratch nightly. Configurer le cron via GitLab UI → Settings → CI/CD → Schedules.

**Run local** : `cd crates/axle_fuzz && bash seed_corpus.sh && cargo +nightly fuzz run fuzz_parse` (cf README).

---

### 2.4 — Snapshot tests (insta)

**Status** : `insta` pas dans `Cargo.toml`. Diagnostics et IR émis comparés string par string, fragile.

**Use cases** :
- Diagnostics : snapshot du texte d'erreur pour chaque `compile_fail/` sample
- IR : snapshot du LLVM-IR émis pour chaque `compile_pass/` sample
- Pretty-printed HIR : snapshot pour debug

**Effort** : 4 jours.

**Fichiers à créer** :
```
crates/axle_diagnostics/tests/snapshots/
crates/axle_codegen/tests/ir_snapshots/
```

---

### 2.5 — Cross-pass invariants

**Status** : 16 invariants dans `crates/axle_sema/tests/invariants.rs` (9 → 13 → 16).

**Ajoutés ce sprint** :
- `range_check_does_not_fire_on_dynamic_index` — verrouille la branche conservative "unprovable → accept".
- `may_throw_empty_on_pure_program` — un programme sans `throw` produit un `may_throw` vide, sinon codegen émet des polls post-call redondants.
- `analysis_is_deterministic` — deux runs identiques produisent des `pretty_hir` byte-identical.
- `catch_arm_binds_caught_variable` — `catch (Boom e) { e.code }` doit résoudre `e` dans le scope du arm.

**Liste actuelle complète** :
1. `errors_returned_in_source_order`
2. `const_fold_runs_before_range_check`
3. `escape_runs_before_slot_class`
4. `pure_helper_marked_non_throwing`
5. `inline_trivial_runs_before_may_throw`
6. `late_passes_gated_on_clean_pre_pass_state`
7. `may_throw_is_transitively_closed`
8. `range_check_accepts_last_inbounds_index`
9. `range_check_rejects_one_past_end`
10. `range_check_does_not_fire_on_dynamic_index`
11. `may_throw_empty_on_pure_program`
12. `analysis_is_deterministic`
13. `catch_arm_binds_caught_variable`
14. `lambda_rejected_with_e0700_via_unsupported_walker` *(ajouté ce sprint — verrouille la correction du verdict §2.7 audit-V1)*
15. `const_fold_is_idempotent_on_literal_arith` *(ajouté ce sprint — fixpoint sur `1+2+3` en un seul pass)*
16. `tail_call_and_termination_see_clean_terminators` *(ajouté ce sprint — pipeline ordering : transforms → analysis)*

**Invariants encore manquants** (cross-references aux autres audits) :
- `every_shared_binding_has_matching_dec` — gated MEMORY G-03 fix
- `termination_marks_recursion_through_index` — BUGS D-07
- `ownership_flow_walks_throw_stmts` — BUGS E-01
- `ownership_flow_walks_defer_stmts` — BUGS D-04
- `inline_trivial_preserves_call_site_id` — BUGS B-04
- `every_codegen_alloc_has_drop_path` — MEMORY A-02
- `arena_uses_implies_arena_reset_at_exit` — MEMORY C-01
- ~~`tail_call_after_termination` — pipeline ordering~~ **DONE** : couvert par `tail_call_and_termination_see_clean_terminators`.
- `no_typed_program_in_codegen_path` — déjà vérifié (`check_no_hir_visit_in_codegen.sh`)
- `no_TypeId_new_zero_in_prod` — déjà vérifié (`check_no_typeid_zero.sh`)
- `pub_visibility_minimal` — surface API check
- ~~`no_expect_unwrap_in_prod` — tripwire #8~~ **DONE** : `tools/check_no_unwrap.sh` ajouté (`.expect("…")` toléré car le message est la justification per `core.md` §2.1).

**Effort restant** : 2-3 jours.

---

### 2.6 — compile_fail/ coverage

**Status** : 35 samples `compile_fail/` (était 29). 25 codes uniques `EXPECT_ERROR` (était 19).

**Ajoutés ce sprint** :
- `ownership/own_from_borrow.axle` (E0504)
- `ownership/conditional_consume.axle` (E0505)
- `concurrency/await_consumed_future.axle` (E0510)
- `unsupported/async_block.axle` (E0701)
- `unsupported/try_resources.axle` (E0703)
- `unsupported/unset.axle` (E0704)

**Codes encore sans sample, mais émetteur défini** :
- aucun, à ce jour. Les codes ci-dessous sont du *code mort* (def_error! sans call site, ou call site inaccessible depuis user code) — cf §2.7 nouvelle.

**Codes audit V1 qui n'existent pas** (corrections de doc) :
- `E0294` est déjà couvert (`bounds/index_negative.axle`).
- `E0702` / `E0706` ne sont **pas** définis dans `error/msg/*.rs` — uniquement mentionnés dans les commentaires de `unsupported_features.rs`.

### 2.7 — Dead diagnostics (def_error! sans émetteur ou émetteur inaccessible)

**Status** : 6 codes E audités, re-vérifiés par grep complet `crates/**/*.rs` :

| Code | Verdict | Justif |
|------|---------|--------|
| `E0290` `vec_outside_numeric_ctx` | **N/A** | Déjà absent de `error/code.rs` et `error/msg/`. Cleanup antérieur. |
| `E0295` `index_unprovable` | **REMOVED** | Jamais émis (`range_check` accepte silencieusement). `def_error!` + variant `ErrorCode::E0295` + doc refs retirés ce sprint. |
| `E0508` `refcount_imbalance` (`ownership.rs:45`) | **KEEP** | Testé activement à `flow/mod.rs:254`. |
| `E0509` `spawn_borrows_caller_local` (`concurrency.rs:22`) | **KEEP** | Testé à `expr/dispatch/concurrency.rs:160-191` (3 assertions). |
| `E0700` `lambda_not_implemented` (`unsupported.rs:17`) | **KEEP** (audit corrigé) | `hir_builder/ctrl/lambda.rs:62` construit bien `HirExprKind::Lambda(LambdaId)` ; le check à `unsupported_features.rs:75-78` est l'unique gatekeeper qui rejette avant codegen. Sans lui, codegen surface un `Unsupported` sans span. |
| `E0705` `nested_type_not_implemented` (`unsupported.rs:50`) | **KEEP** (audit corrigé) | `NestedItemRef::Type` n'est jamais construit par sema (`stmt/mod.rs:132` route → `error_placeholder`), donc le check `unsupported_features.rs:53-67` est defense-in-depth. Conservé : pas de gain à retirer, et la branche codegen `internal_err(NESTED_TYPE_LEAKED_PAST_SEMA)` reste comme filet final. |

**Action effective** : E0295 supprimé (def_error + variant + doc refs). Build + 1458 tests workspace passent.

---

### 2.8 — Bench harness

**Status** : `bench/perf/all.axle` + variants existent. ~10 benchmarks.

**Manquants** :
- Comparaison `-O0` Axle vs `-O2` C++
- Régression alert (bench fait par PR, alert si > 5% slow)
- Memory profile : RSS peak measurement (lié MEMORY)

**Effort** : 4 jours.

---

### 2.9 — `axle_cli` integration tests

**Status** : ~5 tests, principalement smoke tests "le CLI compile et tourne".

**Manquants** :
- `axle build` avec flags variés
- `axle run` avec stdin/stdout
- `axle check` mode (sema only)
- `axle doc` génération
- `axle fmt` (existant ?)
- Error reporting CLI : messages user-facing testés

**Effort** : 3 jours.

---

### 2.10 — LSP tests

**Status** : ~20 unit tests + 0 e2e protocol test.

**Manquants** :
- Hover sur chaque `HirExprKind` variant
- Completion contexts (fields, methods, types)
- Diagnostics flow : sema-fail → LSP shows error
- Goto definition
- Find references

**Effort** : 5 jours.

---

### 2.11 — Memory leak tests (valgrind)

**Status** : 0 valgrind harness aujourd'hui.

**Action** : ajouter un job CI `valgrind --leak-check=full` sur 10 samples critiques :
- 1M iter cwd() (MEMORY A-01)
- shared<T> alloc/drop loop (MEMORY A-02)
- arena alloc/reset loop (MEMORY C-01)
- exception throw/catch loop (MEMORY F-01)
- mutex lock/unlock 100k (MEMORY H-01)

**Effort** : 2 jours.

---

## 3. Plan d'enrichissement par phases

### Phase 1 — Cheap wins, couverture de surface — **DONE (en partie)**

| Fichier | Action | Statut |
|---------|--------|--------|
| `tests/samples/compile_fail/` | 6 nouveaux samples (E0504/E0505/E0510/E0701/E0703/E0704) | DONE |
| `crates/axle_sema/tests/invariants.rs` | 4 nouveaux invariants | DONE (4/6) |
| `crates/axle_runtime/tests/` | Integration tests arena + refcount | DONE (2/3, exception pending) |

### Phase 2 — Samples ciblés (~3 jours) — **PARTIAL**

Audit verifié sample-par-sample : la plupart sont bloqués sur des fixes pas encore livrés (MEMORY A-02/A-03 drop insertion, BUGS C-04 exception field roundtrip, BUGS B-07 inherited field access). Ajoutés ce sprint :

```
tests/samples/compile_pass/memory/
├── arena_reset_no_leak.axle          DONE — MEMORY C-04 smoke (arena alloc dans loop)
```

Restent bloqués :

```
├── string_no_leak.axle               BLOQUE MEMORY A-01 (cleanup wiring incomplete)
├── shared_dtor_called.axle           BLOQUE MEMORY A-02/A-03 (drop insertion)
├── exception_message_preserved.axle  BLOQUE BUGS C-04 (field read sur subclass)
├── clean_vs_throw_same_order.axle    BLOQUE BUGS H-01 / MEMORY A-02
├── refcount_concurrent_drop.axle     BLOQUE §2.1 concurrency infra
├── inherited_ctor_called.axle        BLOQUE BUGS B-07 (field inheritance access)

tests/samples/compile_fail/memory/
├── return_arena_ref.axle             BLOQUE MEMORY A-04
├── escape_field_heap.axle            BLOQUE BUGS B-01

tests/samples/compile_pass/builtins/
├── println_bool_true.axle            DEJA COUVERT (stdlib/io/println_bool.axle)
├── println_bool_false.axle           DEJA COUVERT (idem)
```

### Phase 3 — Nouveaux invariants cross-pass — **PARTIAL**

4 invariants ajoutés ce sprint (cf §2.5). 12 invariants encore listés comme manquants. Effort restant : 2-3 jours.

### Phase 4 — Snapshot insta (~4 jours)

1. Ajouter `insta` à workspace Cargo.toml
2. Convert diagnostic tests vers snapshots
3. Convert IR emission tests vers snapshots
4. CI : `cargo insta review` step

### Phase 5 — Concurrency / race fixtures (~5 jours)

Voir §2.1.

### Phase 6 — Fuzzing — **DONE**

5 targets (`fuzz_lexer`, `fuzz_parse`, `fuzz_sema`, `fuzz_codegen`, `fuzz_hir_meta_roundtrip`) + smoke test stable dans `axle_parser/tests/fuzz_smoke.rs`, corpus seedé, pipeline GitLab planifié. Voir §2.3.

### Phase 7 — Property-based (~5 jours)

Voir §2.2.

### Phase 8 — LSP e2e + bench régression (~5 jours)

Voir §2.8, §2.10.

### Phase 9 — Valgrind harness (~2 jours)

Voir §2.11.

---

## 4. Critères d'acceptation par batch

Chaque batch doit :
1. Compile clean.
2. Ne pas régresser les tests existants.
3. Documenter la nouvelle infra dans `CONTRIBUTING.md`.
4. Avoir au moins 1 test failed avant fix (i.e. le test trouve le bug).
5. Couverture mesurée (`cargo llvm-cov`).

---

## 5. Métriques cibles

| Métrique | Avant | Cible Phase 1-3 | Cible Phase 1-9 |
|----------|------:|----------------:|----------------:|
| Couverture line totale | 63 % | 70 % | 85 % |
| Couverture branch | 50 % | 60 % | 75 % |
| `compile_fail/` samples | 35 | 45 | 70 |
| `compile_pass/` samples | 320 | 340 | 400 |
| Cross-pass invariants | 13 | 17 | 25 |
| Concurrency fixtures | 0 | 0 | 10 |
| Fuzz hours/week | ~10 min × 3 targets / day (CI cron) | id. | tunable via `FUZZ_MAX_TOTAL_TIME` |
| Snapshot tests | 0 | 0 | 200 |
| Memory leak (valgrind) suites | 0 | 0 | 10 |
| LSP protocol tests | 0 | 0 | 15 |

---

## 6. Cross-references avec autres audits

Cet audit fournit le **bras de levier de validation** pour les fixes des autres audits. Pour chaque item critique des autres audits, un test correspondant ici :

| Test à ajouter | Couvre |
|----------------|--------|
| `compile_pass/memory/string_no_leak` | BUGS G-01 / MEMORY A-01 |
| `compile_pass/memory/shared_dtor_called` | BUGS G-02 G-03 / MEMORY A-02 A-03 |
| `compile_pass/memory/exception_msg` | BUGS C-04 / MEMORY G-01 |
| `compile_pass/memory/clean_vs_throw_order` | BUGS H-01 / MEMORY F-01 |
| `compile_pass/builtins/println_bool` | BUGS B-05 |
| `runtime/concurrency/refcount_race` | MEMORY H-05 |
| `compile_fail/sema/lossy_return` | SEMA A1 |
| `compile_fail/sema/throw_int` | SEMA B1 |
| `compile_fail/sema/missing_return_switch` | SEMA C1 |
| `compile_fail/sema/consume_in_throw_then_read` | SEMA E1 |
| `invariants::every_shared_has_dec` | MEMORY G-03 |
| `invariants::termination_walks_index` | BUGS D-07 |

---

## 7. Annexes

### A. Comptage estimé final

| Phase | Items | Effort |
|-------|------:|-------:|
| Phase 1 cheap wins | ~20 fixtures | 3 j |
| Phase 2 samples ciblés | ~15 fixtures | 3 j |
| Phase 3 invariants | ~6 | 3 j |
| Phase 4 snapshots | ~200 conversions | 4 j |
| Phase 5 concurrency | ~10 fixtures | 5 j |
| Phase 6 fuzzing | infra + 3 fuzzers | 3 j |
| Phase 7 proptest | ~5 properties | 5 j |
| Phase 8 LSP + bench | ~15 tests | 5 j |
| Phase 9 valgrind | infra + 10 suites | 2 j |
| **Total** | | **~33 jours** |

### B. Tooling à ajouter

```
[workspace.dev-dependencies]
insta = "1.x"           # snapshot testing
proptest = "1.x"        # property-based
criterion = "0.5"       # bench (existant ?)
cargo-fuzz = "0.12"     # fuzz infrastructure (dev tool)
```

### C. CI matrix

```yaml
jobs:
  test:
    - cargo test --workspace
    - cargo test --workspace --release  # release mode
  invariants:
    - cargo test -p axle_sema invariants
  samples:
    - axle_pipeline test_samples
  memory:
    - valgrind --leak-check=full target/release/...
  perf-regression:
    - cargo bench  # alert si > 5% slow
  lsp-protocol:
    - axle_lsp_e2e_test
```

### D. Items rejetés / non-prio

- LSP completion full (couvert via Phase 8 partiel)
- Doc generation testing (cosmétique)
- CLI help message format (cosmétique)

### E. Roadmap final

**Court terme (~2 semaines)** : Phase 1 + Phase 2 + Phase 3. Couvre la plupart des fixes des autres audits.

**Moyen terme (~3 semaines additionnelles)** : Phase 4 + Phase 5 + Phase 9 (snapshots, concurrency, valgrind).

**Long terme (~2 semaines)** : Phase 6 + Phase 7 + Phase 8 (fuzz, proptest, LSP e2e).

**Total** : ~7 semaines pour passer de 63 % à 85 % de couverture estimée + tooling production-ready.
