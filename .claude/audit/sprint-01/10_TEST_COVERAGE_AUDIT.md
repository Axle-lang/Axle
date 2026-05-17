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
| `axle_sema` | ~15k LOC | ~200 unit + 11 invariants | ~150 e2e samples | 65% |
| `axle_codegen` | ~25k LOC | ~150 unit | ~200 e2e samples | 60% |
| `axle_runtime` | ~3k LOC | ~50 unit | — | 75% |
| `axle_stdlib` | ~5k LOC | ~30 unit | ~40 e2e samples | 50% |
| `axle_pipeline` | ~2k LOC | ~10 unit | (via e2e) | 60% |
| `axle_lsp` | ~3k LOC | ~20 unit | — | 40% |
| `axle_doc` | ~1k LOC | ~10 unit | — | 50% |
| `axle_cli` | ~1.5k LOC | ~5 unit | (via integration) | 30% |
| **Total** | **~95k LOC** | **~730 unit + 11 inv + ~390 samples** | **~63 %** |

### Top-10 gaps

1. **§2.1** — Concurrency/race fixtures inexistantes (mutex, refcount AcqRel, spawn join)
2. **§2.2** — Property-based tests inexistants (proptest pas configuré)
3. **§2.3** — Fuzzing infrastructure absente
4. **§2.4** — Snapshot insta tests absents (LSP/diag/IR)
5. **§2.5** — Cross-pass invariants : seulement 11, beaucoup d'autres possibles
6. **§2.6** — `compile_fail/` couvre les codes E majeurs mais pas les S2 nouveaux (E1, E5 ownership)
7. **§2.7** — Bench harness existe mais peu de variants
8. **§2.8** — `axle_cli` integration tests quasi-absents
9. **§2.9** — LSP tests minimaux (hover, completion, diagnostics)
10. **§2.10** — Memory leak tests (valgrind harness) absent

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

### 2.3 — Fuzzing infrastructure

**Status** : 0 fuzzer aujourd'hui.

**Setup** :
```
mkdir crates/axle_parser/fuzz
cargo +nightly fuzz init
```

**Fuzzers à créer** :
- `fuzz_parse` : input = bytes random, expected = no crash (parse_or_error)
- `fuzz_sema` : input = AST random (via fuzzgen), expected = no panic (errors OK)
- `fuzz_codegen` : input = HIR valide, expected = no LLVM verifier error

**Effort** : 3 jours setup + ongoing.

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

**Status** : 11 invariants dans `crates/axle_sema/tests/invariants.rs`. Bon début.

**Liste actuelle** (lue dans le code) :
1. `const_fold_before_range_check`
2. `escape_before_slot_class`
3. `inline_trivial_before_may_throw`
4. `may_throw_transitive_closure`
5. `errors_sorted_by_span_then_code`
6. `range_check_boundaries`
7. `late_passes_gated`
8. `every_function_has_termination_flag`
9. `every_function_has_purity_flag`
... (3 autres)

**Invariants manquants** (cross-references aux autres audits) :
- `every_shared_binding_has_matching_dec` — gated MEMORY G-03 fix
- `termination_marks_recursion_through_index` — BUGS D-07
- `ownership_flow_walks_throw_stmts` — BUGS E-01
- `ownership_flow_walks_defer_stmts` — BUGS D-04
- `inline_trivial_preserves_call_site_id` — BUGS B-04
- `every_codegen_alloc_has_drop_path` — MEMORY A-02
- `arena_uses_implies_arena_reset_at_exit` — MEMORY C-01
- `tail_call_after_termination` — pipeline ordering
- `no_typed_program_in_codegen_path` — déjà vérifié
- `no_TypeId_new_zero_in_prod` — déjà vérifié
- `escape_analysis_idempotent` — proptest possible
- `pub_visibility_minimal` — surface API check
- `no_expect_unwrap_in_prod` — tripwire #8

**Effort** : 3-5 jours.

---

### 2.6 — compile_fail/ coverage

**Status** : ~70 samples `compile_fail/` actuels. Bon.

**Gaps trouvés** (codes E défini mais sans fixture) :

