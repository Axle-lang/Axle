# Audit — `axle_hir` cœur & racine (NodeId/newtypes, naming, API publique, doc)

**Thématique** : fichiers de tête de `axle_hir` — `lib.rs`, `ids.rs`,
`naming.rs`, et les `.rs` racine (`analysis.rs`, `array_fill.rs`,
`builtins.rs`, `control_flow.rs`, `indices.rs`, `ops.rs`, `pattern.rs`,
`span_index.rs`). Focus : typage des identifiants (CONV-016), constantes
de nommage / mangling dtor (CONV-005/007), API publique, doc `//!`,
états illégaux représentables, lacunes de tests.

**Sévérité dominante** : S3 (dette / convention / doc-drift). Aucun
problème de sûreté mémoire (`unsafe`, deref, cast ptr, GEP, alloc/free)
dans ce périmètre — ce crate est de la donnée L1 pure, aucun `unsafe`,
aucun pointeur brut, aucun `panic!`/`unwrap`/`expect` en prod. C'est
SAIN et il ne faut rien « durcir » de ce côté.

**Risque de régression des corrections proposées** : très faible. Tout
est iso-sémantique (doc, suppression de code mort réellement inatteint,
tests additifs). Aucune des corrections ne touche un chemin de
compilation observable.

---

## Constat de calibrage (ce qui est sain — à ne pas « corriger »)

