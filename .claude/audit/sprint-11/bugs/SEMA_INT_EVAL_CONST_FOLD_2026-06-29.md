# Bugs — Éval int & const-fold — reliquat

S2-1/S2-2/S2-3/S4-1 + S3-1 fixés. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert

### S3-2 (négligeable) — discriminant d'enum const-évalué en i64, pas à la largeur du backing
`crates/axle_sema/src/hir_builder/type_def/enum_.rs` (`eval_const_int` / `apply_bin`) : les
discriminants explicites sont évalués **en i64** puis validés par `limits::fits(&backing)`, et
le shift est borné à 64 bits, pas à la largeur du backing. Comme le discriminant *est* la
constante gravée dans le tag, il n'y a **pas de divergence d'exécution** — seulement une
sémantique de spec non explicitée (« calcul i64 puis fit » vs « wrap au backing »).

**Fix** : aligner sur la politique width-aware de `try_eval` (déjà appliquée à `int_eval`), ou
documenter explicitement dans `enum_.rs` que les discriminants sont évalués en i64 puis bornés
par `fits(backing)`. Impact propre faible.
