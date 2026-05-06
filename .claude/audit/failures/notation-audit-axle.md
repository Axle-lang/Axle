# Évaluation chiffrée — `axle_sema`, `axle_hir`, `axle_codegen`

**Date initiale** : 2026-05-04
**Mise à jour** : 2026-05-05 (post sprint A1+A2+A3 + S-XX cleanup)
**Périmètre** : crates `axle_sema`, `axle_hir`, `axle_codegen`.
**Note globale** : **80–84 / 100** (vs 70/100 initial).

**Comment lire ce document** : chaque axe reçoit une note `/100`.
70 = fonctionnel mais dette identifiable, 85+ = stable
fondation, ≤ 50 = scepticisme actif requis. Les futurs audits
reprennent cette grille et ajoutent une ligne à la table
d'historique (§7).

---

## 1. Synthèse globale

| Indicateur | Initial | Estimé |
|---|---|---|
| **Global** | **70** | **80–84** |
| Sévérité moyenne des bugs latents | Moyen | Bas |
| Couverture de tests | Inégale | +7 cross-pass invariants |
| Documentation interne | 8 drifts | Drifts résolus |

---

## 2. Notes par crate

| Crate | Initial | Estimé | Verdict |
|---|---|---|---|
| `axle_hir` | 85 | 88 | Doc-comments enrichis (V-04, V-05, H-04, H-03), `HirSuperCall` self-validating (S-07), `visit_expr_post` hook (H-02). |
| `axle_sema` | 70 | 82 | B-SEMA-10 + W-03 + N-01/02/03 + 7 invariants tests + S-05 (expr/ grouping shipped). `LowerCtx` (S-01) et flow ownership (B-SEMA-02/06) plafonnent. |
| `axle_codegen` | 65 | 80 | 14+ B-CG-XX shipped, S-02 (program_codegen split) + S-04 (exceptions/) + S-08 (escape refinement) + cleanup orchestration centralisé. Reste S-03 (EmitState). |

---

## 3. Notes par thématique transverse

| Thématique | Initial | Estimé | Pour passer à 85+ |
|---|---|---|---|
| Architecture du pipeline | 78 | 85 | W-02 invariants (7 shipped). S-05 `expr/` grouping closed. S-01/S-03 restent. |
| Type system & assignability | 82 | 82 | Stable. |
| Ownership analysis | 62 | 65 | B-SEMA-02/06 ouverts. Convertir flow en default. |
| Exception handling | 68 | 82 | B-CG-04 + cleanup canon centralisé + B-CG-03 transactional restore. |
| Allocation strategies | 70 | 82 | B-CG-12/14 shipped. B-CG-15 design. |
| **Concurrency** | **45** | **65** | T-02 + T-03 + B-CG-13 shipped. T-01/T-04 multi-jour. |
| Cleanup orchestration | 62 | 82 | B-CG-01/02/03 tous shipped + regression sample (synchronized_defer_return). |
| Casts numériques | 60 | 75 | B-CG-11 + Doc-01. |
| **Numerical safety** | **45** | **75** | N-01/02/03 sema rejects + N-04/05 spec docs. Runtime checks (non-littéraux) ouverts. |
| Thread safety | 40 | 60 | T-02/T-03 shipped. T-01/T-04 restent. |
| LLVM caches | 65 | 72 | B-CG-22 (u64 keys) shipped. Tests fixtures invariance ouverts. |
| Builtins | 88 | 88 | Stable. |
| Error system | 75 | 82 | E-code holes documentés (E0007/0010-12, E0517, E0001 fourre-tout). |
| **Documentation interne** | **70** | **88** | Doc-01..08 shipped. Drifts résolus. |
| **Visibilité** | **52** | **70** | V-04/V-05 + V-03 documentés. V-01/V-02 (EmitState/state) restent invasifs. |
| Conventions Rust | 78 | 78 | Stable. |
| Performance latente | 75 | 82 | Perf-02 + noreturn + B-CG-20 (opt_level) + I-03 (typed pass spec) + S-08 (escape method ownership). Perf-03/04 restent. |
| Portabilité | 55 | 70 | B-CG-17/18 + P-01/03/05 docs. P-02 (32-bit) ouvert. |
| Tests unitaires | 58 | 60 | Stable. |
| **Tests d'intégration end-to-end** | **35** | **45** | 4 nouveaux samples (struct_init_partial, shift_count_overflow, division_overflow, synchronized_defer_return). |
| **Tests d'invariants cross-pass** | **20** | **68** | 7 invariants shipped. Plus à ajouter. |
| Stdlib metadata integration | 70 | 82 | B-SEMA-10 diag explicite. |
| Linker / binary emission | 55 | 78 | B-CG-17/18/20 + cross-compile docs. B-CG-19 timeout deferred. |
| Infrastructure LLVM | 62 | 70 | I-01 (LLVM 18 hardcode) + I-03 (pass spec typed) + I-04/05 closed. I-02 (ScalableVectorType) reste. |

