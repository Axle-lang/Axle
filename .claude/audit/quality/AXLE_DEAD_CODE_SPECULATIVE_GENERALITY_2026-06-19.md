# Code mort & généralité spéculative — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : dette technique — basse, mais visible de l'extérieur.

Le gros est fait : sur les quatre helpers spéculatifs, `apply_to_basic` a disparu et
le champ « réservé pour le câblage zext » avec lui. Il reste **un** seul
`#[allow(dead_code)]` dans tout sema+codegen.

---

## 1. Le dernier helper gardé « par symétrie »

`crates/3-codegen/axle_codegen/src/hir_codegen/slot.rs:49` — un `read` conservé pour
la symétrie d'API avec son jumeau vivant. Une symétrie d'API n'a de valeur que
consommée : non appelée, elle est du poids qu'il faut maintenir cohérent avec son
cousin à chaque refonte, et qui ment au lecteur sur ce qui sert. Le retirer coûte une
compilation ; s'il s'avère atteint par un chemin non vu, le compilateur le dira
immédiatement.

## 2. La glue de ré-export (`#[allow(unused_imports)]`)

Une vingtaine de sites, **tous dans `axle_codegen`** (sema n'en a aucun), répartis
sur six fichiers de câblage : `hir_codegen/mod.rs`, `hir_codegen/expr/mod.rs`,
`hir_codegen/expr/leaves/mod.rs`, `hir_codegen/stmt/mod.rs`,
`hir_codegen/alloc/mod.rs`, `hir_codegen/runtime/mod.rs`. Tous des
`pub(crate) use super::{…}` que les modules enfants consomment via `super::Foo` —
un usage indirect que le lint ne crédite pas. Ce n'est **pas** du code mort, c'est
un idiome Rust sain, mais qui ressemble à du mort au premier regard : c'est le
premier `#[allow]` qu'un contributeur externe verra.

Deux gestes, indépendants : documenter le motif une fois (`hir_codegen/expr/mod.rs:36-38`
le fait déjà — les cinq autres peuvent y pointer, et aucun ne le fait), et vérifier
que chaque symbole ré-exporté est encore consommé par au moins un enfant. Les
splits de fichiers successifs en ont probablement rendu quelques-uns inutiles, et
ceux-là se retirent vraiment.

## 3. Le `#[allow(unused_unsafe)]`

Traité dans
[`AXLE_UNSAFE_BLOCK_SAFETY_DISCIPLINE_CODEGEN`](AXLE_UNSAFE_BLOCK_SAFETY_DISCIPLINE_CODEGEN_2026-06-19.md)
§3 — même site, même arbitrage. Il est dans un `#[cfg(test)] mod tests`, donc hors
du périmètre « code mort de production » de cette fiche.