- **CONV-016 (newtypes d'ID)** : INTÉGRALEMENT respecté. Tous les ID
  (`CrateId`, `TypeId`, `LocalId`, `ParamId`, `FunctionId`, `MethodId`,
  `HirNodeId`, `StringId`, `ArenaId`, `BuiltinId`, `ImportId`,
  `LambdaId`, `GlobalId`) sont des newtypes `struct X(pub u32)`. Les
  seuls `u32` nus dans des signatures (`naming::async_pend_field_name`,
  `string_temp_name`, `fallback_local_label`, …) prennent un `u32`
  *pour formater un label texte* — ce n'est pas un identifiant traversant
  une frontière typée, c'est `id.0` déballé au dernier moment au point
  d'appel (`fallback_local_label(id.0)`), conforme au pattern CONV-016.
  Pas d'action.
- **Constante de mangling dtor** : la seule définition de `"::__dtor"` /
  `"__dtor"` vit dans `naming.rs` (`DTOR_SUFFIX`/`DTOR_NAME`), idem ctor.
  Le `axle_common::abi::stdlib_naming` utilise un *autre* schéma
  (`"new"`, `"_new"`, `FACTORY_SUFFIX`) pour les classes-handle stdlib,
  documenté comme distinct. Pas de duplication SSOT (CONV-005). Sain.
- **`builtins.rs`** : `BUILTIN_NAMES` indexé par `BuiltinId.0`, append-only,
  round-trip testé (happy path + cas inconnu). Les noms viennent de
  `axle_common::abi::fn_name::*`, aucun littéral hardcodé. Sain.
- **`pattern.rs`** : `PartialEq` volontairement non-dérivé avec
  justification correcte (les bornes `IntRange` portent des `HirExpr`
  sans égalité structurelle). Bon modèle de donnée.
- **`control_flow.rs`** : les deux `match &stmt.kind` énumèrent tous les
  variants sans `_` (CONV-003) ; le seul wildcard (`expr_can_break`) est
  justifié et annoté (`#[allow(clippy::wildcard_enum_match_arm)]`, c'est
  un prédicat, pas un dispatcher codegen). Sain.
- **`array_fill.rs`** : centralisation du prédicat memset partagée
  sema/codegen, anti-drift par construction — exactement l'esprit
  CONV-001. Les deux wildcards sont annotés. Sain.

---

## Findings

### 1. État mort représentable sur `HirProgram` : `escape_params`, `param_mutation`, `aliasing` n'ont ni producteur ni consommateur

**Le fait.** `analysis.rs` définit `ParamEscapeMask(pub u64)`,
`ParamMutationMask(pub u64)`, `AliasingMap` (struct vide), et
`program/mod.rs:140-148` les stocke sur `HirProgram` :

```rust
// crates/axle_hir/src/program/mod.rs:139-148
pub aliasing: AliasingMap,
pub escape_params: std::collections::HashMap<FunctionId, ParamEscapeMask>,
pub param_mutation: std::collections::HashMap<FunctionId, ParamMutationMask>,
```

Grep croisé sur tout `crates/` (hors définitions et `target/`) :
`.escape_params`, `.param_mutation`, `.aliasing` ne sont **jamais
écrits ni lus**. À comparer avec leurs voisins `purity` / `termination`
/ `loop_shape` qui, eux, ont bien un producteur sema
(`hir_analyses/{purity,termination,loop_shape}.rs`) et — pour purity /
termination — un consommateur codegen (`optimization/attrs/`).

Les accesseurs `ParamMutationMask::reads/writes` (`analysis.rs:75-82`)
n'ont **aucun appelant** dans le workspace.

**Pourquoi c'est un risque ou un bug.** Ce n'est pas un bug de
comportement (les maps restent vides, codegen les ignore), mais :
1. **État illégal représentable / API trompeuse** : trois champs publics
   sur le type central du contrat sema↔codegen suggèrent un fait stampé
   qui n'existe pas. Un futur lecteur (humain ou agent) peut câbler
   codegen pour lire `escape_params` en croyant qu'il est rempli, et
   émettre un `nocapture` faux → miscompile silencieux (la pire dérive,
   CONV-001).
2. **Commentaire obsolète** (`program/mod.rs:128-130`) : « Today every
   map is empty » est faux pour `purity`/`termination`/`loop_shape` qui
   sont maintenant peuplés — narration périmée (CONV-035).
3. Accesseurs `reads`/`writes` non testés (CONV-033) — leur garde
   `idx < 32` (point 2 ci-dessous) n'est couverte par aucun test.

**Correction / durcissement proposé (iso-sémantique).** Deux options,
au choix de l'archi :
- **(préférée) supprimer le code réellement mort** : retirer
  `AliasingMap`, `ParamEscapeMask`, `ParamMutationMask` et les trois
  champs `aliasing`/`escape_params`/`param_mutation`. Iso-sémantique
  puisque rien ne les écrit/lit. On les réintroduira *avec* leur passe le
  jour venu (le commentaire dit déjà « defined ahead of time so call
  sites don't churn » — mais aucun call site n'existe, donc le bénéfice
  est nul).
- **(si on garde la réservation)** : corriger le commentaire
  `program/mod.rs:128-130` pour distinguer les maps vivantes (`purity`,
  `termination`, `loop_shape`) des réservations vides
  (`aliasing`/`escape_params`/`param_mutation`), et ajouter des tests
  unitaires sur `reads`/`writes` pour figer le contrat de bits avant que
  le producteur n'arrive.

**Sévérité** : S3 (dette / risque de futur miscompile, pas de bug
actuel).

---

### 2. `ParamMutationMask::reads/writes` : garde `idx < 32` silencieuse, non documentée, non testée

**Le fait.** `analysis.rs:75-82` :

```rust
pub fn reads(self, idx: usize) -> bool {
    idx < 32 && (self.0 >> (2 * idx)) & 1 == 1
}
pub fn writes(self, idx: usize) -> bool {
    idx < 32 && (self.0 >> (2 * idx + 1)) & 1 == 1
}
```

La doc du type dit « One bit per `ParamId` » pour `ParamEscapeMask`
(64 params) mais `ParamMutationMask` empaquette **2 bits/param** → 32
params maximum. La garde `idx < 32` évite le décalage hors-borne
(`2*32 = 64` ferait paniquer le shift en debug), et renvoie `false`
silencieusement pour `idx >= 32`.

**Pourquoi c'est un risque ou un bug.** Le `false` silencieux pour le
33ᵉ paramètre est *conservateur et sûr* (pas de `readonly`/`writeonly`
émis → aucune optim incorrecte), donc ce n'est pas un bug de sûreté.
Mais : (a) la limite « 32 params » n'est écrite nulle part — un futur
producteur qui croit avoir 64 slots (par analogie avec `ParamEscapeMask`)
perdra silencieusement les 32 derniers ; (b) `32` est une constante
magique liée à `MAX_FUNCTION_PARAMS` (255 dans `axle_common`) sans lien
explicite ; (c) zéro test (CONV-033).

**Correction / durcissement proposé (iso-sémantique).**
1. Documenter la limite dans le rustdoc du type : « 2 bits/param ⇒ au
   plus 32 paramètres adressables ; au-delà, lecture conservatrice
   (`false`) ». 
2. Remplacer le littéral `32` par une const nommée locale
   (`const MAX_TRACKED_PARAMS: usize = 32;`) ou la dériver de la largeur
   (`u64::BITS as usize / 2`) pour rendre l'invariant explicite.
3. Ajouter un test `test_param_mutation_mask_reads_writes_*` : un bit
   read seul, un bit write seul, les deux, et le cas `idx >= 32` →
   `false`. (À faire seulement si le type survit au finding 1.)

**Sévérité** : S3.

---

### 3. `lib.rs` : `pub mod pattern;` et plusieurs `pub use` posés hors du bloc de déclarations groupé

**Le fait.** `lib.rs:34-49` déclare tous les modules dans un bloc
ordonné, puis `lib.rs:66` ré-introduit `pub mod pattern;` au milieu des
`pub use`, et `lib.rs:67` glisse `pub use expr::{BoundsCheckPolicy, …}`
après le bloc de ré-exports `expr` principal (`lib.rs:52-60`) :

```rust
pub use indices::TypeIndices;
pub mod pattern;                               // ← déclaration égarée
pub use expr::{BoundsCheckPolicy, IndexSignedness, RangeSignedness};  // ← second pub use expr
pub use ops::{...};
pub use pattern::HirPattern;
```

**Pourquoi c'est un risque ou un bug.** Aucun impact fonctionnel (Rust
s'en moque), mais c'est une entorse à CONV-019 (le `lib.rs` est le plan
de câblage : déclarations groupées, puis ré-exports groupés). La
déclaration `pattern` séparée des autres `pub mod` et le second
`pub use expr` fragmenté rendent l'inventaire des ré-exports `expr`
non-exhaustif à la lecture (un mainteneur cherchant tout ce qui sort de
`expr` doit lire deux blocs disjoints).

**Correction / durcissement proposé (iso-sémantique).** Déplacer
`pub mod pattern;` dans le bloc `pub mod` (l.34-49, ordre alpha), et
fusionner `BoundsCheckPolicy, IndexSignedness, RangeSignedness` dans le
`pub use expr::{…}` existant (l.52-60). Purement cosmétique, zéro
changement d'API.

**Sévérité** : S4.

---

### 4. `lib.rs` : la doc `//!` du module ne liste pas tous les sous-modules réellement publics

**Le fait.** Le `//!` (`lib.rs:12-33`) énumère « Module layout » :
`ids`, `ops`, `ty`, `expr`, `stmt`, `program`, `visitor`. Il **omet**
les modules publics `analysis`, `array_fill`, `builtins`,
`control_flow`, `indices`, `naming`, `pattern`, `span_index`,
`stdlib_metadata` — soit 9 des 14 modules publics.

**Pourquoi c'est un risque ou un bug.** CONV-030/036 : le `//!` est la
première chose qu'un lecteur voit et doit permettre à une recherche par
zone de « rendre la vérité ». Ici un agent lisant la doc de tête conclut
à tort que `naming` / `control_flow` / `array_fill` n'existent pas, alors
que ce sont précisément les modules porteurs des contrats anti-drift
partagés sema↔codegen (le cœur du contrat fondateur).

**Correction / durcissement proposé (iso-sémantique).** Compléter la
liste « Module layout » avec les 9 modules manquants et une ligne par
module (rôle pipeline). Doc seule, aucun code touché.

**Sévérité** : S4.

---

### 5. `naming::is_synthetic_function` repose sur `str::contains`, plus large que nécessaire

**Le fait.** `naming.rs:105-107` :

```rust
pub fn is_synthetic_function(name: &str) -> bool {
    name.contains(CTOR_SUFFIX) || name.contains(DTOR_SUFFIX)
}
```

`CTOR_SUFFIX = "::__ctor"`. La fonction est utilisée par le LSP
(workspace symbols, rename, code actions, completion…) pour masquer les
ctor/dtor synthétiques. Les clés HIR sont soit `"Box::__ctor"`, soit
crate-qualifiées `"mathx::Box::__ctor"` (via `crate_qualify`, même
séparateur `::`).

**Pourquoi c'est un risque ou un bug.** `contains` matche aussi une clé
où `::__ctor` n'est pas un *suffixe* terminal mais une sous-chaîne
médiane — p. ex. une hypothétique clé `"A::__ctor::helper"`. Aujourd'hui
aucune clé de ce genre n'est générée (le seul producteur de `::__ctor`
est `ctor_of`, toujours en suffixe), donc **pas de bug actuel**. Mais le
prédicat est plus permissif que son intention (« est-ce un ctor/dtor
synthétique ? » = « le nom *se termine* par `::__ctor`/`::__dtor` »), ce
qui est un piège latent si un jour une clé compose un nom synthétique.

