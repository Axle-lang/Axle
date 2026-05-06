# Second rapport d'audit — complément au rapport #1

> **Statut (2026-05-05)** : snapshot point-in-time du 2026-05-04.
> Les items A1+A2+A3 quick-wins sont shippés (cf. `git log 61fbbb9..`).
> Les items toujours ouverts vivent dans
> `.claude/roadmap/remaining.md` §"Audit maintenance".
>
> Le rapport original (~1171 L) listait des dizaines de
> diagnostics fins (B-CG-10..22, N-01..05, T-01..04, P-01..05,
> Doc-01..08, Perf-01..05, V-01..05, I-01..05, H-01..05). Pour
> économiser le contexte, nous gardons ici la liste résumée des
> items toujours pertinents. Le détail historique reste accessible
> via `git log` sur ce fichier (commit `61fbbb9` carries la version
> intégrale).

---

## Items shippés (résumé non-exhaustif)

Voir `git log --oneline 7b474dd..HEAD` pour la liste complète.
Highlights :

- **Bugs codegen** : B-CG-01/04/05/06/08/11/12/13/14/17/18/20/22.
- **Bugs sema** : B-SEMA-01/04/07/08/09/10/11.
- **Numerical safety** : N-01/02/03 (peephole gate, INT_MIN/-1
  reject, shift count out-of-range), N-04/05 docs.
- **Thread-safety** : T-02 (native fn rejected), T-03 (acq_rel
  fence before spawn).
- **Portability** : P-01/03/05 docs (cross-compile + glibc/musl).
- **Drift docs** : Doc-01/02/03/04/05/06/07/08.
- **Perf** : Perf-02 (clones removed in stdlib_handle_new),
  noreturn attr on `axle_unhandled_exception`.
- **Visibilité** : V-04/V-05 invariants documentés.
- **HIR** : H-03/H-04 doc-comments.
- **Workflow** : W-03 (errors sorted deterministically),
  W-02 (6 cross-pass invariants).

---

## Items toujours ouverts

### Numerical safety
*(N-01..N-05 all addressed.)*

### Thread-safety — multi-jour
- **T-01** `spawn fn(&local, ...)` capture-borrow detection.
  Axle has no surface `&` operator today but escape analysis
  may need extension. Deferred until concrete sample surfaces.
- **T-04** Double `await` on the same future. Needs sema
  linear analysis.

### Portability
- **P-02** 32-bit hosts non supportés. `B-CG-22` mitigates the
  cache-key issue ; full 32-bit support would need a target
  audit beyond cache keys.

### Performance latente
- **Perf-03** `string_concat` O(N²) — runtime variadic
  `__axle_stdlib_io___string_concat_n`. Needs runtime work.
- **Perf-04** `EmitState::locals/params` HashMap → Vec<Option>.
  LocalId dense + monotone, mais touche tous les call sites.

### Visibilité — invasive
- **V-01..V-03** `EmitState`/`ProgramCodegen::state`/
  `IdTable::functions_by_name` `pub(crate)` → method-API.

### Infrastructure LLVM
- **I-02** `BasicTypeEnum::ScalableVectorType` exotic dependency.
- **I-03** `Module::run_passes("default<O2>")` string-based.
- **I-04** Pin inkwell exact (`^0.6` reasonable today).
- **I-05** `thiserror` derive (standard, OK — no action).

### HIR — non explorés
- **H-01** Doc-comment listant les `HirPattern::Unsupported(_)`
  variants (already shipped — list lives in `pattern.rs`).
- **H-02** `HirVisit` exit hooks (`visit_expr_post`) — feature
  add ; declined unless a use case surfaces.
- ~~**H-05**~~ ✅ Audited 2026-05-05 : the asymmetry is
  intentional and now documented in `axle_common::abi`'s
  module-level doc-comment. fn_name covers names sema reasons
  about (incl. builtins / MAIN with no extern decl) ; symbol
  covers names codegen emits ; stdlib-mangled names live in
  `stdlib_symbol::*` so the rule has exactly one definition.
  Same-name-different-value entries capture user-facing →
  mangled mapping.

### Tests stress restants (audit §13)
- `tests/binary_emit/` end-to-end (compile + run + exit code).
- `tests/concurrency/` race fixtures (multiple spawns sharing
  a local, memory-barrier observability).
- `tests/linker_timeout` mock — blocked on B-CG-19 timeout
  machinery.

### Linker — deferred
- **B-CG-19** Subprocess timeout. Annotated at the spawn site
  with rationale ; needs `wait-timeout` dep or thread+pipe.

---

## Note pour les futurs auditeurs

La grille de notation vit dans `notation-audit-axle.md`. Quand
un axe change de statut (notamment concurrency / num safety
après les T-XX et N-XX shipped), mettre à jour ce fichier-là.
