# Bugs — Stdlib metadata serde & FFI lockstep — reliquat

Fixed items removed. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert

### F1 🟠 (latent) — `generic_body: Option<HirFunction>` embarque le HIR évolutif
`crates/axle_hir/src/stdlib_metadata/types.rs` : `generic_body` / `generic_body_refs`
sérialisent un `HirFunction` complet. Le blob `stdlib_meta.bin` étant du bincode
positionnel, tout changement de shape d'`HirFunction` (ou d'un type transitivement
atteignable) change silencieusement le layout on-disk sous le **même** numéro de
schéma. `decode_checked` n'attrape qu'un *ancien* numéro, pas une nouvelle shape.

Garde partielle posée : test canary `stdlib_metadata_shape_is_pinned_to_schema_version`
(`crates/axle_stdlib/tests/ffi_symbols.rs`) — un `size_of` épinglé par type sérialisé,
clé au `CURRENT_SCHEMA_VERSION`, rougit sur un changement de taille (rate un reorder à
taille égale).

**Fix complet (différé)** : cesser d'embarquer `HirFunction` en gros — sérialiser
`generic_body` via une struct *export* shallow (même discipline que `HirType`/`HirFunction`
ailleurs), pour que le layout du blob ne dépende que de types déclarés *dans*
`stdlib_metadata`. Ferme le canal de drift entièrement.

### F8 🟡 (intentionnel, note) — wrap `i64` silencieux sur auto-incrément de discriminant
`crates/axle_stdlib/build.rs` `eval_enum_discriminant` : `next = disc.wrapping_add(1)`.
Un `Variant = i64::MAX` fait wrapper le suivant à `i64::MIN` sans diagnostic. **Voulu** :
miroir exact du lowering d'enum de `axle_sema` (un enum cross-module synthétisé porte les
mêmes tags). Si sema gagne un jour un diagnostic d'overflow de discriminant, ce miroir doit
suivre (discipline CONV-007). Conservé comme note, pas un bug.
