# Audit sprint-08 — `axle_sema::hir_builder::type_def`

**Périmètre.** `crates/axle_sema/src/hir_builder/type_def/` :
`mod.rs`, `class.rs`, `enum_.rs`, `interface.rs`, `layout.rs`,
`struct_.rs`, `alias.rs` (883 lignes au total), plus les chemins croisés
indispensables : `passes/field_layouts.rs`, `passes/lower_decls.rs`,
`passes/preregister_ids.rs`, `axle_hir::program::{queries,mod}`,
`axle_common::limits`, `error/msg/internal.rs`.

**Thématique.** Lowering des déclarations de types (class / struct / enum
/ interface / alias) → `HirTypeDef` : héritage, layout de champs
hérités, vtable / table de méthodes, discriminants d'enum, garde
`MAX_INHERITANCE_DEPTH`, détection de cycle d'héritage, payloads d'enum.

**Sévérité dominante.** S2 (un bug logique d'ordre de passes sur la
garde anti-héritage de `Exception`, un trou de diagnostic sur les noms de
champs dupliqués). Aucune faute de sûreté mémoire **dans ce périmètre** —
ce module est purement L2, sans `unsafe`, sans pointeur, sans alloc/free.

**Risque de régression.** Faible. Les deux findings S2 sont des
*durcissements* (ajout d'un diagnostic / déplacement d'une vérification
vers une donnée déjà order-independent), strictement iso-sémantiques sur
tout programme aujourd'hui accepté ; ils ne font qu'élargir l'ensemble
des programmes *rejetés* qui auraient déjà dû l'être. Les findings S3/S4
sont des nettoyages SSOT / tests sans aucun impact runtime.

---

## Constats SAINS (calibrage anti-« correction » destructrice)

Avant les findings, ce qui est correct et **ne doit pas être touché** :

- **Aucune boucle infinie sur cycle d'héritage.** Tout consommateur de la
  chaîne de bases est borné : `Program::base_chain`
  (`axle_hir/src/program/mod.rs:378-394`) coupe à
  `MAX_INHERITANCE_DEPTH`, et `field_layouts::ensure_layout`
  (`passes/field_layouts.rs:66`) double la garde avec un `done: HashSet`
  *et* la profondeur. Un `class A extends B` / `class B extends A` ne
  fait pas diverger le compilateur — il termine (voir finding #1 pour ce
  qui manque néanmoins : le *diagnostic*).
- **Le sentinel `TypeId(0)` ne fuit pas.** `struct_.rs:39-49` saute
  l'entrée `implements` sur un nom inconnu (E0014) au lieu d'insérer un
  `TypeId::new(0)` — conforme CONV-025, commentaire à l'appui.
- **Le flattening des champs hérités est order-independent.**
  `prepend_base_fields` (`class.rs:84-90`) lit
  `ctx.naming.sigs.field_layouts`, pré-rempli en ordre base-first par
  `preregister_field_layouts` *avant* tout lowering de corps — donc une
  sous-classe déclarée avant sa base voit quand même la layout complète.
  La dédup own-shadows-inherited (`layout.rs:47-68`) garde le champ
  hérité `message` au seul offset que l'ABI `ExceptionPayload` attend.
- **Const-fold des discriminants d'enum discipliné.** `eval_const_int` /
  `apply_bin` (`enum_.rs:170-207`) sont entièrement `checked_*`
  (add/sub/mul/div/rem/shl/shr), div/mod par zéro → `None`, shift hors
  borne → `None`. Pas d'overflow silencieux à la const-évaluation.
- **Discriminants uniques + dans la borne du backing.** `seen_disc` +
  `limits::fits` (`enum_.rs:67-85`) verrouillent l'unicité et la borne du
  tag — deux variants au même tag casseraient le `match`, c'est bien
  diagnostiqué.
