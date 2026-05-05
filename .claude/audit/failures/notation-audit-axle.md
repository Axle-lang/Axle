# Évaluation chiffrée — `axle_sema`, `axle_hir`, `axle_codegen`

**Date de l'audit** : 2026-05-04
**Périmètre** : crates `axle_sema`, `axle_hir`, `axle_codegen` (les 3 traités exhaustivement) ; les autres crates (parser, AST, runtime, stdlib, CLI, common, diagnostics) sont supposés stables et hors scope.
**Note globale** : **70 / 100**
**Documents associés** :
- `rapport-audit-axle-sema-codegen.md` (premier rapport — 2488 lignes, structurel)
- `rapport-audit-axle-sema-codegen-2.md` (second rapport — 1171 lignes, complémentaire)

**Comment lire ce document** : chaque axe reçoit une note `/100`. Les notes ne sont **pas** une moyenne mathématique — elles intègrent la sévérité des bugs latents, la couverture de tests, la qualité documentaire, et l'exposition utilisateur. Une note de 70 signifie « fonctionnel et raisonnable, mais avec une dette identifiable » ; 85+ signifie « stable, sur lequel on peut bâtir » ; ≤ 50 signifie « zone de scepticisme actif requise lors de toute modification ».

Pour les prochains audits : reprendre cette grille à l'identique, mettre à jour les notes, et tracker l'évolution. La colonne « pour passer à 85+ » indique les conditions d'amélioration concrètes — un futur auditeur peut vérifier si les fix correspondants ont été appliqués depuis.

---

## 1. Synthèse globale

| Indicateur | Note |
|---|---|
| **Global** | **70 / 100** |
| Tendance attendue après plan en 8 étapes du 1er rapport + P1/P2 du 2e | **82–85 / 100** |
| Sévérité moyenne des bugs latents identifiés | Moyen (3 critiques, ~15 sérieux, le reste mineurs) |
| Couverture de tests | Inégale : forte unitaire, faible end-to-end et invariants |
| Documentation interne | Riche en commentaires, mais 8 drifts identifiés où code ≠ commentaire |

---

## 2. Notes par crate

| Crate | Note | Verdict en une phrase |
|---|---|---|
| `axle_hir` | **85 / 100** | Structure solide, naming centralisé, visitor exhaustif ; quelques manques d'enrichissement (HirSuperCall non résolu, pas d'exit hooks). |
| `axle_sema` | **70 / 100** | Pipeline de 14 passes bien ordonnée, mais `LowerCtx` fourre-tout, B-SEMA-01/03 latents, tests inline excessifs. |
| `axle_codegen` | **65 / 100** | Couvre tout le HIR mais avec 8 caches LLVM aux invariants subtils, 3 ordres de cleanup, plusieurs B-CG-XX dont B-CG-12 critique. |

**Observation clef** : `axle_hir` est la base la plus saine — c'est sur ce crate qu'on peut bâtir sans inquiétude. `axle_codegen` est le plus exposé à cause de sa surface (cleanup chains, exception polling, caches CSE) et de l'interaction avec un IR mutable (LLVM via inkwell).

---

## 3. Notes par thématique transverse

