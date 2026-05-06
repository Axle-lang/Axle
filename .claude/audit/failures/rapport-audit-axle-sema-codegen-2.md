# Second rapport d'audit — complément au rapport #1

> **Snapshot 2026-05-04**. Les items A1+A2+A3 quick-wins sont
> shippés (cf. `git log 61fbbb9..HEAD`). Les items toujours
> ouverts vivent dans `.claude/roadmap/remaining.md` §"Audit
> maintenance" — pas dupliqués ici. Le détail per-bug original
> reste accessible via `git log` sur ce fichier (commit
> `61fbbb9` carries la version intégrale).

---

## Items shippés (highlights)

Voir `git log --oneline 7b474dd..HEAD` pour la liste complète.

- **Bugs codegen** : B-CG-01/04/05/06/08/11/12/13/14/17/18/20/22.
- **Bugs sema** : B-SEMA-01/04/07/08/09/10/11.
- **Numerical safety** : N-01/02/03 (peephole gate, INT_MIN/-1
  reject, shift count out-of-range), N-04/05 docs.
- **Thread-safety** : T-02 (native fn rejected), T-03 (acq_rel
  fence before spawn).
- **Portability** : P-01/03/05 docs (cross-compile + glibc/musl).
- **Drift docs** : Doc-01..08.
- **Perf** : Perf-02 + noreturn attr on `axle_unhandled_exception`.
- **Visibilité** : V-04/V-05.
- **HIR** : H-02 (visit_expr_post hook), H-03/H-04 (docs),
  H-05 (abi asymmetry doc).
- **Workflow** : W-02 (7 cross-pass invariants), W-03 (errors
  sorted deterministically).

---

## Items toujours ouverts

Détail dans `.claude/roadmap/remaining.md`. Catégories :

- **Multi-jour sema** : T-01 spawn-borrow capture, T-04
  double-await.
- **Multi-jour codegen** : B-CG-02/03 cleanup canon.
- **Architectural** : S-01..08, V-01..03 EmitState method-API.
- **Perf** : Perf-03 string_concat variadic, Perf-04
  HashMap → Vec.
- **Portabilité** : P-02 32-bit support.
- **Infra LLVM** : I-02 ScalableVectorType, I-04 inkwell pin
  (low priority). I-03 typed pass spec **shipped** :
  `OptLevel::pass_pipeline_spec()` centralises the `default<ON>`
  string at the LLVM boundary ; the run_ir_passes call site
  reads through the typed enum.
- **Linker** : B-CG-19 timeout (deferred — needs dep).
- **Tests stress** : `tests/binary_emit/`, `tests/concurrency/`
  race fixtures.

---

## Note pour les futurs auditeurs

La grille de notation vit dans `notation-audit-axle.md`. Quand
un axe change de statut, mettre à jour ce fichier-là.