- **Payloads d'enum non scalaires bien *gatés*.** `is_supported_payload`
  (`enum_.rs:107-120`) rejette objets / refs partagées / tableaux
  dynamiques avec `enum_payload_unsupported` ; le `match` est une liste
  blanche explicite, pas un `_ =>` permissif (voir nuance finding #5).
- **Aucun membre du périmètre ne viole CONV-001/002** : pas de
  `match &x.kind` HIR, pas de fait re-dérivé du shape HIR ; tout est du
  lowering AST → HIR.

---

## Findings

### #1 — La garde anti-`extends Exception` (E0001) est dépendante de l'ordre de déclaration sur le cas transitif — S2

**Le fait.** Dans `lower_class_inheritance`, la vérification interdisant à
une `class` utilisateur d'étendre `Exception` lit la chaîne de bases via
`ctx.program` :

```rust
// type_def/class.rs:222-230
if !decl.is_exception {
    if let (Some(base_id), Some(exc_id)) = (base, ctx.naming.ids.lookup_type("Exception")) {
        if base_id == exc_id || ctx.program.class_extends(base_id, exc_id) {
            ctx.err(SemanticError::class_extends_exception_forbidden(&decl.name, span));
        }
    }
}
```

`class_extends` (`axle_hir/src/program/queries.rs:227-229`) marche la
`base_chain`, qui résout chaque parent par `class_base`
(`queries.rs:143-151`) — lequel lit le `HirTypeDef` **déjà posé dans
`ctx.program`**. Or les classes sont lowerées en ordre source
(`declaration_visitor.rs:76`, aucun tri topologique), et tant qu'une
classe n'est pas lowerée son slot contient le placeholder
`HirTypeDef::Struct` posé par `preregister_ids::take_type`
(`preregister_ids.rs:41-47`). `class_base` renvoie `None` sur le bras
`Struct`.

Conséquence concrète, pour le programme :

```
class A extends B { }              // déclarée AVANT B
class B extends Exception { }      // déclarée APRÈS A
```

Au lowering de `A` : `base_id = B`. `B == Exception` ? non.
`class_extends(B, Exception)` marche la chaîne de `B` — mais le slot de
`B` est encore le placeholder `Struct`, `class_base(B) = None`, la chaîne
est vide → **`false`**. E0001 n'est pas émise. La même source avec `B`
déclarée avant `A` *émet* bien l'erreur. Le diagnostic dépend de l'ordre
textuel.

**Pourquoi c'est un risque ou un bug.** Cette garde n'est pas cosmétique :
le commentaire (`class.rs:26-32`) et l'invariant
`stdlib_exception_subclass_carries_base_link`
(`tests/invariants.rs:904-958`) rappellent que le champ `message` hérité
doit rester à l'offset exact que l'ABI native `ExceptionPayload` attend.
Une `class` utilisateur qui se faufile dans la hiérarchie `Exception` par
référence avant définition produit une classe au layout non conforme qui
atteint codegen — exactement le scénario de corruption d'ABI que E0001
existe pour bloquer. C'est une garde de sûreté ABI court-circuitable par
un simple réordonnancement source.

Noter le contraste interne : le *flattening de champs* du même fichier
est, lui, order-independent (il lit `field_layouts` pré-rempli base-first,
finding « SAIN » ci-dessus). Seule la garde E0001 lit la mauvaise source
(`ctx.program`, rempli en ordre de passe 3).

**Correction / durcissement proposé (iso-sémantique).** Faire reposer la
garde sur une donnée déjà order-independent au lieu de `ctx.program`. Deux
options propres :

1. **Marcher la chaîne sur l'AST / l'IdTable**, comme le fait déjà
   `preregister_field_layouts` (map `TypeId → &ClassDecl`, voir
   `field_layouts.rs:39-46`) : un helper `extends_exception_ast(ctx, base_id)`
   qui suit `decl.base_class → lookup_type` borné par
   `MAX_INHERITANCE_DEPTH` + un `HashSet` anti-cycle, en s'arrêtant dès
   qu'il atteint l'`exc_id` (ou un `is_exception` / une base stdlib
   throwable). Indépendant de l'ordre de `set_type`.
2. **Déplacer la garde dans un `hir_check` post-lowering** (à côté de
   `exception_check.rs` qui marche déjà la chaîne avec la même borne,
   `hir_checks/exception_check.rs:263`) : à ce stade toutes les
   `HirTypeDef::Class` sont posées, `class_extends` voit la chaîne
   complète et le cas transitif est couvert quel que soit l'ordre.

L'option 2 est la plus cohérente avec « sema décide » (un check dédié,
exhaustif, sur HIR complet) et réutilise une marche déjà bornée.
Iso-sémantique : tout programme aujourd'hui rejeté l'est toujours ; on
ajoute seulement le rejet des cas transitifs forward-référencés qui
auraient déjà dû échouer.

