# Structure de `hir_builder` et de `hir_codegen` : dossiers, fichiers, doublons

> Snapshot du 11 novembre 2026. Mesures prises sur l'arbre de ce jour ; elles
> dérivent, les mécanismes non. Travail à prendre : ledger `§555`, `§556`, `§558`, `§560`.

## Les deux régions en chiffres

| | `hir_builder` | `hir_codegen` |
|---|---|---|
| Fichiers `.rs` | 280 | 292 |
| Lignes (tests compris) | 64 186 | 60 189 |
| Fichiers avec un module de tests en ligne | 198 sur les deux régions | |
| `mod.rs` de plus de 120 lignes de production | 16 | 6 |
| Bras `_ =>` en production | 201 | 33 |
| Chaînes `else if` | 19 | 15 |

## 1. `mod.rs` qui portent de la logique (CONV-019)

Vingt-deux fichiers. Les plus lourds, en lignes de production :

| Fichier | Lignes | Ce qu'il porte en plus du câblage |
|---|---|---|
| `hir_builder/expr/mod.rs` | 380 | le dispatch de toute expression AST |
| `hir_codegen/loops/mod.rs` | 347 | l'émission commune des boucles |
| `hir_builder/synth_dtor/mod.rs` | 322 | la synthèse des destructeurs |
| `hir_builder/function/mod.rs` | 304 | le lowering d'une fonction |
| `hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs` | 292 | le boxing de trait |
| `hir_builder/synthesis/mod.rs` | 273 | |
| `hir_builder/expr/ctrl/match_expr/mod.rs` | 265 | |
| `hir_codegen/ops/mod.rs` | 259 | |
| `hir_builder/stdlib_class/instantiate/fuse_entries/mod.rs` | 255 | |
| `hir_builder/types/mod.rs` | 243 | |
| `hir_builder/passes/mod.rs` | 229 | |
| `hir_codegen/assignment/mod.rs`, `hir_builder/expr/assignment/mod.rs` | 220 chacun | |

Les dix autres vont de 207 à 140 lignes (`builtins`, `bounds`, `hir_codegen/mod.rs`,
`stmt`, `visibility`, les deux `vector_builtins`, `int_eval`, `type_def`).

Remède mécanique : le contenu descend dans un fichier nommé pour ce qu'il fait
(`expr/dispatch.rs`, `loops/shared.rs`, `synth_dtor/synthesize.rs`), le `mod.rs`
garde `mod` et `pub use`. Aucun comportement ne bouge ; `assignment/mod.rs` et
`mem/index/*` sont dans la liste blanche de `kind-match-outside-dispatcher`, donc
le déplacement d'un dispatcher met cette liste à jour dans le même commit.

## 2. Les tests en ligne noient la production

Le plafond de 450 lignes ne compte que la production, donc ces fichiers passent le
lint tout en étant illisibles à l'ouverture :

| Fichier | Production | Total |
|---|---|---|
| `hir_codegen/optimization/attrs/runtime_attrs/plan.rs` | 216 | 2 280 |
| `hir_codegen/builtins/mod.rs` | 207 | 1 079 |
| `hir_builder/expr/mem/collections.rs` | 345 | 917 |
| `hir_builder/stdlib_class/synthesize.rs` | 403 | 868 |
| `hir_builder/expr/ctrl/match_expr/mod.rs` | 265 | 865 |
| `hir_builder/passes/global_const_eval.rs` | 314 | 857 |
| `hir_builder/synth_dtor/mod.rs` | 322 | 852 |
| `hir_codegen/expr/casts.rs` | 302 | 797 |
| `hir_builder/expr/coerce/type_ops.rs` | 273 | 731 |
| `hir_codegen/concurrency/discard.rs` | 229 | 594 |
| `hir_builder/expr/coerce/string_concat.rs` | 226 | 588 |
| `hir_codegen/builtins/sortkey.rs` | 231 | 555 |

