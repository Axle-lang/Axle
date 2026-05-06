# Évaluation chiffrée — `axle_sema`, `axle_hir`, `axle_codegen`

**Date initiale** : 2026-05-04
**Mise à jour** : 2026-05-05 (après le sprint A1+A2+A3 quick-wins)
**Périmètre** : crates `axle_sema`, `axle_hir`, `axle_codegen`.
**Note globale (estimée)** : **78–82 / 100** (vs 70/100 initial).

**Comment lire ce document** : chaque axe reçoit une note `/100`.
70 = fonctionnel mais avec dette identifiable, 85+ = stable
fondation, ≤ 50 = scepticisme actif requis. Pour les prochains
audits : reprendre cette grille à l'identique, mettre à jour les
notes, et tracker l'évolution.

---

## 1. Synthèse globale

| Indicateur | Note initiale | Estimée post-cleanup |
|---|---|---|
| **Global** | **70** | **78–82** |
| Sévérité moyenne des bugs latents | Moyen | Bas (les 9 critiques shipped) |
| Couverture de tests | Inégale | +6 cross-pass invariants |
| Documentation interne | 8 drifts | Drifts adressés (Doc-01..08) |

---

## 2. Notes par crate

| Crate | Initial | Estimé | Verdict |
|---|---|---|---|
| `axle_hir` | 85 | 87 | Doc-comments enrichis (V-04, V-05, H-04, H-03). Pas d'ajout structurel mais l'IR est plus self-documenting. |
| `axle_sema` | 70 | 80 | B-SEMA-10 + W-03 + N-01/02/03 + invariants tests. `LowerCtx` (S-01) toujours fourre-tout — note plafonnée. |
| `axle_codegen` | 65 | 75 | B-CG-01/04/05/06/08/11/12/13/14/17/18/20/22 + T-03 + Perf-02 + noreturn. Reste S-02..S-04 (architectural) et B-CG-02/03 cleanup canon. |

---

## 3. Notes par thématique transverse

| Thématique | Initial | Estimé | Pour passer à 85+ |
|---|---|---|---|
| Architecture du pipeline | 78 | 82 | W-02 invariants tests landing (6 starter tests shipped). Plus à ajouter. |
| Type system & assignability | 82 | 82 | Stable — pas de fix dans cette session. |
| Ownership analysis | 62 | 65 | B-SEMA-02/06 toujours ouverts. Convertir flow en default. |
| Exception handling | 68 | 78 | B-CG-04 shipped (Method may_throw). B-CG-02/03 cleanup canon toujours ouverts. |
| Allocation strategies | 70 | 82 | B-CG-12 (memset défensif) + B-CG-14 (Arena/Shared opt) shipped. B-CG-15 design. |
| **Concurrency** | **45** | **65** | T-02 (native rejected) + T-03 (acq_rel fence) + B-CG-13 (size_guess Err) shipped. T-01/T-04 multi-jour restent. |
| Cleanup orchestration | 62 | 72 | B-CG-01 (sync frame balance) shipped. B-CG-02/03 canon toujours ouverts. |
| Casts numériques | 60 | 75 | B-CG-11 (Reinterpret width assert) + Doc-01 (fptosi) shipped. |
| **Numerical safety** | **45** | **75** | N-01/02/03 sema rejects + N-04/05 spec docs. INT_MIN/-1 et shifts couverts pour les littéraux. |
| Thread safety | 40 | 60 | T-02/T-03 shipped. T-01/T-04 (multi-jour) restent. |
| LLVM caches | 65 | 72 | B-CG-22 (u64 keys) shipped. Tests fixtures invariance restent. |
| Builtins | 88 | 88 | Stable. |
| Error system | 75 | 78 | Trous E0007/0010-12 toujours non-documentés. E0001 fourre-tout reste. |
| **Documentation interne** | **70** | **88** | Doc-01/02/03/04/05/06/07/08 tous shipped. Drifts identifiés résolus. |
| **Visibilité** | **52** | **62** | V-04/V-05 documenté. V-01..V-03 EmitState refactor invasif reste. |
| Conventions Rust | 78 | 78 | Stable. |
| Performance latente | 75 | 80 | Perf-02 (clones) + noreturn shipped. Perf-03 (variadic concat) + Perf-04 (HashMap→Vec) restent. |
| Portabilité | 55 | 70 | B-CG-17 (tempfile-style nonce) + B-CG-18 (LLD candidates étendus) + P-01/03/05 docs shipped. |
| Tests unitaires | 58 | 60 | Inchangé. T-01..T-03 organisation restent. |
| **Tests d'intégration end-to-end** | **35** | **42** | 3 nouveaux samples (struct_init_partial, shift_count_overflow, division_overflow). `binary_emit/` reste. |
| **Tests d'invariants cross-pass** | **20** | **65** | 6 cross-pass invariants shipped (`tests/invariants.rs`). Plus à ajouter. |
| Stdlib metadata integration | 70 | 82 | B-SEMA-10 diag explicite shipped. |
| Linker / binary emission | 55 | 75 | B-CG-17 (nonce temp dir) + B-CG-18 (LLD versions étendues) + B-CG-20 (opt_level threading) shipped. B-CG-19 timeout deferred. |
| Infrastructure LLVM | 62 | 65 | I-01 (LLVM 18 hardcode) cleanup. I-02..05 (typed pass spec, pin inkwell, etc.) restent. |