| Thématique | Note | Pour passer à 85+ |
|---|---|---|
| Architecture du pipeline (ordre des passes, frontières) | **78** | Tests d'invariants cross-pass (W-02 du 1er rapport) — fix l'ordre par construction. |
| Type system & assignability | **82** | Renommer les 3 variantes is_assignable (D-05) ; tests négatifs supplémentaires sur les coercions. |
| Ownership analysis | **62** | Unifier consume::check + flow (option a de B-SEMA-02) ; fix B-SEMA-06 (boucles avec rebind). |
| Exception handling (try/catch, throw, polling) | **68** | Tests fixtures du système cleanup_depth ; doc explicite de l'asymétrie cleanup chain (R-01) ; fix B-CG-04 (Method purity opt). |
| Allocation strategies (Heap/Stack/Arena/Shared) | **70** | Fix B-CG-12 (struct_init memset défensif) — critique ; fix B-CG-14 (Arena/Shared opt) ; fix B-CG-15 (count check). |
| Concurrency (spawn / await) | **45** | Fix T-01 (capture borrow), T-02 (native fn check), T-03 (memory barrier), T-04 (double await), B-CG-13 (size_guess Err). C'est le chantier le plus important. |
| Cleanup orchestration (defer, synchronized, arena, try-scope) | **62** | Fix B-CG-01 (sync frame leak via RAII) ; doc des invariants cleanup_depth ; fix B-CG-21 (function_uses_arena drift). |
| Casts numériques | **60** | Fix B-CG-10 (fptosi doc ou intrinsic saturé) ; fix B-CG-11 (Reinterpret width assert). |
| Numerical safety / protection contre UB LLVM | **45** | Runtime checks pour N-01 (srem INT_MIN), N-02 (sdiv INT_MIN) ; sema check pour N-03 (shift) ; spec doc N-04 (fdiv). |
| Thread safety / mémoire concurrente | **40** | Idem section concurrency : sema diag pour spawn capture, fence avant spawn, analyse linéaire des Future. |
| LLVM caches (6 caches scoped) | **65** | Tests fixtures pour invariance des caches sur position_at_end ; fix B-CG-22 (u64 keys). |
| Builtins (print, println, exit, sleep, now) | **88** | Stable. Pourrait monter à 95 avec tests cross-format (pad, %x, etc.). |
| Error system (codes, messages, templates) | **75** | Documenter les trous (E0007/0010-12/0020) ; éclater l'usage générique de E0001 ; ajouter les codes E0509-E0515 du 2e rapport. |
| Documentation interne (commentaires) | **70** | Corriger les 8 drifts (Doc-01..08 du 2e rapport). |
| Visibilité / encapsulation | **52** | Passer EmitState et HirProgram en private ; exposer une API typée (V-01..05). C'est l'étape 4 du plan en 8 étapes. |
| Conventions Rust idiomatiques | **78** | Remplacer les `_ => …` par énumération exhaustive ; consolider les patterns env_var dans les tests. |
| Performance latente | **75** | Éliminer les clones inutiles (Perf-02), runtime variadic pour string_concat (Perf-03), key par FunctionId (Perf-05). Rien de critique. |
| Portabilité (Linux, macOS, Windows ; x86_64, aarch64) | **55** | Doc cross-compile Linux→Windows (P-01) ; tempfile pour temp dirs (B-CG-17) ; glob pour ld.lld (B-CG-18) ; libs glibc optionnelles (P-05). |
| Tests unitaires (par fichier) | **58** | Extraire les `mod tests` inline dans des fichiers siblings ou tests/per_module/ ; séparer positif/négatif (T-01..03 du 1er rapport). |
| Tests d'intégration (end-to-end) | **35** | Créer tests/binary_emit/ et tests/integration_*/ (cf. section 13 du 2e rapport). |
| Tests d'invariants cross-pass | **20** | Créer tests/invariants.rs avec les tests d'ordre des passes, balance des stacks, invalidation des caches. |
| Stdlib metadata integration | **70** | Diag explicite sur corruption (B-SEMA-10) ; versioning du schema ; round-trip test. |
| Linker / binary emission | **55** | Fix B-CG-17 (tempfile), B-CG-19 (timeout), B-CG-20 (opt level propagé). |
| Infrastructure LLVM / inkwell / dépendances | **62** | Pin exact de inkwell ; constantes partagées pour LLVM_VERSION_MIN ; pass spec typé. |

---

## 4. Notes par sous-système / pass spécifique

