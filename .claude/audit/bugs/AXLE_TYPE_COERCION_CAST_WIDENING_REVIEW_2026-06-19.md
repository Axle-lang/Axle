# Revue coercion de types / casts / widening — `sema`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : correction (un cast erroné = valeur fausse) — moyenne.

Trois des cinq constats sont fermés. `CastKind` couvre désormais explicitement
`IntToFloat` / `FloatToInt` / `FloatWidening` / `FloatTruncation` / `Reinterpret`
(+ `EnumToInt`), donc le couple `(from, to)` est nommé par sema et transcrit par
codegen au lieu d'être re-décidé en aval. `return_widening` a ses tests unitaires.
Et l'absorption d'`HirType::Error` par l'assignabilité est adossée à un invariant
exécutable : `axle_hir::program::invariants` vérifie récursivement qu'aucun
`HirType::Error` ne survit dans un programme accepté, donc l'absorption ne peut plus
masquer un défaut sans qu'un diagnostic ait tiré.

---

## Reste — la signature des widenings dépend d'un fait de flot

Axle n'a aucun scalaire entier non signé : la non-signature est une **propriété de
flot** (`index_signedness` stampe `known_nonneg`), pas un type. Codegen lit ce fait
pour choisir `zext` vs `sext` et `ULT` vs `SLT` — la table de prédicats de
`loops/range/compare.rs` en dépend directement.

L'asymétrie du risque est ce qui compte : un faux **négatif** (`known_nonneg = false`
sur une valeur toujours positive) est seulement sous-optimal — `sext` d'un positif est
correct. Un faux **positif** est un miscompile : `zext` d'une valeur négative en fait
un grand positif, donc un index hors borne ou une comparaison inversée, sans
diagnostic.

Ce qui reste à faire n'est pas de relire `nonneg.rs` une fois de plus, mais de rendre
la bascule **testable** : une fixture où une valeur potentiellement négative atteint
une position d'index / de comparaison, et dont on vérifie que l'IR émise porte
`sext` / `SLT`. C'est le seul test qui attrape un `known_nonneg` trop généreux — un
test qui n'observerait que la valeur de sortie passerait tant que la valeur reste
positive à l'exécution.