**Sévérité.** S2 (bug logique + garde de sûreté ABI contournable).

---

### #2 — Aucun cycle d'héritage n'est diagnostiqué (seulement « absorbé » par les bornes de profondeur) — S2

**Le fait.** Aucun chemin du compilateur n'émet de diagnostic « cycle
d'héritage ». Un grep exhaustif (`inheritance_cycle | cyclic | circular |
cycle detected`) ne renvoie, dans tout `axle_sema`, que des commentaires
« depth-capped against a malformed cyclic chain ». La construction
`class A extends B { }` / `class B extends A { }` :

- passe `lower_class_inheritance` sans erreur (chaque base se résout par
  IdTable, qui ne connaît pas la notion de cycle) ;
- est ensuite simplement *tronquée* à `MAX_INHERITANCE_DEPTH = 64`
  (`axle_common/src/limits.rs:13`) par chaque consommateur
  (`base_chain`, `field_layouts::ensure_layout`, `class_extends`,
  `subclass_closure`, …).

Le compilateur ne diverge donc pas (constat SAIN), mais il **accepte**
silencieusement une hiérarchie cyclique et en propage une vue arbitraire
tronquée à 64 niveaux dans les passes en aval (résolution de méthode,
RTTI, vtable d'interface, fermeture de sous-classes).

**Pourquoi c'est un risque ou un bug.** Un cycle d'héritage est un
programme *illégal* qui devrait produire un diagnostic clair, pas être
réinterprété en chaîne tronquée de 64 maillons. Selon le maillon où
chaque consommateur coupe, deux passes peuvent observer une « base
effective » différente du même type → divergence d'analyse silencieuse
(p. ex. `class_extends` voit A⊃B, le RTTI codegen
`hir_codegen/expr/rtti.rs:107` voit B⊃A après troncation à un point
différent). C'est précisément la catégorie « invariant supposé mais non
vérifié » : *toutes* les bornes supposent « malformed cyclic chain » sans
que personne ne soit responsable de la rejeter.

**Correction / durcissement proposé (iso-sémantique).** Ajouter un check
de cycle unique, au bon endroit (un `hir_check` ou une extension du même
helper que finding #1), réutilisant le pattern `done: HashSet<TypeId>`
déjà présent dans `field_layouts::ensure_layout` : en marchant la chaîne
de bases, si un `TypeId` est revu avant d'atteindre la racine, émettre un
nouveau code dédié (p. ex. `E00xx — inheritance cycle: A extends B
extends … extends A`) une fois par cycle. Iso-sémantique sur les
programmes valides (un programme acyclique n'a jamais de doublon dans sa
chaîne) ; on ne fait que transformer une acceptation silencieuse + vue
tronquée en un rejet explicite. La borne `MAX_INHERITANCE_DEPTH` reste en
place comme filet de dernier recours pour les consommateurs.

**Sévérité.** S2 (état illégal accepté, vue d'analyse divergente
possible).

---

### #3 — Pas de détection de nom de champ dupliqué dans struct / class — S2

**Le fait.** `enum_def` diagnostique les noms de variants dupliqués
(`enum_.rs:32-39`, `duplicate_enum_variant`), mais ni `struct_def` ni
`class_def` ne vérifient l'unicité des **noms de champs**. `struct_def`
(`struct_.rs:17-34`) et `lower_class_members` (`class.rs:135-144`)
poussent inconditionnellement chaque `StructField` dans `fields` *et*
`layout`. Un grep `duplicate.*field` sur tout `crates/` ne renvoie aucun
contrôle.

Pour `struct P { x: i32, x: f64 }`, la layout enregistrée
(`record_field_layout_with_vis`, `mod.rs:58-64`) contient deux entrées
`name = "x"`. La résolution d'accès aux champs (`access_grp/access.rs`)
fait un lookup par nom dans cette `Vec` et lie au premier match — le
second champ devient un slot mort, inaccessible, mais qui occupe quand
même de la place dans le layout d'instance.

**Pourquoi c'est un risque ou un bug.** C'est un état illégal représenté
sans diagnostic : deux champs homonymes coexistent, l'un masque l'autre,
et l'offset des champs *suivants* est décalé d'un slot fantôme. Pour une
`class`, ce décalage se combine avec le finding #1 / l'ABI
`ExceptionPayload`. Au mieux, comportement surprenant silencieux ; au
pire, désynchronisation de layout entre deux lectures du même type. La
discipline du module (E0003 sur variants d'enum, paramètres, déclarations
top-level) montre que l'unicité de nom est partout ailleurs un invariant
— les champs sont le trou.

**Correction / durcissement proposé (iso-sémantique).** Ajouter, en tête
de `struct_def` et de la branche `ClassMember::Field` de
`lower_class_members`, un `HashSet<&str>` `seen_fields` strictement
parallèle au `seen_names` d'enum, émettant `E0003` (duplicate
declaration) sur la deuxième occurrence — réutilise la famille de
factory existante (`name::duplicate_declaration`), zéro message inline.
Sur les classes, le scope du contrôle doit être *les champs propres* (un
champ propre qui shadow un hérité est légal et géré par `layout.rs`).
Iso-sémantique : un programme sans champs homonymes est inchangé ; on ne
rejette que des programmes déjà malformés. À factoriser dans un petit
helper partagé struct/class (les deux poussent le même triplet
`(name, ty, vis)`), au lieu de dupliquer la boucle.

**Sévérité.** S2 (état illégal accepté, décalage de layout latent).

---

### #4 — Labels `constructor` / `destructor` construits inline au lieu de la factory `pre_pass_label` — S3

**Le fait.** `lower_class_members` formate à la main le libellé du
diagnostic pour ctor / dtor :

```rust
// type_def/class.rs:166-167
let key = axle_hir::naming::ctor_of(&decl.name);
let display_key = format!("constructor `{}`", key);
// type_def/class.rs:179-180
let key = naming::dtor_of(&decl.name);
let display_key = format!("destructor `{}`", key);
```

alors que la branche `Method` juste au-dessus passe par la factory
canonique (`class.rs:150` →
`pre_pass_label::method(&naming::qualify(...))`), et que
`error/msg/internal.rs:96-101` expose **exactement** ces deux factories :

```rust
pub fn constructor(key: &str) -> String { format!("constructor `{}`", key) }
pub fn destructor(key: &str) -> String { format!("destructor `{}`", key) }
```

`lower_decls.rs:233` / `:253` les utilisent déjà correctement pour les
mêmes membres dans l'autre passe. Le format inline de `class.rs` est donc
une copie locale du même libellé, divergente du SSOT.

**Pourquoi c'est un risque ou un bug.** Duplication de message
diagnostic hors de sa factory (esprit de CONV-008) : un changement de
formulation (`` "constructor `{}`" `` → autre) devrait se faire en un
seul point ; ici deux copies (une dans `internal.rs`, une dans
`class.rs`) divergeront. Et l'incohérence intra-fichier (Method via
factory, Ctor/Dtor inline) brouille la lecture.

**Correction / durcissement proposé (iso-sémantique).** Remplacer les
deux `format!` par `pre_pass_label::constructor(&key)` et
`pre_pass_label::destructor(&key)` (déjà importé via
`crate::error::msg::internal::pre_pass_label`, cf. `class.rs:11`). Texte
produit rigoureusement identique → aucun changement observable.

**Sévérité.** S3 (SSOT / dette de cohérence).

---

### #5 — Couverture de tests unitaires lacunaire sur le module — S3

**Le fait.** Le `#[cfg(test)] mod tests` de `mod.rs` (lignes 66-160) ne
couvre que trois chemins heureux : `struct_def` (2 champs), `enum_def`
(2 variants), `alias_def`. Manquent, alors que ce sont les fonctions les
plus denses et les plus risquées du périmètre :

