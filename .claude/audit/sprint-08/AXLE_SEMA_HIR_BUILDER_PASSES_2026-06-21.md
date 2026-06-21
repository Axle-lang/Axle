# Audit consolidation — `axle_sema::hir_builder::passes`

**Thématique** : passes internes du builder HIR exécutées après la construction
(les trois passes déclaratives séquentielles `preregister_ids` → `preregister_signatures`
→ `lower_declarations`, plus la passe intercalaire `preregister_field_layouts` et le
sous-module cross-crate `xcrate`).
**Sévérité dominante** : S2 (un trou de détection de doublon de symbole global ; duplication
algorithmique entre deux walks de membres de classe). Aucun S1 : ce périmètre est purement
du bookkeeping d'ids et de tables — **aucun `unsafe`, aucun deref, aucun cast de pointeur,
aucune alloc/free, aucun refcount**. La sûreté mémoire n'a pas de surface ici.
**Risque de régression des corrections proposées** : faible. Les findings S2/S3 sont
iso-sémantiques (ajout d'un diagnostic manquant derrière un nouveau cas d'erreur ;
factorisation d'un walk dupliqué) ; les S4 sont cosmétiques.

Périmètre lu intégralement :
`passes/mod.rs` (248), `passes/preregister_ids.rs` (430), `passes/preregister_signatures.rs`
(179), `passes/lower_decls.rs` (260), `passes/field_layouts.rs` (100), `passes/xcrate.rs` (57).
Usages croisés vérifiés : `pipeline/orchestrate.rs` (ordre des passes), `tables.rs`
(IdTable / SignatureTable), `type_def/class.rs` (l'autre `lower_class_members`),
`declaration_visitor.rs`, `axle_hir::program` (`push_*` / `set_*`).

---

## 1. Doublon de `global` non détecté — `insert_global` écrase silencieusement (pas d'E0003)

### Le fait

`RegisterVisitor::on_variable` (pass 1) enregistre chaque global **sans aucun contrôle de
collision** :

`passes/preregister_ids.rs:285-305`
```rust
fn on_variable(&mut self, ctx, _decl, v, span) {
    let (ty, init) = eval_global_const(ctx, v, span);
    let id = axle_hir::GlobalId::new(
        u32::try_from(ctx.program.globals.len())...);
    ctx.program.globals.push(axle_hir::HirGlobal { id, name: v.name.clone(), ty: ty.clone(), init, span });
    ctx.naming.ids.insert_global(v.name.clone(), id, ty);   // ← insert inconditionnel
}
```

`insert_global` fait un `HashMap::insert` brut, last-write-wins, et ne renvoie rien
(`tables.rs:241-244`). À comparer avec `reg_fn` / `reg_type` qui passent par
`try_insert_function` / `try_insert_type` et poussent un `SemanticError::duplicate_declaration`
(E0003) sur collision (`passes/mod.rs:83-107`).

Conséquences pour `let foo = 0; let foo = 1;` :
- **deux** `HirGlobal` poussés sur `program.globals` (le premier devient orphelin — son
  `GlobalId` n'est plus pointé par aucun nom) ;
- `globals_by_name["foo"]` pointe sur le second ; **aucun E0003**.

De plus la détection de doublon est **asymétrique entre namespaces** : `try_insert_function`
ne teste que `functions_by_name` (`tables.rs:188-189`), `try_insert_type` que `types_by_name`
(`tables.rs:207-208`), et `on_variable` ne teste rien. Le seul point qui croise les quatre maps
(`is_name_taken`, `tables.rs:300`) n'est appelé que par `register_import_binding`. Donc
`let foo = 0; fn foo() : void {}` ne déclenche pas non plus de collision (chaque map s'ignore).

### Pourquoi c'est un risque ou un bug

Un programme qui redéclare un global devrait être rejeté (c'est exactement ce que
`duplicate_declaration.axle` exige pour les fonctions, E0003). Ici il compile, avec un
`HirGlobal` orphelin embarqué dans le programme et une résolution de nom silencieusement
biaisée vers la dernière déclaration. C'est un état illégal accepté (S2 logique), et il
contredit le contrat end-to-end (un doublon = E0003).

### Correction / durcissement proposé (iso-sémantique)

Aligner `on_variable` sur `reg_fn` / `reg_type` : router via un helper qui croise les maps.
Le plus propre est de réutiliser `is_name_taken` (déjà la source de vérité cross-namespace) :

```rust
fn on_variable(&mut self, ctx, _decl, v, span) {
    if ctx.naming.ids.is_name_taken(&v.name).is_some() {
        ctx.err(SemanticError::duplicate_declaration(&v.name, span));
        return;                       // ne pas pousser de HirGlobal orphelin
    }
    let (ty, init) = eval_global_const(ctx, v, span);
    ...
}
```

C'est iso-sémantique pour tout programme **valide** (un programme sans doublon n'emprunte
jamais la nouvelle branche) et transforme un cas aujourd'hui silencieux en l'E0003 attendu.
À couvrir par un sample `compile_fail/globals/duplicate_global.axle` (`// EXPECT_ERROR: E0003`)
et un test sema `test_duplicate_global_emits_e0003`.

**Sévérité : S2.**

---

## 2. Double walk des membres de classe en pass 3 — logique de fid positionnel dupliquée

### Le fait

En pass 3, `lower_decls::on_class` enchaîne deux walks complets de `c.members` :

`passes/lower_decls.rs:91-95`
```rust
ctx.with_type_param_scope(&type_params, |ctx| {
    let def = type_def::class_def(ctx, id, c, span);   // walk #1 (métadonnées)
    ctx.program.set_type(id, def);
    lower_class_members(ctx, c, id, span);             // walk #2 (corps)
});
```

- `type_def::class_def` appelle **son propre** `lower_class_members`
  (`type_def/class.rs:19`, distinct de celui de `passes/`) qui parcourt `decl.members` pour
  construire `field_layouts`, `method_tables`, `method_ids`, en résolvant le fid positionnel
  par un compteur `method_pos` (`type_def/class.rs:131-163`).
- `passes/lower_decls::lower_class_members` (`passes/lower_decls.rs:161-185`) reparcourt
  `c.members` pour lower les **corps** (`convert_method` / `convert_constructor` /
  `convert_destructor`), en re-résolvant le fid positionnel par **un second** compteur
  `method_pos` (`passes/lower_decls.rs:174,200-201`).

La règle « le i-ème `ClassMember::Method` ↦ `class_method_decl_fids[id][i]` » est donc
**implémentée deux fois**, dans deux fichiers, avec deux compteurs `method_pos` indépendants
qui doivent rester en lock-step. Les deux portent le même nom `lower_class_members` mais font
des choses différentes — collision de nommage trompeuse.

### Pourquoi c'est un risque ou un bug

Pas de bug observable aujourd'hui (les deux walks itèrent le même `decl.members` dans le même
ordre, donc les deux `method_pos` coïncident). Mais c'est un **canal de drift** : tout
changement de la politique de saut (p. ex. ignorer un membre synthétique, ou avancer le
compteur différemment sur un overload invalide) doit être répliqué à l'identique aux deux
endroits, sinon les corps atterrissent dans des slots décalés par rapport aux `MethodEntry`
de la table d'overloads — exactement le bug que `class_method_decl_fids` existe pour empêcher
(cf. l'historique cité `tables.rs:362-365`). La duplication d'un invariant aussi sensible est
une dette S3 qui frôle le S2.

### Correction / durcissement proposé (iso-sémantique)

Extraire la résolution positionnelle dans un itérateur partagé, p. ex. sur `SignatureTable` :

```rust
// tables.rs (à côté de class_method_decl_fids)
pub(crate) fn class_methods_with_fids<'a>(&'a self, id: TypeId, decl: &'a ClassDecl)
    -> impl Iterator<Item = (&'a FunctionDecl, Option<FunctionId>)> {
    let fids = self.class_method_decl_fids.get(&id);
    decl.members.iter()
        .filter_map(|m| match m { ClassMember::Method(fd) => Some(fd), _ => None })
        .enumerate()
        .map(move |(i, fd)| (fd, fids.and_then(|v| v.get(i).copied())))
}
```

Les deux call sites consomment alors la même source de vérité d'appariement
`(méthode, fid)` ; le compteur `method_pos` dupliqué disparaît. Iso-sémantique (même ordre,
mêmes fids), et le nommage `lower_class_members` peut être désambiguïsé
(`build_class_def` côté `type_def`, `lower_member_bodies` côté `passes`).

**Sévérité : S3.**

---

## 3. Pass 1 (`on_variable`) résout des types et émet des diagnostics — frontière de phase floue

### Le fait

La pass 1 est documentée comme « seed `FunctionId` / `TypeId` slots » (`passes/mod.rs:5,44-46`)
— purement réservation d'ids. Or `on_variable` y fait du **vrai travail sémantique** :
résolution de type **non silencieuse** et émission de diagnostics.

`passes/preregister_ids.rs:329-349` (`eval_global_const`) :
```rust
let declared = match &v.var_type {
    Some(axle_ast::AxleType::Inferred) | None => None,
    Some(t) => Some(types::resolve_type(ctx, t, span)),   // ← resolve_type NON silencieux
};
match &v.initializer {
    Some(init) => eval_const_expr(...),
    None => { ctx.err(SemanticError::global_requires_const_initializer(...)); ... }
}
```

`resolve_type` (par opposition à `resolve_type_silent` utilisé par les passes 2 et 2.5)
déclenche la synthèse stdlib paresseuse et pousse `E0014` / `stdlib_type_needs_use`
(`types/mod.rs:69-98`). Comme la pass 1 parcourt les déclarations **en ordre source** et n'a
réservé que les types vus *avant* le global courant, un global typé par une classe utilisateur
déclarée *plus loin* échouerait la résolution dès la pass 1.

### Pourquoi c'est un risque ou un bug

En pratique non déclenchable aujourd'hui : un global doit avoir un initialiseur **const**
littéral (int/float/bool/char/string/négation — `eval_const_expr`, `preregister_ids.rs:354-411`),
et un global typé par une classe utilisateur tomberait sur `mismatch` (déclaré = type
référence, trouvé = "integer"/…). Donc le forward-ref de type utilisateur sur un global est
**toujours déjà un cas d'erreur**. Le risque est structurel, pas fonctionnel : un fait
sémantique (résolution de type + diagnostic) est calculé dans la passe censée ne faire que de
la réservation, ce qui fragilise l'ordre (toute future extension des globals — types
utilisateur, initialiseurs non triviaux — réveillerait la dépendance d'ordre).

### Correction / durcissement proposé (iso-sémantique)

Deux options, au choix selon l'appétit :
1. **Minimal / le plus sûr** : déplacer l'évaluation du global vers une passe propre exécutée
   *après* `preregister_ids` (donc tous les types réservés), pendant que la pass 1 ne fait que
   réserver le `GlobalId` + le nom. Iso-sémantique pour les programmes valides, élimine la
   dépendance d'ordre.
2. **A minima documentaire** : si la valeur de globals primitifs-only est un invariant assumé,
   le stamper explicitement dans le `//!` de `preregister_ids` (« les globals sont
   restreints aux types primitifs, donc leur résolution ne dépend pas de l'ordre ») pour que
   le lecteur ne prenne pas la pass 1 pour purement réservatrice alors qu'elle émet des E0014.

Note connexe : `ty_name` (`preregister_ids.rs:309-322`) mappe les primitifs et retombe sur
`"value"` pour tout le reste — cohérent avec « globals primitifs-only », ce qui renforce
l'option 2.

**Sévérité : S3** (frontière de phase / robustesse d'ordre ; non déclenchable en l'état).

---

## 4. Compteurs miroir `next_fn` / `next_type` morts en release (asserts `debug_assert_eq!` seuls)

### Le fait

`RegisterVisitor` porte `next_fn` / `next_type` (`preregister_ids.rs:25-28`). Ils ne servent
qu'à un `debug_assert_eq!` de contrôle de drift, l'id réel venant toujours de la valeur de
retour de `push_function` / `push_type` :

`preregister_ids.rs:66-79`
```rust
let id = ctx.program.push_function(placeholder);
debug_assert_eq!(id.0, self.next_fn, "placeholder drift");
self.next_fn += 1;
id
```

`push_function` calcule `id = FunctionId::new(self.functions.len())` (`program/mod.rs:294`) :
l'id correct est garanti par la longueur du vecteur, indépendamment de `next_fn`. En release,
`debug_assert_eq!` est compilé à néant — `next_fn` / `next_type` deviennent du **state
écrit-jamais-lu**.

### Pourquoi c'est un risque ou un bug

Pas un bug : la correction de l'id ne dépend pas de ces compteurs. C'est de la dette mineure —
deux champs qui suggèrent (à tort) qu'ils participent à l'allocation des ids, alors qu'ils sont
purement un garde-fou debug. Le `new(next_fn, next_type)` (`preregister_ids.rs:31-33`) ajoute
même une inversion d'arguments piégeuse (`new(next_fn, next_type)` stocke
`Self { next_type, next_fn }` — ordre inversé volontairement).

### Correction / durcissement proposé (iso-sémantique)

Option propre : supprimer les deux champs et l'état, et garder un garde-fou via la longueur :
```rust
let id = ctx.program.push_function(placeholder);
debug_assert_eq!(id.0 as usize, ctx.program.functions.len() - 1, "placeholder drift");
id
```
`RegisterVisitor` n'a alors plus besoin de `new(..)` ni de `Default` paramétré ; le seed des
counters (`passes/mod.rs:54-58`) disparaît avec eux. Iso-sémantique (l'id est inchangé), et
supprime un état trompeur + l'inversion d'arguments de `new`.

À défaut de suppression, documenter dans le doc de `RegisterVisitor` que ces champs sont
**uniquement** un garde-fou debug, pour lever l'ambiguïté.

**Sévérité : S4.**

---

## 5. `take_fn` : placeholder construit avec `id: FunctionId::new(0)` immédiatement écrasé

### Le fait

`preregister_ids.rs:67-75`
```rust
let placeholder = axle_hir::HirFunction {
    kind: axle_hir::HirFunctionKind::Free,
    id: FunctionId::new(0),       // ← écrasé par push_function (program/mod.rs:295: f.id = id)
    ...
    ..Default::default()
};
let id = ctx.program.push_function(placeholder);
```

`push_function` fait `f.id = id` (`program/mod.rs:295`), donc le `FunctionId::new(0)` du
littéral n'a aucun effet.

### Pourquoi c'est un risque ou un bug

Pas de bug (ce n'est pas un `TypeId(0)`, donc CONV-025 ne s'applique pas ; et la valeur est
écrasée). C'est un champ initialisé à une valeur trompeuse qui laisse croire à un id réel.
Le `..Default::default()` est par ailleurs bien utilisé (CONV-026 respecté : `may_throw`,
`uses_arena`, etc. ne sont pas écrits à la main).

### Correction / durcissement proposé (iso-sémantique)

Laisser `id` tomber dans le `..Default::default()` (un `FunctionId::default()` vaut déjà
l'id sentinelle) plutôt que de l'écrire explicitement, ou ajouter un commentaire `// id écrasé
par push_function` à l'endroit. Purement cosmétique.

**Sévérité : S4.**

---

## 6. `register_import_binding` : scan linéaire de toutes les fonctions stdlib par symbole importé

### Le fait

`passes/mod.rs:124-130`
```rust
let is_stdlib_synth = stdlib.find_class_any_module(orig).is_some()
    || stdlib.find_interface_any_module(orig).is_some()
    || stdlib.find_enum_any_module(orig).is_some()
    || stdlib.modules.iter().any(|m| m.hir.functions.iter().any(|f| f.name == orig));
```

Pour chaque symbole d'un `use`, la dernière clause parcourt **toutes** les fonctions de
**tous** les modules stdlib. Avec N symboles importés et M fonctions stdlib totales, c'est
O(N·M).

### Pourquoi c'est un risque ou un bug

Pas un bug. Coût mesurable seulement si un fichier importe beaucoup de symboles ; la stdlib
est bornée. À noter comme dette de perf, pas à corriger en priorité.

### Correction / durcissement proposé (iso-sémantique)

Si la pression se confirme (le profiler le dira — `@perf`), précalculer un `HashSet<&str>` des
noms de fonctions stdlib une fois par build et le passer à `register_import_binding` au lieu de
re-scanner. Iso-sémantique (même résultat booléen). Tant que ce n'est pas mesuré, **ne pas**
optimiser prématurément.

**Sévérité : S4.**

---

## 7. Couverture de tests : helpers purs des passes non testés unitairement

### Le fait

Aucun module de test n'existe sous `passes/`. Les helpers **purs et isolément testables**
n'ont pas de test unitaire dédié :
- `classify_use_bindings` / `walk_use_classify` / `classify_leaf` (`passes/mod.rs:176-245`) —
  la distinction symbole vs module (prefix-of / exact-match) est de la logique non triviale
  (canonicalisation de chemin, `starts_with(format!("{}/", joined))`) ;
- `eval_const_expr` / `eval_global_const` / `mismatch` (`preregister_ids.rs:324-430`) — la
  table de coercition littéral→type déclaré (int→f64, etc.) et les cas de mismatch ;
- `collect_use_leaves` (`xcrate.rs:41-57`) — l'aplatissement d'un `UseTree` groupé/imbriqué ;
- `register_import_binding` — le chemin idempotent (`use` listé deux fois) vs conflit
  (`passes/mod.rs:140-153`).

La couverture actuelle est end-to-end (`tests/error_cases.rs` : E0003 import-vs-global,
`test_unknown_type_in_signature_emits_once`, `tests/core/declarations.rs` : régression
forward-ref). Le **doublon de global vs global** (finding #1) n'est couvert par aucun test ni
sample.

### Pourquoi c'est un risque ou un bug

CONV-032/033 demandent happy path + au moins un cas d'erreur par unité. Ces helpers sont des
fonctions libres déterministes : un test direct attraperait une régression de classification
`use` ou de coercition const beaucoup plus précisément qu'un round-trip `analyze_code`.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un `#[cfg(test)] mod tests` (ou un fichier `passes/tests.rs`) couvrant :
- `classify_use_bindings` : `use std::math::sqrt` → symbole ; `use std::math` → module ;
  `use std` (préfixe de plusieurs modules) → module ; un nom inconnu → symbole.
- `eval_const_expr` : chaque ligne de la table (int→i32 par défaut, int→f64 sur déclaré float,
  négation, mismatch bool/déclaré-int) — happy + au moins un mismatch.
- `collect_use_leaves` : groupe imbriqué `use dep::{a, b::{c}}` → `[(a,a),(c,c)]`.
- finding #1 : `test_duplicate_global_emits_e0003` + sample `compile_fail/globals/`.

Purement additif, aucun changement de comportement.

**Sévérité : S3.**

---

## Ce qui est SAIN (calibrage — ne rien « corriger » ici)

Pour éviter une correction destructrice, les points suivants ont été vérifiés et sont
**corrects** :

- **Sûreté mémoire** : aucun `unsafe`, deref, cast de pointeur, GEP, alloc/free, refcount sur
  tout le périmètre `passes/`. Rien à durcir côté mémoire. (Priorité n°1 : néant.)
- **Allocation d'ids write-once** : `take_fn` / `take_type` poussent un slot réel *avant*
  de bumper, et l'id vient de `push_*` (longueur du vecteur). Le bug historique cité
  (`preregister_ids.rs:57-65`, `outer()+another()` ↦ 199 au lieu de 102) est bien fermé :
  la réservation up-front empêche un fn imbriqué de squatter le slot de l'externe.
- **Overloads de méthodes** : le « trou » apparent en pass 2 (`record_with_self` ne remplit
  via `lookup_function` que le slot du **dernier** overload, `preregister_signatures.rs:63-103`)
  est **bénin** : les appels de méthode résolvent via `method_tables` / `resolve_overload`
  (table riche `MethodEntry` remplie en pass 3), pas via les `params` du placeholder. Le
  placeholder de signature ne sert qu'à la résolution forward de type *fonction-libre*
  (`lookup_function`), et les méthodes ne sont pas appelées par clé qualifiée au call site.
  Ne pas « réparer » en bouclant sur les overloads en pass 2 — ce serait du travail mort.
- **`preregister_field_layouts` order-independent** : l'itération `for (&id, decl) in &classes`
  sur un `HashMap` (`field_layouts.rs:49`) est en ordre non déterministe, mais la passe est
  **conçue** order-independent (récursion base-first + dédup via `done`), donc la table
  produite est déterministe. Le garde `depth > MAX_INHERITANCE_DEPTH` + `done.insert(id)`
  (`field_layouts.rs:66`) borne correctement un cycle d'héritage malformé (pas de boucle
  infinie). La recomputation par `class_def` en pass 3 est documentée et assumée (garantie de
  *disponibilité* vs source canonique — `field_layouts.rs:14-15`).
- **Négation const** `CV::Int(-i)` (`preregister_ids.rs:395`) : `i: i64` provient d'un littéral
  positif (le lexer rejette `> i64::MAX`), donc `i ∈ [0, i64::MAX]` et `-i` ne déborde jamais.
  Pas de panic d'overflow masqué ici.
- **Gestion d'erreur** : tous les `lookup_*` ratés des passes émettent un
  `SemanticError::pre_pass_missing` propagé (pas de `unwrap`/`panic`) —
  `lower_decls.rs:41-47,59-65,…`, `preregister_signatures.rs:98-101`. CONV-021/023 respectés.
  Les `expect("…count exceeds u32…")` (`preregister_ids.rs:56-57,294-296`, `mod.rs:55-57`)
  portent un message-invariant (CONV-022 OK).
- **Exhaustivité du dispatch** : `walk_declarations` (`declaration_visitor.rs:80-90`) est un
  `match` exhaustif sans bras `_` — un nouveau `DeclarationKind` casse la compilation
  (CONV-003 respecté). `walk_use_classify` et `collect_use_leaves` couvrent tous les variants
  de `UseTree` / `UseItem`.
- **`xcrate.rs`** : `register_xcrate_use` route chaque item via `resolve_crate_item` et émet
  E0027/E0028 sur Missing/Private (`xcrate.rs:22-34`) ; pas de cas silencieux. Le bras
  `_ =>` final (`xcrate.rs:29-32`) couvre `Missing` + `None` avec le même diagnostic
  item-not-found — sémantiquement correct, mais c'est l'un des rares `_` du périmètre (voir
  note ci-dessous).
- **CONV-026 / Default** : `take_fn` absorbe les champs d'analyse via `..Default::default()`.
- **Centralisation des diagnostics** : les passes utilisent les factories `SemanticError::*`
  et `pre_pass_label::*` (`lower_decls.rs:16,42,…`), pas de `format!` multi-ligne in-situ
  côté passes. (Le `format!("constructor `{}`", key)` est dans `type_def/class.rs:167,180`,
  **hors périmètre** — à signaler à l'audit type_def.)

**Note CONV-003 mineure (S4)** : le bras `_ =>` de `register_xcrate_use` (`xcrate.rs:29`)
fusionne `CrateItem::Missing` et `None` ; c'est volontaire et commenté. Si `CrateItem` gagne
un variant futur, ce `_` le masquerait — un `match` exhaustif (`Missing | _absent`) serait plus
robuste, mais le gain est marginal car `CrateItem` est un enum fermé local. Pas prioritaire.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression | Action |
|---|---------|---------------|----------|------------|--------|
| 1 | Doublon de `global` non détecté (pas d'E0003), `HirGlobal` orphelin, détection cross-namespace asymétrique | `preregister_ids.rs:285-305` ; `tables.rs:241-244` | **S2** | faible | router `on_variable` via `is_name_taken` + E0003 ; sample + test |
| 2 | Double walk des membres de classe en pass 3 ; logique de fid positionnel dupliquée (2 `method_pos`) | `lower_decls.rs:91-95,161-201` ; `type_def/class.rs:127-163` | S3 | faible | itérateur partagé `(méthode, fid)` ; désambiguïser les 2 `lower_class_members` |
| 3 | Pass 1 `on_variable` résout des types (non silencieux) + émet E0014 — frontière de phase floue, fragilité d'ordre | `preregister_ids.rs:329-349` | S3 | faible | déplacer l'éval globale après `preregister_ids`, ou stamper l'invariant primitif-only |
| 7 | Helpers purs non testés unitairement ; doublon-global non couvert | `passes/mod.rs:176-245` ; `preregister_ids.rs:324-430` ; `xcrate.rs:41-57` | S3 | nulle | ajouter `mod tests` (classify_use, eval_const, collect_leaves) + sample/test du #1 |
| 4 | Compteurs miroir `next_fn`/`next_type` morts en release ; `new(..)` à arguments inversés | `preregister_ids.rs:25-33,66-79` | S4 | faible | supprimer l'état, garde-fou via longueur du vecteur |
| 5 | Placeholder `id: FunctionId::new(0)` écrasé immédiatement | `preregister_ids.rs:69` | S4 | nulle | laisser tomber dans `..Default::default()` ou commenter |
| 6 | `register_import_binding` : scan O(N·M) des fonctions stdlib | `passes/mod.rs:124-130` | S4 | nulle | (si profilé) précalculer un `HashSet` des noms stdlib |

**Conclusion** : aucun défaut de sûreté mémoire (le périmètre n'en a pas la surface). Le seul
finding logique réel est le **#1** (doublon de global silencieux) — petit, localisé, corrigeable
de façon iso-sémantique en alignant `on_variable` sur la logique `reg_fn`/`reg_type` déjà en
place. Le reste est de la dette structurelle (double walk, frontière de phase) et de la
couverture de tests à compléter. L'allocation write-once des ids et l'order-independence de
`preregister_field_layouts` sont solides et ne doivent pas être touchées.