Règle proposée : au-delà de 300 lignes de tests, le module de tests devient un
fichier frère `<nom>/tests.rs` (le motif existe déjà : `mem/tests.rs`,
`assignment/tests.rs`, `ops/tests.rs`). Les tests ne sont pas touchés, seulement
déplacés.

Symptôme lié : les fabriques de fixtures sont réécrites dans chaque module de
tests. `fn sp` existe 64 fois (50 + 14), `fn int` / `int_lit` 32 fois, `fn lit` 5,
`fn main` 19. Un module `test_support` par crate, avec `sp()`, `int(v)`,
`local(id)`, `function(name, body)`, supprime ces copies et les
`HirNodeId::new(0)` / `Span::dummy()` qui vont avec.

## 3. Dossiers trop larges ou mal nommés

| Dossier | Fichiers directs | Constat | Coupe proposée |
|---|---|---|---|
| `hir_builder/passes` | 23 | « passes » ne dit rien : cohabitent le pré-enregistrement (`preregister_*`, `register_refusals`, `declared_bindings`), les constantes globales (sept fichiers `global_const*` / `folded_const`), trois contrôles (`annotation_check`, `inheritance_check`, `native_symbol_collision`), le filtre `@target`, les `use` (`use_tree`, `xcrate`) | `preregister/`, `globals/`, `checks/`, et les `use` dans un dossier `imports/` ; `annotation_check` rejoint `annotation/` |
| `hir_codegen/concurrency` | 23 | lancement (`spawn*`, `thunk*`, `args_block`, `refused_launch`), jointure (`join_*`), remise du résultat (`handover`, `handed_release`, `discard`, `drop_table`, `array_drop`), coroutines (`await_op`, `coro_create`) | `spawn/`, `join/`, `handover/`, `coroutine/` |
| `hir_codegen/expr` | 22 directs | trois fichiers `match_*`, les appels (`calls`, `args`, `super_call`, `trait_dispatch`, `fn_value`), les conversions | `match_/`, `calls/` ; `leaves/` existe déjà |
| `hir_builder/type_def` | 19 | sept fichiers `trait_*`, quatre `class*`, deux `layout*` | `trait_/`, `class/`, `layout/` |
| `hir_builder/stdlib_class` | 17 + 18 dans `instantiate/` | deux sujets sous un nom qui n'en dit qu'un : la synthèse des classes de la stdlib depuis ses métadonnées (`synthesize*`, `native_fn`, `handle_verdict`, `register*`) et la monomorphisation de **toute** classe générique, utilisateur comprise (`generic_template`, `abstract_instances`, `instantiate/`) | `stdlib_class/` garde la synthèse ; `generics/` reçoit le gabarit, l'instanciation et la fabrication des symboles |
| `hir_builder/expr` | 110 fichiers, 24 308 lignes, dont 53 sous `dispatch/` | `dispatch/` contient les appels, la concurrence et les intrinsèques : ce n'est pas du dispatch | `expr/calls/` au premier niveau ; `access_grp` → `access` |
| Racine de `hir_builder` | `api.rs` (473), `scope.rs` (327), `rebound.rs` (286), `module_key.rs`, `declaration_visitor.rs` | cinq fichiers sans dossier | `api.rs` → `pipeline/` ; `scope.rs`, `rebound.rs` → `ctx/` ou `narrowing/` |
| `hir_codegen/optimization` | 36 | `attrs/runtime_attrs/plan.rs` est une table de données | la table reste, ses tests sortent (section 2) |

Deux `vector_builtins` existent (un par crate), ce qui est correct : même taxonomie
des deux côtés. C'est le modèle à suivre pour le reste — un construit du langage a
le même nom de dossier dans `hir_builder` et dans `hir_codegen`. Aujourd'hui :

| Construit | `hir_builder` | `hir_codegen` |
|---|---|---|
| allocation | `expr/mem/` | `alloc/` + `aggregates/` |
| accès | `expr/access_grp/` | `mem/` |
| contrôle | `expr/ctrl/` + `stmt/` | `stmt/` + `loops/` + `exit/` |
| appels | `expr/dispatch/calls/` | `expr/` |

