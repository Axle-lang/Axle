# 01 — L'état actuel des annotations dans Axle

> **Inventaire d'origine** : 26 juin 2026 · **Re-vérifié contre l'arbre le 9 août 2026.**
> Les numéros de ligne de la version d'origine ont été retirés : ils avaient tous glissé,
> et un `fichier:ligne` faux coûte plus qu'il ne situe. Les chemins de fichier, eux, sont
> à jour. Les décomptes qui rouillent sont remplacés par la commande qui les recalcule.

Le constat de fond est inchangé : trois mécanismes disjoints transportent le même
concept, et aucun ne partage une ligne de code avec les autres.

---

## 1. Mécanisme (A) — les annotations de surface, un chemin par nom

Le modèle AST est commun, et c'est la seule chose qui l'est. Le parseur produit
uniformément un `Annotation { name, args, span }`, attaché à `Declaration.annotations` et
à `StructDecl` / `StructField.annotations`. À partir de là, chaque nom prend un chemin
distinct.

**`@derive` — le bon motif.** `axle_parser/src/declarations/derive/mod.rs` tient une table
`DERIVABLES` nom → synthétiseur : ajouter un derivable, c'est une ligne et un fichier.
C'est exactement la forme cible — mais isolée au parseur, limitée à `@derive`, et
désucrée immédiatement, si bien que l'annotation ne survit pas.

**`@link_name` — comparaison de chaîne en sema.** `hir_builder/function/mod.rs` teste
`a.name != "link_name"` sur un littéral, et sa validation du cas « présent mais
malformé » vit dans un enum `LinkName` local à ce module. Le champ qu'elle stampe a un
second écrivain — `hir_builder/pipeline/front.rs::stamp_crate_symbols` y pose le symbole
mangé de crate pour toute fonction qui n'en porte pas déjà un — donc le champ ne dit pas
d'où vient le symbole qu'il transporte.

**`@fast` / `@strict`, `@upsert`, `@target`, `@packed` — un résolveur chacun.**
`hir_builder/function/fp_mode.rs` compare `a.name.as_str()` à `"fast"` / `"strict"`,
`hir_builder/function/upsert_role.rs` à un `const UPSERT` local,
`hir_builder/passes/target_filter.rs` à un `const TARGET_ANNOTATION` local, et
`hir_builder/type_def/layout_decl.rs` passe par `axle_ast::has_marker` avec la constante
`axle_ast::PACKED`. `hir_builder/function/declared.rs` réunit les deux premiers en un
point d'appel — un embryon de registre, sans schéma, sans validation de cible, et dont
`@link_name` est explicitement exclu (une méthode tire son symbole du mangling de classe).

**`@vectorize` / `@unroll` — un enum recopié couche par couche.**
`axle_common::vectorize::VectorizeHint` traverse dix-sept fichiers (`grep -rl VectorizeHint
crates/`), parsé, porté en champ AST, recopié en champ HIR, lu en codegen, plus une
analyse `loop_unroll` qui en infère d'autres. Un attribut = un type plus N copies
manuelles à travers les couches.

**Tout le reste — abandonné.** La documentation dit que les noms inconnus sont « portés
silencieusement » ; en pratique, après la conversion de fonction — qui ne lit que
les noms qu'un résolveur épèle en dur — la `Vec<Annotation>` de la déclaration n'est ni
relue ni stockée : elle
tombe avec l'AST. Aucune annotation utilisateur ne survit au lowering. `@deprecated`,
`@cfg`, `@Entity`, `@Column`, `@Test` sont des no-op invisibles.

## 2. Mécanisme (B) — les faits compilateur, un champ chacun

Les faits internes (inline, cold, pureté, terminaison, `fp_mode`, intrinsic…) sont
conceptuellement des annotations : un nom, un fait attaché à une fonction. Chacun est un
champ dédié de `HirFunction` — la cinquantaine de champs publics de
`axle_hir/src/program/function.rs`, dont une quinzaine sont des sorties d'analyse — avec
sa passe qui le stampe et son site codegen qui le lit.

