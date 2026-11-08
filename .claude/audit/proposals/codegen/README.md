# `codegen/` — `axle_codegen` : reliquats et dispatch de trait

Quatre plans, tous **viables** et indépendants. Trois sont des reliquats de la règle
« sema décide, codegen transcrit » ; un seul change une forme émise.

| Fichier | Objet | Statut |
|---|---|---|
| [`coverage-gap-hardening.md`](coverage-gap-hardening.md) | deux canaux d'échec silencieux : plages nullables, largeur d'`array_storage` | **viable** — deux corrections locales (un `peel_nullable`, un `debug_assert!`) |
| [`codegen-transcriber-residue.md`](codegen-transcriber-residue.md) | alias de compatibilité `#[allow(unused_imports)]`, `coerce_numeric`, `LoopShape` | **viable** — les deux blocs d'alias et les appelants de `coerce_numeric` sont toujours là |
| [`codegen-unwind-consolidation.md`](codegen-unwind-consolidation.md) | reliquat de la chaîne d'unwind ordonnée : `return` et `throw` lisent la même liste, la sortie de boucle recopie son ordre à la main | **viable, réduit** |
| [`trait-global-vtables.md`](trait-global-vtables.md) | remplacer le `switch` de dispatch de trait par un tableau de vtables global | **viable, gain borné** — le tag RTTI est un hash sparse : un tableau indexé par tag n'a pas de taille |

## Ordre de reprise

`coverage-gap-hardening` (le plus petit, aucun risque) → `codegen-transcriber-residue` →
`codegen-unwind-consolidation` → `trait-global-vtables` (le seul à changer l'IR émis, donc le seul
à exiger une mesure avant et après).

## Ce qui les relie à `resource-audit/`

Aucun de ces plans ne touche la mesure. Mais `codegen-unwind-consolidation` précise l'ordre du
teardown, que l'analyse de ressources lit pour savoir *quand* un bloc est libéré sur un chemin de
`throw` ([`../resource-audit/03-analyse-statique.md`](../resource-audit/03-analyse-statique.md), règle `throw` / `catch`).