| Sous-système | Note | Verdict |
|---|---|---|
| `const_fold` (Pass 5) | **85** | Pass mature, idempotente, bien testée. |
| `escape::promote_stack_allocations` (Pass 6) | **80** | Solide, collector + promoter séparés. callee_keeps_arg trop conservateur (S-08). |
| `ownership::consume::check` (Pass 7a) | **62** | Branch-blind, faux positifs sur if/else qui consomment chacun. |
| `ownership::flow` E0501-E0508 (Pass 7b) | **70** | Tracker fix-point 8 iters, sophistiqué, mais boucles avec rebind = faux positifs (B-SEMA-06). |
| `exception_check` (Pass 8) | **82** | Propre, walk avec catch_stack, pas de bug identifié. |
| `flow::reachable_return` (Pass 9a) | **60** | B-SEMA-01 sérieux : `Expression(_) => true` masque les fonctions qui se terminent sur `42;`. |
| `flow::break_continue` (Pass 9b) | **75** | Simple, OK, sauf B-SEMA-11 (Error iterables). |
| `flow::bool_condition` (Pass 9c) | **80** | Trivial et correct. |
| `return_type::check` (Pass 10) | **80** | Propre, route via assignability. |
| `range_check` (Pass 11) | **78** | OK. |
| `inline_trivial` (Pass 12) | **72** | Pass simple, peu testée. |
| `slot_class` (Pass 13) | **78** | Analysis simple, mais `local_slot_classes` peut leak entre fonctions (R-04 du 2e rapport). |
| `may_throw::compute` (Pass 14) | **82** | Worklist propre, mais pas promu en champ HIR (suggéré dans le 1er rapport). |
| `decl_types` (codegen Step 1) | **72** | Alias type wrapper inutile (B-CG-07), pas de détection de cycle. |
| `functions::declare_all` + `emit_body` (Steps 2-5) | **75** | Propre, mais step 5g (cleanup) dépend de RAII dont B-CG-01 montre l'absence. |
| `try_catch_stmt` lowering | **75** | Quatre phases distinctes (allocate, body, dispatch, handlers). Design intéressant mais peu testé. |
| `synchronized_stmt` lowering | **52** | B-CG-01 critique : leak du frame sur Err du body. |
| `spawn` lowering | **48** | MVP avec multiples problèmes T-01..04 + B-CG-13. |
| `await` lowering | **62** | Simple narrowing i64→T, OK, mais double-await silencieux. |
| `match_expr` lowering | **75** | Fonctionnel, peu exploré. |
| `loops::for_of_range` | **72** | OK, sauf B-CG-05 (LocalId remove fragile). |
| `loops::idiom` (memset/memcpy) | **70** | Sophistiqué, B-CG-09 (aliasing analysis à la fois trop strict et trop laxe). |
| `srem_abs_peephole` | **78** | Pattern bien reconnu, invariant `c > 0` non vérifié à compile time. |
| `string_concat` | **65** | O(N²), B-CG-08 (parts.is_empty silent). |
| `casts.rs` (CastKind dispatch) | **60** | Doc fausse fptosi (B-CG-10), pas de width check Reinterpret (B-CG-11). |
| `allocation.rs` (4 AllocKind) | **70** | Factorisé via build_alloc, mais B-CG-12 critique, B-CG-14, B-CG-15. |
| Builtins `print` / `println` / `exit` / `sleep` / `now` | **88** | Stable. |
| `runtime_call::RuntimeCall` builder | **82** | Propre, idempotent. |
| `binary/lib_lookup` | **78** | Search order documenté, RAII OK, hardcoded LLVM 18 dans message. |
| `binary/linker` | **58** | Fonctionnel mais B-CG-17/18/19, P-01/05, pas de timeout. |
| `binary/object` | **70** | OptimizationLevel hardcoded (B-CG-20), mais TempBuildDir RAII propre. |

---

## 5. Zones de faible confiance — scepticisme actif requis

Trois zones méritent une attention soutenue lors de toute modification. Un futur auditeur doit vérifier en premier si ces notes ont évolué.

### Concurrency — 45 / 100
C'est le sous-système le plus exposé à des bugs sérieux. **T-01** (spawn capture de borrow → use-after-free) + **B-CG-13** (size_guess fallback dangereux → heap corruption) est la combinaison qui fait peur : un programme utilisateur valide selon sema peut produire de l'UB ou de la corruption mémoire.

