# Recomputation & complexité algorithmique — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : performance + cohérence (un recalcul est une occasion de divergence).

Le double calcul de `build_lookup_tables` est fermé : `OwnershipFacts`
(`hir_shared/ownership_facts.rs`) est construit une fois et lu par `escape` comme par
`drop_insertion`. Les scans linéaires `iter().find` restent hors chemin chaud, et le
volume de `.clone()` reste un sujet à profiler, pas à micro-optimiser à l'aveugle —
`axle build --timings` chronomètre déjà chaque passe, donc la mesure précède l'action.

---

## 1. Le fallback nominal de `TypeIndices` est quadratique

`axle_hir/src/query/indices.rs` — pour chaque classe **sans** `HirFunctionKind::Constructor`,
la construction cherche son ctor puis son dtor par un `program.functions.iter().find(…)`
sur le nom qualifié. Deux scans linéaires par classe : `O(C × F)` pour les `C` classes
qui tombent dans ce repli, alors que la doc du type annonce `O(T + F)`.

Le coût ne se déclenche pas toujours (une classe portant un `Constructor`-kind saute le
repli), ce qui est précisément ce qui le rend facile à ne jamais mesurer : il dépend de
*comment* les ctors ont été enregistrés, pas de la taille du programme.

Correction isolée, sans coordination : pré-indexer les fonctions par nom en un passage
(`HashMap<&str, FunctionId>`) et faire du repli un lookup O(1). Le gain profite à tous
les appelants, y compris codegen qui garde son propre calcul.

## 2. `TypeIndices::compute` est recalculé trois fois en sema

`zero_init`, `exception_check` et `drop_insertion` reconstruisent chacun la même
projection. Entre le premier et le dernier, aucune passe ne touche la table des types
ni les signatures — les passes intermédiaires réécrivent des *corps*. Le quatrième
calcul (codegen) est légitime : autre crate, autre programme.

La cible est un index sema calculé **une fois après `synth_dtor`** (donc après que les
destructeurs synthétiques ont un `FunctionId`) et lu ensuite. La fraîcheur est la seule
contrainte réelle : calculé trop tôt, il manque les dtors synthétisés.

Au-delà du temps gagné, l'intérêt est la cohérence : trois calculs de la même relation
sont trois occasions qu'une divergence s'installe sans que rien ne la signale.