**Correction / durcissement proposé (iso-sémantique sur le corpus
actuel).** Remplacer par `ends_with` :

```rust
name.ends_with(CTOR_SUFFIX) || name.ends_with(DTOR_SUFFIX)
```

Iso-sémantique pour toutes les clés réellement produites (toujours
suffixées), et resserre le prédicat sur son intention. À accompagner
d'un test `test_is_synthetic_function_*` (suffixe vrai, sous-chaîne
médiane → faux, nom normal → faux) — actuellement `is_synthetic_function`
n'a **aucun test** (seul `is_internal` est testé, `naming.rs:269`).

**Sévérité** : S4 (latent, pas de répro actuelle).

---

### 6. Lacunes de tests unitaires sur la surface publique de `naming.rs`

**Le fait.** `naming.rs` teste `ctor_of`, `dtor_of`, `qualify`,
`crate_qualify`, `llvm_name`, `is_internal`, et l'invariant de
sous-ensemble des exceptions. Ne sont **pas** testés :
`is_synthetic_function`, `async_frame_name`, `async_pend_field_name`,
`async_await_temp_name`, `string_temp_name`, `fallback_local_label`,
`fallback_param_label`, `synthetic_arg_name`.

**Pourquoi c'est un risque ou un bug.** CONV-032/033 : ces fonctions
produisent des clés/labels consommés des deux côtés de la frontière
sema↔codegen (et par le LSP). Une dérive de format (`"__pend_{}"` →
`"__pend{}"`) ne casserait aucun test et se manifesterait en aval comme
un champ de frame introuvable. Le format de ces noms *est* le contrat ;
il mérite un test de figeage, exactement comme `llvm_name`.

