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

## 1. Les plages de numérotation ne sont documentées nulle part

La numérotation saute par familles (`E00xx` typing/flow, `E02xx` ownership amont,
`E05xx` borrow/move, `E07xx` unsupported/unsafe, `E9999` interne). Les trous sont
**probablement** des réservations, mais rien ne le dit : un contributeur qui alloue un
code ne sait pas s'il peut prendre le premier trou venu ou s'il empiète sur une
famille réservée. `.claude/docs/errors/` est l'endroit où l'écrire — une ligne par
plage, et la règle « un code retiré ne se réutilise pas ».

Cette absence a déjà un coût visible : le catalogue contient des codes qu'aucun site
n'émet plus (`E0022`–`E0025`, retirés avec le mot-clé `abstract`), sans qu'on puisse
distinguer un code retiré d'un code réservé.

## 2. La forme des messages n'est pas homogène

Les factories mélangent les tournures (« cannot X », « X is not allowed », « X
rejected »), la présence du sujet, et la ponctuation finale. Le style guide existe
dans `.claude/docs/errors/` ; c'est un audit de conformité, pas une réécriture. Un
script informationnel — dans l'esprit de `track_hardcoded_strings.sh`, sans gate CI —
listerait les messages qui dévient du patron sans imposer un chantier de masse.