**Conditions pour passer à 75+** :
- Sema émet un diagnostic E0509 sur `spawn fn(&local, …)`.
- B-CG-13 retourne `Err` sur ZE-failure (pas de fallback à 1).
- Check explicite `is_native` dans `resolve_target`.
- Fence acq_rel avant `axle_spawn_i64`.
- Sema ajoute analyse linéaire sur les Future.

### Tests d'intégration end-to-end — 35 / 100 et invariants cross-pass — 20 / 100
L'absence de filets ici amplifie le risque de toutes les autres dettes. Une refacto qui inverse deux passes sema ne casse aucun test, et pourtant certains diagnostics ne firent plus.

**Conditions pour passer à 75+** :
- `tests/binary_emit/` avec au moins un test full-pipeline jusqu'au binaire exécuté.
- `tests/invariants.rs` avec 5 tests d'ordre des passes (cf. P-02 du 1er rapport).
- `tests/integration_negative/` et `tests/integration_positive/` avec ≥ 10 fixtures chacun.
- Tests d'invariance des caches LLVM sur position_at_end.

### Numerical safety — 45 / 100
Pas de panique justifiée pour la majorité des programmes, mais les coins runtime (INT_MIN/-1, NaN cast, fdiv 0.0, shift >= width) sont silencieux. Une bibliothèque de calcul scientifique en Axle marcherait sur un champ de mines.

**Conditions pour passer à 75+** :
- Runtime checks pour srem/sdiv `INT_MIN/-1`.
- Sema check pour shifts >= width sur littéraux.
- Spec doc pour fdiv 0.0 (IEEE 754 explicite).
- Décision spec sur int overflow + flag `-fno-wrap-int` ou équivalent.
- Switch fptosi vers `@llvm.fptosi.sat.iN.fM` ou doc explicite.

---

## 6. Zones de haute confiance — base saine

Ces blocs peuvent servir de fondation pour toute évolution sans craindre de redécouvrir des couches instables en dessous.

| Bloc | Note | Pourquoi c'est solide |
|---|---|---|
| `axle_hir` global | **85** | Enums exhaustifs, newtypes typés, séparation des concerns. |
| Builtins simples | **88** | Mécanique claire, dispatch propre, idempotent. |
| Type system & assignability | **82** | 3 variantes convergentes, walk_class_base propre. |
| `const_fold` | **85** | Pass mature, idempotente. |
| `exception_check` | **82** | Walk propre, pas de bug identifié. |
| `may_throw::compute` | **82** | Worklist propre. |
| `RuntimeCall` builder + `AbiResolver` | **82** | Centralisation propre, idempotent. |

---

## 7. Plan d'action prioritaire

Récapitulatif extrait du second rapport, qui devrait porter la note globale à **82-85/100**. Cette section est destinée aux mainteneurs : elle donne l'ordre d'attaque.

### Priorité 1 — fix immédiat (semaine 1)
| Bug | Crate | Effort | Note impactée |
|---|---|---|---|
| **B-CG-01** sync frame leak (RAII guard) | `axle_codegen` | M | Cleanup orchestration : 62 → 75 |
| **B-CG-12** struct_init UB silencieux (memset défensif) | `axle_codegen` | XS | Allocations : 70 → 80 |
| **B-CG-13** spawn size_guess fallback dangereux (Err) | `axle_codegen` | XS | Concurrency : 45 → 55 |
| **T-02** spawn native function check | `axle_codegen` | XS | Concurrency : ↑ |
| **B-SEMA-10** stdlib metadata diag explicite | `axle_sema` | S | Stdlib metadata : 70 → 80 |