---

## 4. Notes par sous-système (highlights)

| Sous-système | Initial | Estimé |
|---|---|---|
| `synchronized_stmt` lowering | 52 | 88 (B-CG-01 + canonical exit chain documented) |
| `spawn` lowering | 48 | 72 (T-02/T-03/B-CG-13/IntValue size threading) |
| `srem_abs_peephole` | 78 | 88 (N-01 c>0 gate) |
| `casts.rs` | 60 | 78 (B-CG-11 + Doc-01) |
| `allocation.rs` | 70 | 82 (B-CG-12/14) |
| `struct_init` | 65 | 85 (B-CG-12 zero-init) |
| `flow::reachable_return` | 60 | 85 (already-fixed + tests) |
| `super_call` | 70 | 85 (S-07 pre-resolved base_class/base_ctor) |
| `escape::collector` | 65 | 78 (S-08 method ownership lookup) |
| Linker | 55 | 78 (B-CG-17/18/20 + P-XX docs) |
| `program_codegen.rs` | 60 | 80 (S-02 split into 8 ctx files) |
| `exceptions/` | 60 | 85 (S-04 already-shipped 7-file split) |
| `expr/` | 65 | 82 (S-05 23/24 files in 7 sub-dirs) |

---

## 5. Zones de faible confiance résiduelles

### Concurrency — 65 (était 45)
T-02/T-03/B-CG-13 fixés. T-01 (spawn-borrow capture) et T-04
(double-await) restent multi-jour.

### Tests d'intégration end-to-end — 45 (était 35)
+4 fixtures shipped. Le gap : `tests/binary_emit/` et
`tests/concurrency/race/`.

### Numerical safety — 75 (était 45)
Littéraux INT_MIN/-1, shift overflow, fdiv 0.0/IEEE 754,
overflow wrap : tous adressés (sema rejects ou spec docs).
Reste : runtime checks non-littéraux.

---

## 6. Plan d'action restant

### Priorité 1 — multi-jour sema
- **B-SEMA-02/06** ownership flow refinements
- **T-01/T-04** sema features

### Priorité 2 — invasive
- **S-01** LowerCtx split
- **S-03** EmitState split
- **V-01/V-02** EmitState/state method-API refactor
- **Perf-03/04** string_concat variadic + HashMap→Vec

### Priorité 3 — design / blocked
- **B-CG-15** runtime malloc count check (panic-on-every trade-off)
- **B-CG-19** linker timeout (needs dep)
- **N-non-littéraux** runtime UB protection
- **B-SEMA-05** IdTable freeze Result conversion

---

## 7. Méthodologie de notation — pour les futurs audits

Chaque note `/100` intègre :

1. Sévérité des bugs latents.
2. Couverture de tests (unitaires + intégration + invariants).
3. Qualité documentaire (commentaires à jour, drifts).
4. Exposition utilisateur.
5. Risque de régression.

**Échelle** :
- 90–100 : irréprochable.
- 80–89 : stable, fondation.
- 70–79 : fonctionnel, dette localisée.
- 60–69 : prudence demandée.
- 50–59 : zone à surveiller.
- 40–49 : zone fragile.
- < 40 : refacto prioritaire.

---

## 8. Historique des audits

| Date | Note globale | Document |
|---|---|---|
| 2026-05-04 | 70 / 100 | rapport-1 + rapport-2 (pristine snapshots) |
| 2026-05-05 | 80–84 / 100 | post-cleanup (this update + git log 7b474dd..) |
