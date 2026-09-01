# Hygiène des casts Rust & conversions entières — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : robustesse (troncation silencieuse) — basse à moyenne.

Ce rapport n'a jamais été une liste de bugs, c'est un **tri**, et le tri reste à faire.
Les décomptes de la campagne ne sont pas recopiés ici : ils ont doublé depuis et ils
rouilleront encore. La proportion, elle, n'a pas bougé — la grande majorité des
`as usize` sont des `Id.0 as usize` bénins.

---

## Famille 1 — `Id.0 as usize` : ne rien changer, sauf pour la lisibilité

Un `FunctionId.0` / `TypeId.0` / `LocalId.0` rentre toujours dans un `usize` : ces ids
sont mintés séquentiellement et bornés bien avant la limite. Aucune correction.

Le gain possible est de type, pas de sûreté : indexer les tables par l'id lui-même
(`impl Index<FunctionId> for …`) ferait lire `program.functions[fid]` au lieu de
`program.functions[fid.0 as usize]`, et rendrait **impossible** d'indexer une table
avec le mauvais genre d'id — ce que le newtype (CONV-016) protège partout ailleurs et
que le `.0` rouvre à chaque site.

## Famille 2 — `len()` / `count` vers un type plus étroit

C'est là que la troncation est réelle. Pour chaque site : soit `try_from` avec un
échec explicite, soit une justification qui **nomme la borne** — le dépôt centralise
déjà ses seuils dans `axle_common::limits`, donc la justification a un endroit où
pointer plutôt que d'affirmer « ça ne peut pas arriver ».

## Famille 3 — littéral source vers un type étroit

Un `IntLiteral(i64)` casté vers un type < 64 bits doit être **précédé** du check
`int_eval::limits::fits`, sinon une valeur écrite par l'utilisateur est tronquée sans
diagnostic. `fits` (`crates/2-sema/axle_sema/src/hir_builder/int_eval/limits.rs:24`)
et `signed_range_of` (`:15`) ne sont plus des tables mais deux one-liners au-dessus
d'`axle_common::IntKind` — c'est là, dans `crates/0-base/axle_common/src/int_kind.rs`,
que l'exhaustivité est gardée par le compilateur. La garantie tient, à une autre
adresse ; ce qui reste à confirmer, c'est que tous les sites de cast passent bien
par elle.

## Hôtes 32-bit

Sur un hôte 32 bits, `usize` fait 32 bits et un `u64 as usize` tronque. Le dépôt
tranche déjà partiellement : `axle_runtime` porte un `compile_error!`
(`src/exception/native_throw.rs:204-205`, seul du workspace) sur toute cible
non-64-bit. Le reste du workspace n'a pas cette garde, et `refactor.md` §6.6 note que
le support 32-bit demanderait un balayage de cibles.

La décision la moins chère est de **déclarer** le support 64-bit uniquement, une fois,
et de le verrouiller par la même assertion de compilation dans les crates concernés.
Un support déclaré et gardé vaut mieux qu'un support supposé et non testé — et cela
ferme la question pour tous les sites de la famille 2 d'un coup.