- **`class_def`** : aucun test (héritage, prepend de champs hérités,
  table de méthodes, garde E0001, dédup own-shadows-inherited). Le seul
  test de la garde Exception est un *sample* end-to-end direct
  (`compile_fail/classes/class_extends_exception_forbidden.axle`) — le
  cas transitif (finding #1) n'est testé nulle part.
- **`interface_def`** : aucun test.
- **Cas d'erreur** (CONV-033) : aucun. Tout le contrat de diagnostic du
  module est non testé unitairement —
  `enum_payload_unsupported`, `enum_backing_not_integer`,
  `enum_discriminant_out_of_range`, `duplicate_enum_variant`,
  `duplicate_enum_discriminant`, `enum_discriminant_not_const`,
  `undefined_type` (struct `implements`), `class base must be a named
  type`. Les trois tests existants n'appellent jamais `ctx.err`-vérifié.

**Pourquoi c'est un risque ou un bug.** CONV-032/033 imposent chemin
heureux *et* au moins un cas d'erreur par unité. Un module qui décide de
plusieurs diagnostics sans aucun test sur ces diagnostics laisse passer
toute régression silencieuse de message ou de code d'erreur — et c'est
exactement par là que les findings #1/#3 sont restés invisibles.

**Correction / durcissement proposé (iso-sémantique).** Ajouter au `mod
tests` (purement additif, aucun code de prod touché) :
- un test `test_enum_duplicate_variant_emits_error` et
  `test_enum_backing_not_integer_emits_error` (inspecter `ctx` après
  l'appel — il faut exposer/lire les erreurs accumulées via le même
  mécanisme que les tests `error_cases.rs`) ;
- un test `class_def` heureux avec base + champ propre vérifiant le
  prepend ;
- un test reproduisant le cas transitif du finding #1 (servira de
  garde-fou une fois #1 corrigé).

**Sévérité.** S3 (dette de test, CONV-033).

---

### #6 — `interface_def` : un `extends` non-`User` est silencieusement ignoré — S4

**Le fait.** La résolution des interfaces parentes filtre par
`HirType::User` :

```rust
// type_def/interface.rs:46-53
let extends = decl.extends.iter()
    .filter_map(|t| match resolve_type(ctx, t, span) {
        axle_hir::HirType::User(id) => Some(id),
        _ => None,
    })
    .collect();
```

Tout `extends` qui résout à autre chose qu'un `User` (un scalaire, un
tuple, une fonction, ou un type inconnu retombant sur un fallback) est
silencieusement écarté — `resolve_type` a pu émettre un diagnostic, mais
le `_ => None` ne distingue pas « interface valide non-User » de « forme
illégale ». Le contraste est net avec `class.rs:244-255` où
`resolve_inherited_type` émet explicitement « base must be a named type »
sur une base non-nommée.