```
E0508 ownership consume in throw       ← BUGS E-01, SEMA E1
E0509 spawn(&local)                     ← SEMA E11 (réservé, jamais émis)
E0510 cycle in monomorph                ← SEMA A2
E0294 generic bounds                    ← SEMA F1
E0700 lossy return                      ← SEMA A1
E0701 nullable narrowing                ← SEMA A7
E0702 import call                        ← SEMA J1 (dead)
E0703 catch non-throwable                ← SEMA B2
E0704 catch unreachable                  ← SEMA B3
E0705 throw non-class                    ← SEMA B1
E0706 top-level global from fn           ← SEMA J2 (dead)
```

**Action** : créer 8-10 nouveaux samples `compile_fail/`. ~1 jour.

---

### 2.7 — Bench harness

**Status** : `bench/perf/all.axle` + variants existent. ~10 benchmarks.

**Manquants** :
- Comparaison avec C++ équivalent (matmul C++ vs Axle)
- Comparaison `-O0` Axle vs `-O2` C++
- Régression alert (bench fait par PR, alert si > 5% slow)
- Memory profile : RSS peak measurement (lié MEMORY)

**Effort** : 4 jours.

---

### 2.8 — `axle_cli` integration tests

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

### 2.9 — LSP tests

**Status** : ~20 unit tests + 0 e2e protocol test.

**Manquants** :
- Hover sur chaque `HirExprKind` variant
- Completion contexts (fields, methods, types)
- Diagnostics flow : sema-fail → LSP shows error
- Goto definition
- Find references

**Effort** : 5 jours.

---

### 2.10 — Memory leak tests (valgrind)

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

### Phase 1 — Cheap wins, couverture de surface (~3 jours)

| Fichier | Action | Effort |
|---------|--------|--------|
| `tests/samples/compile_fail/` | Ajouter 8-10 nouveaux samples (cf §2.6) | 1 j |
| `crates/axle_sema/tests/invariants.rs` | Ajouter 6 nouveaux invariants triviaux | 1 j |
| `crates/axle_runtime/tests/` | Ajouter unit tests (arena, refcount, exception) | 1 j |

### Phase 2 — Samples ciblés (~3 jours)

Pour chaque fix de BUGS / MEMORY top-10, ajouter le sample correspondant :

```
tests/samples/compile_pass/memory/
├── string_no_leak.axle              (BUGS G-01)
├── shared_dtor_called.axle           (BUGS G-02/G-03)
├── arena_reset_no_leak.axle          (MEMORY C-04)
├── exception_message_preserved.axle  (BUGS C-04)
├── clean_vs_throw_same_order.axle    (BUGS H-01)
├── refcount_concurrent_drop.axle     (MEMORY H-05)
├── inherited_ctor_called.axle        (BUGS B-07)

tests/samples/compile_fail/memory/
├── return_arena_ref.axle             (MEMORY A-04)
├── escape_field_heap.axle            (BUGS B-01)

tests/samples/compile_pass/builtins/
├── println_bool_true.axle            (BUGS B-05)
├── println_bool_false.axle           (BUGS B-05)
```

### Phase 3 — Nouveaux invariants cross-pass (~3 jours)

Implémenter les 6-8 invariants listés en §2.5.

### Phase 4 — Snapshot insta (~4 jours)

1. Ajouter `insta` à workspace Cargo.toml
2. Convert diagnostic tests vers snapshots
3. Convert IR emission tests vers snapshots
4. CI : `cargo insta review` step

### Phase 5 — Concurrency / race fixtures (~5 jours)

Voir §2.1.

### Phase 6 — Fuzzing (~3 jours setup)

Voir §2.3.

### Phase 7 — Property-based (~5 jours)

Voir §2.2.

### Phase 8 — LSP e2e + bench régression (~5 jours)

Voir §2.7, §2.9.

### Phase 9 — Valgrind harness (~2 jours)

Voir §2.10.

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
| `compile_fail/` samples | 70 | 80 | 100 |
| `compile_pass/` samples | 320 | 340 | 400 |
| Cross-pass invariants | 11 | 17 | 25 |
| Concurrency fixtures | 0 | 0 | 10 |
| Fuzz hours/week | 0 | 0 | 24 |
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
