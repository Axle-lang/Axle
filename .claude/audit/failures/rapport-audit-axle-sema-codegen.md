# Rapport d'audit complet — `axle_sema`, `axle_hir`, `axle_codegen`

> **Snapshot 2026-05-04**. La majorité des items identifiés ont
> depuis été shippés ; le statut courant vit dans
> `.claude/roadmap/remaining.md` et `git log --oneline 7b474dd..`.
> Cette page conserve la synthèse exécutive originale ; le détail
> per-bug a été retiré et reste accessible via `git log` sur ce
> fichier (commit `61fbbb9` carries la version intégrale).

---

## Synthèse exécutive (préservée)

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

## Codes d'erreur — incohérences

Audit pruning shipped 2026-05-05 : the holes (E0007, E0010-E0012,
E0020, E0502/0503/0507, E0517) are now documented in the
`code.rs` module-level doc-comment + the E0001 fourre-tout note.
A future sprint may want to split the generic E0001 into
sub-codes — that's a user-observable change deferred for an
explicit step.

---

## Note pour les futurs auditeurs

La grille de notation chiffrée vit dans `notation-audit-axle.md`
(7 lignes d'historique attendues). Pour ré-évaluer un axe, suivre
la méthodologie là-bas et ajouter une ligne à la table.
