# Recomputation & complexité algorithmique — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 31 août 2026.**
> **Sévérité** : performance + cohérence (un recalcul est une occasion de divergence).

Les scans linéaires `iter().find` restent hors chemin chaud, et le volume de `.clone()`
reste un sujet à profiler, pas à micro-optimiser à l'aveugle — `axle build --timings`
(`cli_args.rs:118`, moteur `axle_cli/src/pipeline/profiling.rs:19`) chronomètre déjà
chaque passe, donc la mesure précède l'action.

---

## 1. `TypeIndices::compute` est recalculé cinq fois en sema

`axle_hir/src/query/indices.rs:110` — la construction elle-même est linéaire : le repli
nominal passe par un index de noms bâti une fois (`program.fn_id_by_name()`) et fait deux
lookups O(1) par classe, la passe par `HirFunctionKind` (`:79-103`) traitant d'abord les
ctors/dtors correctement typés. Le commentaire du site nomme la forme
`functions.iter().find(…)` comme le seul endroit du build qui croîtrait
quadratiquement, et dit pourquoi elle est écartée.

Le coût est la **répétition** : cinq sites sema reconstruisent la même projection —
`hir_analyses/zero_init.rs:32`, `hir_checks/exception_check.rs:55`,
`hir_checks/ctor_field_init/no_constructor.rs:24`,
`hir_passes/drop_insertion/mod.rs:305` et `drop_insertion/collectors.rs:895`. Entre le
premier et le dernier, aucune passe ne touche la table des types ni les signatures — les
passes intermédiaires réécrivent des *corps*. Le sixième calcul (codegen,
`hir_codegen/ctx/program_codegen.rs:399`) est légitime : autre crate, autre programme.

La cible est un index sema calculé **une fois après `synth_dtor`** (donc après que les
destructeurs synthétiques ont un `FunctionId`) et lu ensuite. La fraîcheur est la seule
contrainte réelle : calculé trop tôt, il manque les dtors synthétisés.

Au-delà du temps gagné, l'intérêt est la cohérence : cinq calculs de la même relation
sont cinq occasions qu'une divergence s'installe sans que rien ne la signale.

## 2. `OwnershipFacts` est reconstruit à chaque consommateur

`axle_hir_facts/src/ownership/retention.rs` — `OwnershipFacts::build` est appelé par
**neuf** sites de production, dont deux dans la seule passe `escape`
(`hir_passes/escape/mod.rs:109` et `:124`) : `container_acquire.rs:67`,
`field_reclaim/mod.rs:41`, `drop_insertion/mod.rs:315`,
`hir_analyses/ffi_string_ownership/facts.rs:49`, `hir_analyses/thread_locality/mod.rs:84`,
`hir_analyses/returns_owned_string.rs:57`.

C'est la même forme que §1, sur une projection plus lourde (résolution d'ownership de
callee, tables `ctor_ownership` / `ctor_retains_arg`), et le même remède : construire une
fois après la dernière passe qui change une signature, puis lire. La contrainte de
fraîcheur est identique et c'est elle qui doit dicter le point de calcul.