### Priorité 2 — fix dans le sprint (semaine 2-3)
| Bug | Crate | Effort | Note impactée |
|---|---|---|---|
| **B-CG-08** string_concat empty silent | `axle_codegen` | XS | — |
| **B-CG-04** Method purity opt | `axle_codegen` | XS | Exception handling : 68 → 75 |
| **B-CG-11** Reinterpret width check | `axle_codegen` | XS | Casts : 60 → 70 |
| **B-CG-14** runtime_alloc Arena/Shared opt | `axle_codegen` | S | — |
| **B-SEMA-01** reachable_return Expression branch | `axle_sema` | XS | flow::reachable_return : 60 → 80 |
| **B-SEMA-03** convert_params mutability | `axle_sema` | S | Ownership : 62 → 70 |

### Priorité 3 — refacto sur le mois
- Tout le plan en 8 étapes du premier rapport.
- B-CG-17 (tempfile), B-CG-19 (linker timeout), B-CG-20 (opt level).
- T-01 (spawn capture diag), T-03 (memory barrier).
- N-01, N-02 (UB protection).

### Priorité 4 — dette long terme
- Tous les Doc-XX, Perf-XX, V-XX, I-XX du second rapport.
- B-CG-22 (32-bit support).
- B-CG-18 (LLVM 21+ readiness).
- P-XX (portabilité musl, ARM, etc.).

---

## 8. Méthodologie de notation — pour les futurs audits

Chaque note `/100` intègre :

1. **Sévérité des bugs latents** sur cet axe (pondérée par la sévérité utilisateur).
2. **Couverture de tests** (unitaires + intégration + invariants).
3. **Qualité documentaire** (commentaires à jour, drifts identifiés).
4. **Exposition utilisateur** (chemins fréquents vs niches).
5. **Risque d'introduction de régression** lors d'une modification raisonnable.

**Échelle qualitative** :
- **90–100** : irréprochable, production-grade, modifications safe.
- **80–89** : stable, à utiliser comme fondation.
- **70–79** : fonctionnel, dette identifiable mais localisée.
- **60–69** : opérationnel, mais quelques coins demandent prudence.
- **50–59** : zone à surveiller, scepticisme requis lors de toute modification.
- **40–49** : zone fragile, plusieurs bugs latents non couverts par les tests.
- **< 40** : zone de risque actif, refacto prioritaire.

**Méthodologie de re-notation** : pour chaque axe, l'auditeur suivant peut :
1. Vérifier si les conditions « pour passer à 85+ » listées ici ont été remplies.
2. Re-scanner le crate concerné et identifier les nouveaux bugs (non listés dans les rapports précédents).
3. Mettre à jour la note avec date + référence à un nouveau rapport.

Pour traçabilité, conserver les notes des audits précédents en commentaire ou dans une section « historique ».

---

## 9. Historique des audits

| Date | Auditeur | Note globale | Document de référence |
|---|---|---|---|
| 2026-05-04 | Claude (initial) | 70 / 100 | `rapport-audit-axle-sema-codegen.md` + `rapport-audit-axle-sema-codegen-2.md` |
| _(à remplir)_ | _(à remplir)_ | _(à remplir)_ | _(à remplir)_ |

---

## 10. Glossaire des références utilisées

- **B-CG-XX** : bug latent côté codegen identifié dans les rapports.
- **B-SEMA-XX** : bug latent côté sema/HIR.
- **N-XX** : sécurité numérique / undefined behavior LLVM.
- **T-XX** : thread-safety.
- **P-XX** : portabilité.
- **D-XX** : doublons / code dupliqué.
- **S-XX** : problèmes structurels.
- **W-XX** : workflow / ordre des passes.
- **V-XX** : visibilité / encapsulation.
- **R-XX** (premier rapport) : recommandations Rust idiomatiques.
- **R-XX** (second rapport, section 0) : rectifications du premier rapport.
- **Doc-XX** : drift documentation/code.
- **Perf-XX** : performance latente.
- **Test-XX** : tests manquants.
- **I-XX** : infrastructure LLVM/inkwell/dépendances.
- **H-XX** : détails HIR non explorés.

Pour le détail exhaustif de chaque référence, se reporter aux deux rapports d'audit cités en en-tête.