---

## 4. Notes par sous-système (highlights)

Voir la version `61fbbb9` du fichier pour le détail per-pass.
Highlights post-cleanup :

| Sous-système | Initial | Estimé |
|---|---|---|
| `synchronized_stmt` lowering | 52 | 80 (B-CG-01 fixed) |
| `spawn` lowering | 48 | 68 (T-02/T-03/B-CG-13 fixed) |
| `srem_abs_peephole` | 78 | 88 (N-01 c>0 gate) |
| `casts.rs` (Reinterpret/fptosi) | 60 | 78 (B-CG-11 + Doc-01) |
| `allocation.rs` | 70 | 82 (B-CG-12/14) |
| `struct_init` | 65 | 85 (B-CG-12 zero-init) |
| `flow::reachable_return` | 60 | 85 (B-SEMA-01 already fixed + tests) |
| Linker | 55 | 75 (3 fixes shipped) |

---

## 5. Zones de faible confiance résiduelles

### Concurrency — 65 / 100 (était 45)
Les bugs critiques (T-02 native fn, T-03 fence, B-CG-13 size_guess)
sont fixés. T-01 (spawn-borrow capture) et T-04 (double-await)
restent multi-jour.

**Conditions pour passer à 80+** :
- Sema linear analysis sur Future (T-04).
- Detection de stack-allocated args qui s'échappent au worker (T-01
  sample).

### Tests d'intégration end-to-end — 42 / 100 (était 35)
+3 fixtures shipped. Le gros gap : `tests/binary_emit/` (compile +
run + exit code) et `tests/concurrency/race/`.

### Numerical safety — 75 / 100 (était 45)
Littéraux INT_MIN/-1, shift overflow, `fdiv 0.0`/IEEE 754, et
overflow wrap semantics sont tous adressés (sema rejects ou spec
docs). Reste : runtime checks pour cas non-littéraux (multi-jour
+ design decision).

---

## 6. Plan d'action restant

### Priorité 1 — multi-jour
- **B-CG-02/03** cleanup canon (`emit_canonical_exit_chain`)
- **B-SEMA-02/06** ownership refinements
- **T-01/T-04** sema features
- **S-01..S-08** architectural rewrites

### Priorité 2 — invasive
- **V-01..V-03** EmitState method-API refactor
- **Perf-03/04** string_concat variadic + HashMap→Vec

### Priorité 3 — design / blocked
- **B-CG-15** runtime malloc count check
- **B-CG-19** linker timeout (needs dep)
- **N-non-littéraux** runtime UB protection

---

## 7. Méthodologie de notation — pour les futurs audits

Chaque note `/100` intègre :

1. **Sévérité des bugs latents** sur cet axe.
2. **Couverture de tests** (unitaires + intégration + invariants).
3. **Qualité documentaire** (commentaires à jour, drifts).
4. **Exposition utilisateur** (chemins fréquents vs niches).
5. **Risque d'introduction de régression** lors d'une modification
   raisonnable.

**Échelle qualitative** :
- 90–100 : irréprochable, modifications safe.
- 80–89 : stable, à utiliser comme fondation.
- 70–79 : fonctionnel, dette localisée.
- 60–69 : opérationnel, prudence demandée.
- 50–59 : zone à surveiller.
- 40–49 : zone fragile.
- < 40 : risque actif, refacto prioritaire.

---

## 8. Historique des audits

| Date | Note globale | Document de référence |
|---|---|---|
| 2026-05-04 | 70 / 100 | rapport-1 + rapport-2 (pristine snapshots) |
| 2026-05-05 | 78–82 / 100 | post-cleanup (this update + git log 7b474dd..) |