**Correction / durcissement proposé (iso-sémantique).** Ajouter des
tests d'égalité de chaîne figeant chaque format
(`assert_eq!(async_pend_field_name(2), "__pend_2")`, etc.). Additif,
aucun code de prod touché.

**Sévérité** : S3.

---

### 7. `analysis.rs` : doc `MemoryEffect` imprécise (« mirror LLVM `MemoryEffects::Location` »)

**Le fait.** `analysis.rs:12-13` : « drives `memory(...)` LLVM
attributes. The variants mirror LLVM's `MemoryEffects::Location`. » Or
les variantes mélangent un *accès global* (`None`, `ReadOnly`,
`WriteOnly`) et des *locations* (`ArgMemRead/Write`, `InaccessibleMem`) ;
`MemoryEffects::Location` en LLVM ne désigne que `ArgMem` /
`InaccessibleMem` / `Other`, pas l'axe d'accès.

**Pourquoi c'est un risque ou un bug.** Doc trompeuse (CONV-029/030).
Le consommateur réel (`codegen/.../attr/api.rs::pack_memory_effect`)
encode bien location × accès à la `MemoryEffects::toIntValue` ; la doc du
type HIR sous-décrit ce que les variantes encodent.

**Correction / durcissement proposé (iso-sémantique).** Reformuler :
« chaque variante désigne une combinaison location × accès que codegen
empaquette comme `MemoryEffects::toIntValue` ». Doc seule.

**Sévérité** : S4.

---

### 8. `lib.rs` smoke test : `HirNodeId::new(0)` employé comme valeur réelle (pas un sentinelle)

**Le fait.** Les tests `lib.rs:107,139,145` construisent des `HirExpr`
avec `HirNodeId::new(0)`/`new(1)`. Ce n'est PAS une violation de
CONV-025 (qui ne concerne que `TypeId::new(0)`), et c'est dans `#[cfg(test)]`.

**Pourquoi ce n'est pas un finding actionnable.** Je le note uniquement
pour calibrer : `HirNodeId(0)` est un id de nœud légitime (l'espace
HIR-node n'a pas de sentinelle réservée, contrairement à `TypeId`). Rien
à corriger. (Mentionné pour éviter une « correction » destructrice par un
relecteur pressé qui confondrait avec CONV-025.)

**Sévérité** : NONE (calibrage).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | CONV | Sévérité |
|---|---------|---------------|------|----------|
| 1 | État mort `escape_params`/`param_mutation`/`aliasing` (ni producteur ni consommateur) + commentaire « every map is empty » périmé | `analysis.rs:62-82`, `program/mod.rs:128-148` | CONV-001/029/035 | S3 |
| 2 | `ParamMutationMask::reads/writes` : garde `idx < 32` magique, non doc, non testée | `analysis.rs:75-82` | CONV-007/033 | S3 |
| 6 | `naming.rs` : 8 fonctions publiques de format de nom sans test de figeage | `naming.rs` (tests) | CONV-032/033 | S3 |
| 3 | `lib.rs` : `pub mod pattern;` + 2ᵉ `pub use expr` hors des blocs groupés | `lib.rs:66-67` | CONV-019 | S4 |
| 4 | `lib.rs` `//!` n'énumère que 5/14 modules publics | `lib.rs:12-33` | CONV-030/036 | S4 |
| 5 | `is_synthetic_function` via `contains` au lieu de `ends_with` (latent) | `naming.rs:105-107` | CONV-033 | S4 |
| 7 | Doc `MemoryEffect` imprécise (« mirror `Location` ») | `analysis.rs:12-13` | CONV-029/030 | S4 |
| 8 | (calibrage) `HirNodeId::new(0)` en test = sain, ≠ CONV-025 | `lib.rs:107…` | — | NONE |

**Priorité d'action** : 1 et 2 d'abord (ils touchent le contrat
sema↔codegen et un futur risque de miscompile via attributs LLVM
incorrects), puis 6 (figer les formats de noms), puis le lot doc/cosmétique
(3, 4, 5, 7). Aucune correction n'altère le comportement observable ;
tout est ISO-SÉMANTIQUE. Aucun problème de sûreté mémoire dans ce
périmètre.
