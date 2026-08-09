# Duplication & extraction de helpers / macros — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : dette technique — basse.

Six des sept constats sont livrés (par la route prévue ou par une meilleure) :
le registre de checks est devenu une **table de données** (`pipeline/checks_schedule.rs`,
`PassEntry { label, requires, gate, run, on_ran }`) exécutée par le scheduler L0
`axle_sema_kernel::pass::Schedule`, ce qui supprime les 15 `impl HirCheck` et le
`match as_str` d'un coup ; les analyses ont la leur (`hir_analyses/schedule.rs`),
dont le hook `on_ran` porte le flip `analyses_run` que la macro proposée devait
intégrer ; `build_lookup_tables` a disparu au profit d'`OwnershipFacts` partagé ;
`(else_block, else_if)` est devenu `else_arm: Option<HirElse>` ; `If`/`Ternary` sont
fusionnés ; `HashMap<TypeId, ()>` n'existe plus.

---

## Reste — le data clump des signatures longues

Quatre `#[allow(clippy::too_many_arguments)]` subsistent en production sema+codegen.
Le site le plus cité par le rapport d'origine, `emit_range_compare`, est **fait** : il
prend un `RangeCompare<'ctx, 'a>` et ses deux arguments tiennent la ligne.

Les autres suivent le même remède : quand ≥ 3 arguments décrivent **une seule notion**
qui voyage ensemble d'appel en appel, cette notion mérite un type nommé
(`XxxPlan` / `XxxSpec` / `XxxLayout`, CONV-014) plutôt qu'un aplatissement positionnel
que le prochain lecteur devra ré-associer mentalement. Le gain n'est pas le nombre de
lignes, c'est l'inversion d'arguments rendue impossible.

Repérage : `grep -rn "too_many_arguments" crates/2-sema crates/3-codegen`.
