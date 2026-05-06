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

## Codes d'erreur — incohérences toujours ouvertes

Documenter ces trous reste un changement observable utilisateur ;
non shippé pour préserver la stabilité des codes :

- E0007, E0010, E0011, E0012 retirés mais numéros réservés
  (laissés pour ne pas re-numéroter).
- E0517 mentionné dans `.claude/docs/04-SEMA.md` mais absent
  de `crates/axle_sema/src/error/code.rs`.
- E0001 utilisé pour 25+ rules différentes (fourre-tout
  historique).
- E0501-E0508 : E0502, E0503, E0507 skipped (réservés pour des
  règles flow-sensitive non encore landed).

Un futur sprint peut éclater l'usage générique d'E0001 en sous-codes
(ex: E0001 type-mismatch arith → E0030, E0001 deref non-pointer
→ E0031) — proposer comme une étape distincte.

---

## Note pour les futurs auditeurs

La grille de notation chiffrée vit dans `notation-audit-axle.md`
(7 lignes d'historique attendues). Pour ré-évaluer un axe, suivre
la méthodologie là-bas et ajouter une ligne à la table.
