# Audit — `axle_sema::hir_builder::types` + résolution / génériques / substitution

**Périmètre exact**
- `crates/axle_sema/src/hir_builder/types/{mod.rs, named_refs.rs, names.rs, tests.rs}`
- Chaîne de substitution générique reliée à la résolution de types (lecture croisée, car le thème « substitution incorrecte / TypeId non résolu propagé » y vit réellement) :
  `crates/axle_sema/src/hir_builder/stdlib_class/instantiate/{mod.rs, subst.rs, method_clone.rs, body_subst.rs}` et `stdlib_class/{synthesize.rs, type_ref.rs, tables.rs (resolve_user_type_in)}`.

**Thématique** : résolution noms → `TypeId`/`HirType`, génériques, substitution `TypeParam(i)→args[i]`, retargeting `User(template)→User(instance)`, types stdlib.

**Sévérité dominante** : S2 (un trou de retargeting latent dans la substitution de corps + un match non exhaustif qui masquera un futur variant porteur de `TypeId`). Pas de S1 mémoire trouvé : les chemins `unsafe`/ptr de ce périmètre sont absents (la résolution est purement structurelle), et les invariants `instantiate_depth` / freeze sont corrects.

**Risque de régression des corrections proposées** : très faible. Tout est iso-sémantique (ajout d'un bras de match, ajout d'une garde, ajout d'un court-circuit de diagnostic dupliqué, ajout de tests). Aucune correction ne change un type produit sur un programme valide existant.

---

## Findings

### 1. `BodySubstituter::visit_call_target` ne retargette pas `Constructor(template_id)` ni `InterfaceMethod`, et son `if let` n'est pas exhaustif (CONV-003) — miscompile latent

**Le fait.** `body_subst.rs:228-243` :

```rust
fn visit_call_target(&mut self, target: &mut HirCallTarget) {
    if let HirCallTarget::Method { class, .. } = target {
        if *class == self.template_id {
            *class = self.instance_id;
        }
    }
}
```

Le commentaire affirme : « `Function(fid)` and `Builtin(_)` carry no class id and stay untouched ». Mais `HirCallTarget` (`crates/axle_hir/src/expr/call_target.rs:25-56`) porte **deux autres variantes avec un `TypeId`** :

- `Constructor(TypeId)` — et codegen lit ce `TypeId` pour piloter l'allocation/le layout : `axle_codegen/src/hir_codegen/expr/calls.rs:68` → `allocation::heap_alloc(cg, *ty, args, expr_id)`.
- `InterfaceMethod { interface: TypeId, method_index }`.

Tout corps de classe générique qui construit sa propre classe via la forme **call-expression** `Foo(args)` (lowerée en `HirCallTarget::Constructor(template_id)`, cf. `expr/dispatch/calls/return_ty.rs:49` côté sema) verra son `Constructor(template_id)` **non retargeté** vers `instance_id`. Codegen allouera alors avec le layout du *template* — dont les champs portent encore `TypeParam` — au lieu de celui de l'instanciation.

**Pourquoi c'est un risque ou un bug.** C'est exactement le scénario que `visit_expr` prend tant de soin à couvrir pour `HeapAlloc`/`StructInit`/`MallocArray` (cf. le long commentaire `body_subst.rs:64-79` : « segfaults at run time when codegen GEPs through the wrong layout »). Le retargeting du *call target* `Constructor` est le maillon manquant du même invariant. De plus, le `if let` n'a aucune garde d'exhaustivité : l'ajout futur d'une variante `HirCallTarget` porteuse de `TypeId` (p. ex. un `StaticMethod { class }`) passera **silencieusement** sans retargeting — violation directe de l'esprit CONV-003/028 que `visit_expr` respecte volontairement (match exhaustif sans `_`).

C'est latent aujourd'hui surtout parce que la construction d'objet passe le plus souvent par `HeapAlloc`/`StructInit` (déjà couverts) ; mais `Constructor` comme cible d'appel existe bel et bien dans le pipeline et est lue par codegen pour le layout.

**Correction/durcissement proposé (iso-sémantique).** Remplacer le `if let` par un `match` exhaustif qui retargette toutes les variantes porteuses d'un `TypeId` nommant le template, et énumère explicitement les variantes inertes (forçant la rupture de compilation à l'ajout d'un futur variant) :

```rust
fn visit_call_target(&mut self, target: &mut HirCallTarget) {
    match target {
        HirCallTarget::Method { class, .. } if *class == self.template_id => {
            *class = self.instance_id;
        }
        HirCallTarget::Constructor(class) if *class == self.template_id => {
            *class = self.instance_id;
        }
        HirCallTarget::InterfaceMethod { interface, .. } if *interface == self.template_id => {
            *interface = self.instance_id;
        }
        // Variantes sans TypeId nommant le template — inertes, énumérées
        // pour que tout futur variant porteur d'un TypeId casse ici.
        HirCallTarget::Method { .. }
        | HirCallTarget::Constructor(_)
        | HirCallTarget::InterfaceMethod { .. }
        | HirCallTarget::Function(_)
        | HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Lambda(_)
        | HirCallTarget::Import(_) => {}
    }
}
```

Iso-sémantique sur les programmes valides actuels (les `Constructor`/`InterfaceMethod` nommant le template dans un corps générique sont aujourd'hui soit absents soit déjà servis par le chemin `HeapAlloc`), et durcit l'invariant contre la régression.

**Sévérité : S2.**

---

### 2. `remap_user_id` rate `Ptr(Some(User(template)))` via un bras `_ => ty.clone()` non exhaustif (CONV-003)

**Le fait.** `subst.rs:56-98`. La fonction énumère HeapOwned/HeapShared/HeapWeak/Borrow/ArenaRef/Nullable/Range/Task/Future/Array/Tuple/Function/Vec, puis :

```rust
_ => ty.clone(),
```

Ce `_` absorbe `HirType::Ptr(Some(inner))`, `HirType::Ptr(None)`, `TypeParam`, et les types sol. **Conséquence : un `ptr<Self>` — `Ptr(Some(User(template_id)))` — n'est jamais retargeté** vers `Ptr(Some(User(instance_id)))`. À comparer avec sa jumelle `substitute` (`subst.rs:145-146`) qui, elle, traite explicitement `Ptr(Some(inner))`. L'asymétrie entre les deux walkers est le signe du trou.

**Pourquoi c'est un risque ou un bug.** Une classe générique bas niveau (collection à pointeur brut, nœud chaîné `ptr<Node<T>>`) qui déclare un champ/paramètre/local de type `ptr<Self>` produira, dans l'instanciation, une signature/annotation qui pointe encore vers le `TypeId` du template. C'est aujourd'hui partiellement masqué : codegen lowère tout `ptr` en `ptr` opaque LLVM, donc le `User(id)` interne est rarement lu. Mais (a) c'est un fait faux propagé dans le HIR (le thème exact de l'audit : « TypeId non résolu/incorrect propagé »), et (b) toute future passe lisant le type d'élément derrière un `ptr` (ou un dump/LSP qui pretty-print le type) verra le template au lieu de l'instance. Le bras `_` empêche par ailleurs le compilateur de signaler le trou si une variante porteuse d'`HirType` est ajoutée.

**Correction/durcissement proposé (iso-sémantique).** Ajouter les bras `Ptr` et rendre le match exhaustif (aligné sur `substitute`), en terminant par l'énumération explicite des types sol au lieu de `_` :

```rust
HirType::Ptr(Some(inner)) => HirType::Ptr(Some(Box::new(remap_user_id(inner, from, to)))),
HirType::Ptr(None) => HirType::Ptr(None),
HirType::TypeParam(_)
| HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
| HirType::F32 | HirType::F64 | HirType::Bool | HirType::Char
| HirType::Unit | HirType::String | HirType::Error => ty.clone(),
HirType::User(_) => ty.clone(), // `User(from)` est déjà capté par le 1er bras
```

(Le 1er bras `HirType::User(id) if *id == from` reste en tête ; le `User(_)` final couvre `id != from`.) Iso-sémantique : sur tout type qui ne contient pas `ptr<User(template)>`, le résultat est identique.

**Sévérité : S3** (latent, masqué par le ptr opaque ; promu en S2 si une collection stdlib à `ptr<Self>` est instanciée).

---

### 3. `ArrayList<Inconnu>` émet **deux** diagnostics sur le même span (E0014 + `generic_arg_no_flat_abi`)

**Le fait.** `instantiate/mod.rs:191-214` :

```rust
let resolved_args: Vec<HirType> = generic_args
    .iter()
    .map(|g| resolve_type(ctx, g, span))   // un nom inconnu pousse E0014 -> HirType::Error
    .collect();
...
for (idx, arg) in resolved_args.iter().enumerate() {
    match mono_dimension_in(arg) {
        Some(dim) => mono_dims.push(dim),
        None => {
            ctx.errors
                .push(SemanticError::generic_arg_no_flat_abi(name, idx + 1, span)); // 2e diagnostic
            return Some(HirType::Error);
        }
    }
}
```

`HirType::Error` retourne `None` de `mono_dimension`/`mono_dimension_in` (`axle_hir/src/ty/classify.rs:191`), donc un argument déjà invalide (E0014 émis par `resolve_type`) déclenche en plus `generic_arg_no_flat_abi`. L'utilisateur reçoit deux erreurs pour une seule cause sur le même emplacement.

**Pourquoi c'est un risque ou un bug.** C'est exactement la classe de double-diagnostic que `resolve_type_silent` (`types/mod.rs:197-207`) a été créé pour éliminer ailleurs (« doubling user-facing diagnostics »). Un message en cascade dégrade la lisibilité et peut faire échouer un sample `compile_fail` qui compte les diagnostics.

**Correction/durcissement proposé (iso-sémantique).** Court-circuiter sur `HirType::Error` avant le calcul du mono-dim, exactement comme le check `contains_type_param` déjà présent juste au-dessus :

```rust
// Un argument qui n'a pas résolu a déjà poussé son diagnostic
// (E0014). Ne pas re-signaler « no flat ABI » par-dessus.
if resolved_args.iter().any(|a| matches!(a, HirType::Error)) {
    return Some(HirType::Error);
}
```

Placé après la garde `contains_type_param` (ligne 199-201). Iso-sémantique : le résultat reste `Some(HirType::Error)` ; seul le 2e diagnostic redondant disparaît.

**Sévérité : S3.**

---

### 4. `collect_named_refs` ignore `AxleType::Simd { lane }` derrière un `_ => {}` (CONV-003)

**Le fait.** `named_refs.rs:12-44` énumère Named/Pointer/Nullable/Range/Task/Future/Array/Tuple/Function puis `_ => {}`. Or `AxleType` (`crates/axle_ast/src/types.rs:68`) possède `Simd { lane: Box<AxleType>, lanes }` dont le `lane` est un `AxleType` arbitraire, et `Future` est déjà couvert mais `Simd` tombe dans le `_`.

**Pourquoi c'est un risque ou un bug.** En pratique le parser ne produit `Simd` que pour la forme `i8x16` (lane primitif), donc aucune synthèse stdlib n'est requise pour un lane aujourd'hui — le risque fonctionnel est nul à cet instant. Mais le `_ => {}` est précisément le piège que le périmètre doit traquer : si un jour un lane nommé devient représentable, la synthèse lazy le ratera **silencieusement** et la résolution échouera plus loin avec un E0014 trompeur. Le wildcard masque aussi tout futur variant `AxleType` porteur de sous-types nommés.

**Correction/durcissement proposé (iso-sémantique).** Énumérer explicitement les feuilles au lieu de `_`, en ajoutant le bras `Simd` (descente sur `lane`) :

```rust
AxleType::Simd { lane, .. } => collect_named_refs(lane, out),
AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64
| AxleType::F32 | AxleType::F64 | AxleType::Boolean | AxleType::Char
| AxleType::String | AxleType::Void | AxleType::Inferred | AxleType::Error => {}
```

Iso-sémantique sur tous les programmes actuels (lane toujours primitif → rien à collecter de toute façon), et la compilation cassera désormais à l'ajout d'un variant non traité.

**Sévérité : S3.**

---

### 5. `substitute` : `TypeParam` hors borne → `HirType::Error` silencieux, sans garde au call-site d'appel de méthode

**Le fait.** `subst.rs:101-111` :

```rust
HirType::TypeParam(idx) => {
    let i = *idx as usize;
    // Out-of-range = arity error already reported upstream.
    if i < args.len() { args[i].clone() } else { HirType::Error }
}
```

Le commentaire suppose « arity error already reported upstream ». C'est vrai pour le chemin d'instanciation (`try_instantiate_inner` vérifie l'arité ligne 181-189 avant tout `substitute`). Mais `substitute` est `pub(crate)` et appelé aussi aux **call-sites** : `expr/dispatch/calls/method.rs:168` et `signature.rs:104`, avec `subst = method_substitution(receiver).type_args`. Là, rien ne garantit que `args.len()` couvre l'indice du `TypeParam` rencontré dans la signature brute de la méthode : si les deux dérivent (template mal instancié, métadonnée stale), le type produit devient `HirType::Error` **sans aucun diagnostic**.

**Pourquoi c'est un risque ou un bug.** Un `HirType::Error` injecté silencieusement dans une signature de méthode au call-site peut être absorbé par l'assignabilité (règle Unit/Error-absorbe-tout) et masquer une vraie incohérence template/instance — précisément le « TypeId/type non résolu propagé » que le thème cible. Le `Error` finit ou bien rejeté tard avec un message non actionnable, ou pire absorbé.

**Correction/durcissement proposé (iso-sémantique).** Le comportement runtime ne doit pas changer (on garde le fallback `Error`), mais l'invariant doit être rendu vérifiable : ajouter un `debug_assert!(i < args.len(), ...)` documentant l'invariant (autorisé par CONV-023 pour un harnais d'invariant debug), et préférer côté call-sites une garde explicite qui retombe sur la signature brute si `subst` est vide/insuffisant (`method_substitution` renvoie déjà `None` quand il n'y a pas de `type_args` — vérifier que les deux call-sites traitent ce `None` sans appeler `substitute` avec un `subst` court). À défaut d'un diagnostic, au minimum déplacer le commentaire « already reported upstream » pour qu'il ne s'applique qu'au chemin instanciation, et documenter l'hypothèse de cohérence aux deux call-sites.

**Sévérité : S3** (pas de crash ; risque de masquage silencieux d'incohérence).

---

### 6. Lacunes de tests unitaires sur tout le cœur « substitution / génériques / parsing de noms » (CONV-032/033)

**Le fait.** Les seuls tests du périmètre sont `types/tests.rs` (résolution `AxleType→HirType` de base). Aucun test n'existe pour des fonctions **pures et trivialement testables** qui portent la logique la plus délicate :

- `subst::substitute`, `subst::remap_user_id`, `subst::contains_type_param` (aucun test — or ce sont les fonctions des findings 2 et 5).
- `names::parse_simd_vec_name` (aucun test : `u8x16` vs `i8x16` `signed`, total-bits 64/128/256/512, `lanes == 0`, overflow `checked_mul`).
- `names::builtin_generic_wrapper` (arité 1 vs ≠1, noms Task/Future/Shared/Weak).
- `instantiate::mono_dimension_in` (classe → `"i64"`, handle vs heap, primitifs).
- `method_clone::rebrand_user_class_symbol` et `parse_stdlib_method_symbol` (les deux conventions `::`/`.`, fallback, mis-split du `find` premier-match).
- `types::resolve_with_type_params` (scope type-param : `T*`, `T?`, `T[]` → `TypeParam`).

**Pourquoi c'est un risque ou un bug.** Ces fonctions encodent les règles de monomorphisation et de mangling : une régression y est invisible jusqu'à un segfault runtime (mauvais layout) ou un undefined-symbol au link. Le happy-path **et** un cas d'erreur sont exigés par CONV-033. L'absence de test sur `remap_user_id`/`substitute` est ce qui a laissé passer le trou `Ptr` du finding 2.

**Correction/durcissement proposé (iso-sémantique).** Ajouter un module `#[cfg(test)]` par fichier concerné. Exemples minimaux :
- `parse_simd_vec_name("u8x16")` → `Vec{ I8, 16, signed:false }` ; `parse_simd_vec_name("i8x3")` (total 24 bits) → `None` ; `parse_simd_vec_name("i32x0")` → `None`.
- `remap_user_id(Ptr(Some(User(from))), from, to)` → doit valoir `Ptr(Some(User(to)))` (test qui échoue tant que le finding 2 n'est pas corrigé — c'est l'intérêt).
- `substitute(TypeParam(5), &[I32])` → `Error` ; `substitute(Array{TypeParam(0)}, &[String])` → `Array{String}`.
- `builtin_generic_wrapper("Task", &[I32])` → `Some` ; `builtin_generic_wrapper("Task", &[I32, I32])` → `None`.

**Sévérité : S3.**

---

### 7. Incohérence mineure : la branche « generic forwarding » renvoie `User(template_id)` sans wrap `HeapOwned`

**Le fait.** `instantiate/mod.rs:199-201` :

```rust
if resolved_args.iter().any(contains_type_param) {
    return Some(HirType::User(template_id));
}
```

Tous les autres chemins de succès passent par `wrap_class_or_handle` (`mod.rs:362-368`) qui enveloppe un id de classe (`class_type_ids`) dans `HeapOwned`. Ici, pour le forwarding intra-template (`class ArrayList<T> implements List<T>`), on renvoie un `User` nu même quand `template_id` est une classe.

**Pourquoi c'est un risque ou un bug.** Le commentaire justifie « la vraie instanciation a lieu aux sites utilisateurs » ; cette valeur ne sert que comme référence de type d'interface à l'intérieur du template, jamais comme allocation concrète. Donc fonctionnellement inerte aujourd'hui. Mais c'est une représentation incohérente avec les deux autres chemins : un futur lecteur qui consomme ce `User` nu comme un type de classe (au lieu de `HeapOwned<User>`) pourrait diverger. À documenter ou aligner.

**Correction/durcissement proposé (iso-sémantique).** Soit router aussi cette branche par `wrap_class_or_handle(ctx, template_id)` (aligne la représentation sans changer la sémantique de monomorphisation, puisque le template n'est jamais alloué), soit — si le `User` nu est délibérément requis ici — ajouter une phrase explicite au commentaire expliquant pourquoi cette branche **n'utilise pas** `wrap_class_or_handle` contrairement à toutes les autres. Vérifier d'abord par test qu'aucun consommateur ne traite ce retour comme une allocation.

**Sévérité : S4.**

---

## Ce qui est SAIN (pour éviter une « correction » destructrice)

- **`ResolveCtx::resolve` (`types/mod.rs:252-337`)** : match **exhaustif sans `_`** sur tout `AxleType`, chaque composite recurse via `self.resolve`. Modèle de référence. Ne pas y toucher.
- **`substitute` (`subst.rs:101-160`) et `contains_type_param` (`subst.rs:19-52`)** : **exhaustifs**, traitent `Ptr` correctement. (Seul `remap_user_id` a le trou — finding 2.)
- **`BodySubstituter::visit_expr` (`body_subst.rs:80-205`)** : match **exhaustif** sur `HirExprKind`, avec retargeting soigné de tous les `TypeId`/`HirType` embarqués (Field.origin, *Alloc.ty, MallocArray.elem, CmpBinary.unified_ty, Cast.to, TypeCheck.against, EnumCtor.enum_ty, ScopedPath.namespace). Excellent et conforme CONV-003/028. (Le seul angle mort est `visit_call_target` — finding 1, dans un autre `fn`.)
- **Garde de profondeur d'instanciation** (`MAX_INSTANTIATE_DEPTH = 64`, `instantiate/mod.rs:49,102-115`) : incrément/décrément **équilibrés** sur tous les chemins de retour (le `?` et les `return` sont dans `try_instantiate_inner`, le décrément dans `try_instantiate`). Pas de fuite de compteur. Récursion bornée → pas de stack overflow sur `class Bad<T>{ x: Bad<Box<T>> }`.
- **Bornes sécurisées** : `template_def` (`mod.rs:147-151`) et `method_substitution` (`mod.rs:375-384`) font un `.get(...)` avec `?`/`map` — pas d'`unwrap`/index nu sur `program.types`. `clone_method_for_instance` fait `.get(template_fid.0 as usize)?`. Conforme CONV-021.
- **Contrat « freeze »** respecté indirectement : l'instanciation `push_type`/`push_function` avant la passe de lecture, puis back-fill du slot `methods` via `types_def_mut`. Pas d'index déjà observé décalé.
- **Aucun `Span::dummy()` en production** dans ce périmètre (présent uniquement dans `types/tests.rs`, autorisé). Aucun `panic!`/`unreachable!`/`todo!`. Le `panic!` de `tests.rs:134` est dans un test (CONV-033 OK).
- **`HirType::Error` correctement utilisé comme sentinelle absorbable** plutôt qu'un `TypeId(0)` ou un `Unit` masquant ; le commentaire `types/mod.rs:415-421` et `type_ref.rs:13-19` documentent précisément pourquoi (éviter `Unit-absorbs-anything`). Pas de `TypeId::new(0)` construit ici (CONV-025 OK).
- **Pas de chemin `unsafe`/ptr brut/free/refcount** dans ce périmètre : la résolution de types est purement structurelle. Aucun S1 mémoire à signaler honnêtement.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque de régression de la correction |
|---|---------|---------------|----------|----------------------------------------|
| 1 | `visit_call_target` ne retargette pas `Constructor`/`InterfaceMethod` ; `if let` non exhaustif → mauvais layout à l'alloc | `instantiate/body_subst.rs:228-243` | **S2** | Très faible (ajout de bras + match exhaustif) |
| 2 | `remap_user_id` rate `Ptr(Some(User(template)))` via `_ => clone()` | `instantiate/subst.rs:56-98` | **S3** (→S2 si `ptr<Self>` instancié) | Très faible (aligner sur `substitute`) |
| 3 | Double diagnostic E0014 + `generic_arg_no_flat_abi` sur arg inconnu | `instantiate/mod.rs:191-214` | S3 | Très faible (court-circuit sur `Error`) |
| 4 | `collect_named_refs` ignore `Simd{lane}` derrière `_ => {}` | `types/named_refs.rs:42` | S3 | Nulle (lane primitif aujourd'hui) |
| 5 | `substitute` TypeParam hors borne → `Error` silencieux, hypothèse non gardée aux call-sites | `instantiate/subst.rs:103-111` | S3 | Faible (debug_assert + garde call-site) |
| 6 | Aucun test sur substitute/remap/parse_simd/mono_dimension/rebrand | `instantiate/*`, `types/names.rs` | S3 | Nulle (ajout de tests) |
| 7 | Branche forwarding renvoie `User(template)` nu, pas `wrap_class_or_handle` | `instantiate/mod.rs:200` | S4 | Faible (aligner ou documenter) |

**Ordre de traitement recommandé** : 1 (durcir l'invariant de retargeting, le plus proche d'un miscompile), puis 6 (les tests, qui rendent 2 et 5 vérifiables), puis 2, 3, 4, 5, 7.