**Pourquoi c'est un risque ou un bug.** `interface Foo extends i32 { }`
ou `interface Foo extends SomeClass { }` ne produit pas de diagnostic
*spécifique* (« une interface ne peut étendre que des interfaces ») ;
selon le chemin de `resolve_type`, l'erreur peut être absente ou
générique et trompeuse. Latent et de faible impact (cas tordu), mais
c'est un `_ =>` qui masque une forme illégale au lieu de la nommer.

**Correction / durcissement proposé (iso-sémantique).** Aligner sur
`class.rs` : sur un `extends` qui ne résout pas à un `User` (interface),
émettre un diagnostic ciblé via une factory `SemanticError::*` existante
(p. ex. `type_mismatch("interface parent must be an interface", span)`).
Conserver le drop silencieux uniquement sous `is_stdlib_module` (même
exemption cross-module que les classes). À calibrer : vérifier d'abord
que `resolve_type` n'émet pas déjà un doublon — sinon ne durcir que le
message, pas le nombre d'erreurs.

**Sévérité.** S4 (qualité de diagnostic, cas limite).

---

### #7 — Auto-incrément de discriminant : `wrapping_add` après une borne i64 — S4

**Le fait.** `enum_.rs:86` : `next = discriminant.wrapping_add(1);`. Pour
un backing `i64` et un variant explicitement fixé à `i64::MAX`, le
prochain auto-discriminant *wrappe* à `i64::MIN`, qui passe `fits(i64)`.