## 4. Noms écrits en dur dans le lowering (`§556`)

| Site | Littéraux | Devrait être |
|---|---|---|
| `expr/dispatch/calls/intrinsics/vector_builtins/mod.rs` | 25 noms (`"splat"`, `"fma"`, `"movemask"`, `"withLane"`, …) dans un `match` | une table `VectorOp::from_surface_name` à côté de `VectorOp`, lue aussi par le LSP et la doc générée |
| `types/names.rs` | les noms d'éléments vectoriels (`"i8"`, …) | idem, sur `VectorElem` |
| `expr/leaves/scoped_path.rs`, `passes/target_filter.rs` | `"os"`, `"arch"`, `"feature"`, chacun deux fois | constantes d'axe partagées (les valeurs le sont déjà : `OS`, `ARCH`) |
| `expr/dispatch/calls/method.rs` | `method == "concat"` | une constante de surface à côté de `array_concat` |
| `stdlib_class/instantiate/method_clone.rs` | `rebrand_user_class_symbol` et `parse_stdlib_method_symbol` découpent des symboles par `strip_prefix` / `find("_Class_")` | le symbole se **construit** depuis ses parties (`stem`, classe, méthode) conservées sur la fonction, il ne se re-parse pas ; une classe dont le nom contient celui d'une autre fait mentir `find` |
| `safe_nav.rs`, `free_fn.rs`, `fuse_entries` | `"safe$recv$…"`, `"…$mono…"`, `"…::Entry"` | fabriques nommées dans un module `synth_names`, comme `labels/` côté codegen |

### Peleurs de type réécrits (`§560`)

`axle_hir::ty::peel` porte la famille canonique. Trois copies locales vivent dans
`hir_builder` : deux `peel_user_id` homonymes qui n'enlèvent pas les mêmes couches
(`type_def/trait_default_metadata.rs`, `expr/ctrl/match_expr/pattern_variant.rs`)
et `types/resolve_ctx.rs::peel_class_owner`. Elles deviennent des méthodes de
`HirType`, nommées pour ce qu'elles pèlent.

## 5. Bras `_ =>` dans le lowering

201 en production. La plupart portent sur `HirType` ou sur un sous-ensemble d'AST
où le défaut est légitime (« toute autre expression n'est pas un littéral »). Ceux
à relire en premier parce qu'ils filtrent des variantes HIR dans une marche écrite
à la main :

- `stdlib_class/instantiate/fuse_entries/{mod.rs,rewrite.rs}` (10 bras) : la
  réécriture clé/valeur → entrées reconnaît `Local`, `Field`, `Index`,
  `Assign(Index)` et laisse passer tout le reste. Une nouvelle forme d'accès
  (un `SafeField`, un `ArrayLen`) à un des deux tableaux fusionnés n'est pas
  réécrite et ne casse rien à la compilation. Le même fichier fabrique deux
  `HirNodeId::new(0)` comme bouche-trous de `mem::replace` ; ils sont écrasés
  ensuite, mais un id zéro en production est un piège connu.
- `expr/dispatch/calls/traits/trait_dispatch.rs` (7), `type_def/enum_.rs` (6),
  `expr/access_grp/lvalue.rs` (5).

## 6. Algorithmique

| Site | Coût | Remède |
|---|---|---|
| `read::class::has_subclass` | balaie toutes les définitions de type à chaque appel | l'ensemble des bases, calculé une fois dans `TypeIndices` |
| `InstantiationKey::of` | `format!("{args:?}")` à chaque recherche de cache | déjà au ledger (`§398`) |
| `method_clone` | clone le `HirFunction` gabarit entier avant substitution | une marche qui construit le clone substitué en une passe |

## Ordre conseillé

1. Sortir les modules de tests géants (section 2) : aucun risque, gain de lecture immédiat.
2. Vider les `mod.rs` (section 1).
3. Les tables de noms (section 4), en commençant par `VectorOp`.
4. Les renommages de dossiers (section 3), un dossier par commit, `axle_doccheck` et la liste blanche du lint dans le même commit.
