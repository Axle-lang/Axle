# Bugs — Stdlib metadata serde & FFI lockstep — reliquat

**Campagne** : 29 juin 2026. Living état : `.claude/roadmap/bugs.md` §0.05.

## Ouvert

### F1 🟠 (latent) — `generic_body: Option<HirFunction>` embarque le HIR évolutif
`crates/0-base/axle_hir/src/stdlib_metadata/types.rs:385-399` : `generic_body` /
`generic_body_refs` sérialisent un `HirFunction` complet. Le blob `stdlib_meta.bin`
étant du bincode positionnel, tout changement de shape d'`HirFunction` (ou d'un type
transitivement atteignable) change silencieusement le layout on-disk sous le **même**
numéro de schéma. `decode_checked` n'attrape qu'un *ancien* numéro, pas une nouvelle
shape.

Garde partielle posée : test canary `stdlib_metadata_shape_is_pinned_to_schema_version`
(`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs:360`) — un `size_of` épinglé par type
sérialisé, clé au `CURRENT_SCHEMA_VERSION`, rougit sur un changement de taille (rate un
reorder à taille égale).

**Fix complet (différé)** : cesser d'embarquer `HirFunction` en gros — sérialiser
`generic_body` via une struct *export* shallow (même discipline que `HirType`/`HirFunction`
ailleurs), pour que le layout du blob ne dépende que de types déclarés *dans*
`stdlib_metadata`. Ferme le canal de drift entièrement.

### F8 🟠 (latent) — le miroir du lowering d'enum a divergé sur l'overflow de discriminant
`crates/5-stdlib/axle_stdlib/build.rs:777` : `next = disc.wrapping_add(1)`. Un
`Variant = i64::MAX` fait wrapper le suivant à `i64::MIN` sans diagnostic, et le tag
wrappé part dans `stdlib_meta.bin`.

Ce fallback n'est pas le miroir qu'il prétend être : `axle_sema` calcule le même
auto-incrément avec `saturating_add(1)`
(`crates/2-sema/axle_sema/src/hir_builder/type_def/enum_.rs:88`), précisément pour qu'un
`i64::MAX` ne wrappe pas — la variante suivante retombe sur `i64::MAX` et est rapportée
en `duplicate_enum_discriminant`, et un tag hors bornes tire
`enum_discriminant_out_of_range` (`enum_.rs:63-71`). Les deux commentaires affirment
le lock-step ; les deux implémentations le contredisent. Latent tant qu'aucune énum de
la stdlib n'épingle une variante près de la borne, mais c'est exactement la discipline
CONV-007 que la fiche gardait en note : le miroir doit suivre sema, donc
`saturating_add` + le report du diagnostic côté module propriétaire.
