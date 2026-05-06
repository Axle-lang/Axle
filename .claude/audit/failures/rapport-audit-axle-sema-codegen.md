# Rapport d'audit complet — `axle_sema`, `axle_hir`, `axle_codegen`

> **Statut (2026-05-05)** : ce rapport est conservé comme
> snapshot point-in-time du 2026-05-04. La majorité des items
> identifiés ont depuis été shippés. Le statut courant vit
> dans `.claude/roadmap/remaining.md` §"Audit maintenance" et
> dans `git log --oneline 7b474dd..` pour la session de cleanup.
>
> Le rapport original (~2488 L) listait des centaines de
> diagnostics fins ; pour économiser le contexte, nous gardons
> ici la synthèse et la liste des items **toujours ouverts**.
> Le détail historique reste accessible via `git log` sur ce
> fichier (commit `61fbbb9` carries la version intégrale).

---

## 0. Synthèse exécutive (préservée)

Le pipeline est globalement sain et bien architecturé pour un
compilateur de cette taille (≈ 18 000 lignes côté
sema+codegen+hir). Le découpage HIR-first est un choix robuste :
chaque pass terminale a sa propre responsabilité claire, et la
séparation entre la production du HIR (`hir_builder::build_with_ctx`)
et les transformations HIR-mut est nette.

**Trois familles de problèmes se dégageaient** :

1. **Bugs latents** — six bugs sérieux côté codegen + huit côté
   sema, plus quelques numerical-safety / thread-safety items.
2. **Dette d'architecture** — `LowerCtx` 14 champs publics,
   `program_codegen.rs` 826 L, `EmitState` avec 6 caches LLVM
   aux invariants subtils, `exceptions.rs` 567 L.
3. **Code dupliqué et constantes éparses** — six patterns
   répétés sur 3-5 sites.

---

## Items toujours ouverts (post-cleanup 2026-05-05)

Les items A1+A2 sont fully shipped (cf. `git log 61fbbb9..`).
Les A3 quick-wins le sont aussi. Ce qui reste se trouve dans
`.claude/roadmap/remaining.md` §"Audit maintenance" :

### Bugs latents — multi-jour
- **B-CG-02** Trois ordres de cleanup chain (intentionnel mais
  untested) — fix : centraliser dans `cleanup_orchestrator`.
- **B-CG-03** `flush_pending_defers` pas transactionnel sur Err.

### Bugs sema — multi-jour
- **B-SEMA-02** `consume::check` branch-blind.
- **B-SEMA-06** flow ownership loop tracker faux-positifs sur
  rebind.

### Architectural — multi-jour
- **S-01..S-08** : éclatement `LowerCtx` / `program_codegen` /
  `EmitState` / `exceptions.rs`, hiérarchie `expr/`, doc namespace
  des sub-modules, enrichissement `HirSuperCall`,
  `callee_keeps_arg` per-target-shape.

### Workflow
- **W-02** Cross-pass invariants suite — 6 tests shipped
  (`crates/axle_sema/tests/invariants.rs`); plus à ajouter.

### Visibilité — invasive
- **V-01..V-03** : `EmitState` / `ProgramCodegen::state` /
  `IdTable::functions_by_name` `pub(crate)` direct → method-API.

### Tests inline (T-01..T-03)
Move per-fichier `mod tests` > 50 L vers `tests/` siblings.
Consolider positive vs negative dans `tests/{core/positive,
core/negative, per_module, invariants}/`.

### Codes d'erreur (incohérences)
- E0007, E0010, E0011, E0012 retirés mais numéros réservés.
- E0517 mentionné dans `04-SEMA.md` mais absent de
  `error/code.rs`.
- E0001 utilisé pour 25+ rules différentes (fourre-tout).
- E0501-E0508 : E0502, E0503, E0507 skipped (réservés).

Documenter les trous + éventuellement éclater l'usage générique
d'E0001 — changement observable utilisateur.

---

## Note pour les futurs auditeurs

La grille de notation (synthèse chiffrée) vit dans
`notation-audit-axle.md`. Pour ré-évaluer un axe, suivre la
méthodologie là-bas et ajouter une ligne à la table d'historique
(elle attend de nouvelles entrées).
