# Revue coercion de types / casts / widening — `sema`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : correction (un cast erroné = valeur fausse) — moyenne.

Ce qui tient, et qui cadre le constat restant. Le couple `(from, to)` d'un cast est
nommé par sema et transcrit par codegen : `CastKind` porte explicitement `IntToFloat` /
`FloatToInt` / `FloatWidening` / `FloatTruncation` / `Reinterpret` (+ `EnumToInt`) —
`axle_hir/src/ops.rs:82-111`. `return_widening` porte ses tests unitaires
(`hir_passes/return_widening.rs:122-190`). Et l'absorption d'`HirType::Error` par
l'assignabilité est adossée à un invariant exécutable : `axle_hir::program::invariants`
vérifie récursivement qu'aucun `HirType::Error` ne survit dans un programme accepté
(`invariants.rs:189-203`), donc l'absorption ne masque aucun défaut sans qu'un
diagnostic ait tiré.

Reste un seul constat ouvert : la signature elle-même n'est pas un type, et sa garde
tire dans une seule direction.

---

## Reste — la signature des widenings dépend d'un fait de flot

Axle n'a aucun scalaire entier non signé : la non-signature est une **propriété de
flot** (`IndexSignedness::KnownNonNeg`, stampé par `hir_analyses::index_signedness`),
pas un type. Codegen lit ce fait pour choisir `zext` vs `sext`
(`mem/index/gep.rs:162`) et `ULT` vs `SLT` — la table de prédicats de
`loops/range/compare.rs:64-69` en dépend directement, via `both_bounds_nonneg`.

L'asymétrie du risque est ce qui compte : un faux **négatif** (`known_nonneg = false`
sur une valeur toujours positive) est seulement sous-optimal — `sext` d'un positif est
correct. Un faux **positif** est un miscompile : `zext` d'une valeur négative en fait
un grand positif, donc un index hors borne ou une comparaison inversée, sans
diagnostic.

Ce qui reste à faire n'est pas de relire `nonneg.rs` une fois de plus, mais de rendre
la bascule **testable dans la direction risquée**. Toutes les gardes IR existantes
tiennent la moitié *non signée* : `mem/tests.rs:949-1016` prouve
`KnownNonNeg → zext` (et l'absence de `sext`), `axle_cli/tests/integration/nonneg_*.rs`
prouvent le reste non signé — un `known_nonneg` **trop généreux** les rend toutes plus
vertes, jamais rouges. Manque la fixture inverse : une valeur potentiellement négative
atteignant une position d'index / de comparaison, dont on vérifie que l'IR émise porte
`sext` / `SLT`. Et elle doit partir d'une **source `.axle`**, pas d'un HIR construit à
la main : un test qui pose lui-même `IndexSignedness::Signed` prouve seulement que
codegen suit le champ, pas que sema a refusé de le lever. Un test qui n'observerait que
la valeur de sortie passerait tant que la valeur reste positive à l'exécution.