**Pourquoi c'est un risque ou un bug.** Très faible portée : pour les
backings étroits (i8/i16/i32, le défaut i32 inclus), la valeur wrappée
sort de la borne et `limits::fits` la rejette proprement
(`enum_discriminant_out_of_range`) ; et une éventuelle collision est
attrapée par `seen_disc`. Le seul angle mort est `i64::MAX` suivi d'un
variant auto en backing i64 : le `MIN` produit est « valide » et pourrait
surprendre. C'est un coin extrême, pas un bug exploitable, mais le
`wrapping_add` masque silencieusement le débordement plutôt que de le
signaler.

**Correction / durcissement proposé (iso-sémantique).** Remplacer
`wrapping_add(1)` par `checked_add(1)` et, sur `None`, soit borner le
prochain auto à une valeur qui fera échouer `fits` (comportement actuel
pour les types étroits), soit émettre `enum_discriminant_out_of_range`
sur le variant suivant. Iso-sémantique pour tout enum dont les
discriminants tiennent (le cas réel) ; ne change que le coin
`i64::MAX + auto`. À traiter avec prudence (vérifier qu'aucun sample ne
s'appuie sur le wrap), donc S4.

**Sévérité.** S4 (coin extrême, durcissement optionnel).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression |
|---|---------|---------------|----------|------------|
| 1 | Garde E0001 `extends Exception` dépendante de l'ordre sur le cas transitif (lit `ctx.program` rempli en ordre de passe 3) | `type_def/class.rs:222-230` | **S2** | Faible (durcissement) |
| 2 | Cycle d'héritage jamais diagnostiqué — seulement tronqué à `MAX_INHERITANCE_DEPTH`, vues d'analyse divergentes possibles | `type_def/class.rs` + `passes/field_layouts.rs:66`, `program/queries.rs:227` | **S2** | Faible (durcissement) |
| 3 | Pas de détection de nom de champ dupliqué en struct/class (slot fantôme, décalage de layout) | `struct_.rs:17-34`, `class.rs:135-144` | **S2** | Faible (durcissement) |
| 4 | Libellés ctor/dtor formatés inline au lieu de `pre_pass_label::{constructor,destructor}` (SSOT) | `class.rs:166-167,179-180` | S3 | Nulle (iso) |
| 5 | Tests unitaires absents pour `class_def` / `interface_def` et pour tous les cas d'erreur du module (CONV-033) | `type_def/mod.rs:66-160` | S3 | Nulle (additif) |
| 6 | `interface_def` ignore silencieusement un `extends` non-interface (`_ => None`) au lieu de le nommer | `interface.rs:46-53` | S4 | Faible |
| 7 | Auto-incrément `wrapping_add` masque le débordement `i64::MAX` en backing i64 | `enum_.rs:86` | S4 | Faible |

**Verdict.** Module L2 propre côté sûreté mémoire (aucun `unsafe`,
pointeur, alloc, `unwrap`/`panic` de prod, ni `match &kind` HIR) et
order-independent là où il compte le plus (flattening de champs). Les
deux problèmes de fond sont des **invariants supposés mais non
vérifiés** : la garde anti-`Exception` croit voir une chaîne complète
alors qu'elle lit une table remplie en ordre de passe (#1), et le cycle
d'héritage est partout « supposé malformé » sans que personne ne le
rejette (#2). À traiter ensemble : un unique helper de marche de chaîne
order-independent (sur AST/IdTable ou en `hir_check` post-lowering) règle
#1 *et* #2 et donne sa place naturelle au check de champs dupliqués (#3).