**Ce qui a changé depuis la campagne, et qui retire une part du grief.** Le bookkeeping
`analyses_run` n'est plus recopié à la main : `hir_analyses/schedule.rs` est une table où
chaque ligne déclare son label, ses `requires`, son point d'entrée et **le bit que son
`on_ran` bascule**. L'ordre n'est plus de la prose commentée mais une donnée validée, et
la table est exécutée par le scheduler L0 `axle_sema_kernel::pass::Pipeline`. Ajouter une
analyse ne demande plus de penser au flip.

Ce qui reste du grief, et qui est le vrai : **un fait est toujours un champ hardcodé**.
La table dit *quand* une analyse tourne ; elle ne dit rien de *ce qu'elle stampe*. Deux
briques voisines sont apparues et devraient être absorbées plutôt que doublées —
`axle_hir::verdict::*` regroupe des faits jadis épars, et `Stamped<T>` porte
`{ value, by: PassId, why: Reason }`, c'est-à-dire la provenance qu'un attribut de fait
devrait offrir.

## 3. Mécanisme (C) — les annotations de champ et de classe, inexistantes

`HirField` porte un nom, un type, un span et une visibilité — pas d'attributs. Le variant
`HirTypeDef::Class` n'a pas davantage de liste d'annotations. L'AST, lui, les a : elles
sont donc parsées, validées par personne, et jetées au lowering.

La conséquence est structurelle, pas cosmétique : il est impossible d'écrire
`@Column("user_id") id : i64` et de retrouver `"user_id"` plus tard, parce que
l'information n'a aucun support dans le HIR. C'est le manque le plus large vis-à-vis de ce
que la campagne visait — voir quels champs portent quelles annotations, construire des
objets par réflexion.

## 4. Les états illégaux que rien n'empêche

| # | État représentable | Conséquence |
|---|---|---|
| I-1 | une annotation sur une cible illégale (`@vectorize` sur une `fn`) n'est rejetée que si un chemin ad hoc la regarde | une annotation utilisateur qui « ne fait rien », sans diagnostic — le pire piège d'ergonomie |
| I-2 | la validation du `@link_name` malformé vit dans un enum local à `function/mod.rs` | non réutilisable : la prochaine annotation réinventera sa détection du malformé |
| I-3 | un bit `analyses_run` lu avant que la passe ait tourné vaut `false`, indistinguable de « analysé et négatif » | conservatisme correct mais non typé — c'est la même polarité qui, côté `may_throw`, fait sauter un poll d'exception |
| I-4 | la seule paire contradictoire conciliée (`@fast` + `@strict` → E0001) l'est dans un résolveur dédié, `function/fp_mode.rs`, pas dans un schéma | la prochaine paire réinventera sa détection, ou ne sera pas détectée |
| I-5 | une annotation de champ est perdue | réflexion et ORM impossibles |

Un registre les ferme par construction : la validation de cible, d'arguments et de
conflits vit dans un schéma unique, un seul résolveur la fait tourner, et l'absence
d'analyse devient un `Option` typé plutôt qu'un `false` ambigu.

## 5. Ce que chaque constat coûte

| Constat | Coût aujourd'hui |
|---|---|
| un chemin par annotation | toute nouvelle annotation doit choisir lequel réinventer |
| noms en littéraux (`"link_name"`) | une typo est silencieuse, aucune SSOT |
| `VectorizeHint` sur dix-sept fichiers | un hint se propage à la main de couche en couche |
| le reste abandonné | des features utilisateur entières sont inexprimables |
| un fait = un champ hardcodé | l'ajout touche le HIR, la passe, le lecteur codegen |
| aucun stockage sur champ / classe | réflexion et ORM structurellement impossibles |
| I-1…I-5 | diagnostics manquants, polarités fragiles |
