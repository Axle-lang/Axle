# Qualité des diagnostics & couverture des codes d'erreur — `sema`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : ergonomie compilateur — structurante pour un projet public.

La pauvreté des hints est largement résorbée : les messages passent par `def_error!`,
qui porte le hint dans la déclaration même, et environ deux tiers des factories en
ont un. Le reste n'est plus un défaut de mécanique mais de contenu, code par code.

Le décompte de couverture par `compile_fail` est traité dans
[`tests/AXLE_TEST_COVERAGE_GAPS_FIXTURE_ARCHITECTURE`](../tests/AXLE_TEST_COVERAGE_GAPS_FIXTURE_ARCHITECTURE_2026-06-19.md)
§1, avec la commande qui le recalcule — le chiffre n'est pas recopié ici, où il
rouillerait.

---

## 1. La forme des messages n'est pas homogène

Les factories mélangent les tournures (« cannot X », « X is not allowed », « X
rejected »), la présence du sujet, et la ponctuation finale. Le style guide existe
dans `.claude/docs/errors/` ; c'est un audit de conformité, pas une réécriture. Un
script informationnel — dans l'esprit de `tools/watchdogs/track_hardcoded_strings.sh`,
sans gate CI — listerait les messages qui dévient du patron sans imposer un chantier
de masse. Il n'existe pas : les deux seuls gates voisins,
`tools/watchdogs/check_no_format_in_diag.sh` et `check_no_debug_format_in_diag.sh`,
portent sur la **construction** du message (CONV-008), jamais sur sa tournure.
