# Audit sprint-08 — `axle_sema::hir_builder::expr::dispatch` + `dispatch::calls`

**Thématique** : résolution d'appels (fonction libre / méthode instance / méthode
statique / intrinsics `Shared`/`Weak` / interfaces / builtins de classe / SIMD /
concurrence), injection du receiver `This`, conformité CONV-012, sélection de
surcharge, cohérence `HirCallTarget` ↔ liste d'arguments.

**Sévérité dominante** : S2 (un bug logique latent de substitution générique +
plusieurs incohérences de garde) — aucun S1 (aucune `unsafe`, aucun deref/GEP,
aucun pointeur brut, aucun `unwrap`/`panic` masquant une erreur dans le
périmètre ; le seul `.expect(...)` porte son invariant).

**Risque de régression** : FAIBLE pour les corrections proposées (toutes
iso-sémantiques : suppression de double-conversion, remplacement d'un scan
linéaire par l'accès indexé canonique, ajout d'une garde d'arité manquante sur
un chemin aujourd'hui inerte, ajout de tests). Le finding générique (F1) est
volontairement laissé en l'état comportemental et accompagné d'un test de
verrouillage, pas d'un changement de code.

---

## Périmètre lu intégralement

`dispatch/mod.rs`, `dispatch/concurrency.rs`, `dispatch/calls_tests.rs`, et tout
`dispatch/calls/` : `mod.rs`, `method.rs`, `free_function.rs`, `resolution.rs`,
`signature.rs`, `return_ty.rs`, `primitives.rs`, `shared_call.rs`,
`weak_call.rs`, `task_methods.rs`, `interface_dispatch.rs`,
`vector_builtins/mod.rs` (+ survol des sous-modules `splat/lane/mask/...`).
Références croisées vérifiées : `HirProgram::type_def` / `base_chain` /
`class_base` / `set_type` (`axle_hir`), `method_substitution`
(`stdlib_class::instantiate`), `walk_args_for_errors` / `is_subclass_or_same`
(`LowerCtx`), `int_bit_width`, `id_for_method`.

---

## Findings

### F1 — La substitution générique est clé sur la *classe définissante*, pas sur le receiver — incohérent avec sa propre doc, faux dès qu'une méthode générique est héritée

**Le fait.** Dans le chemin méthode-sur-valeur, la résolution renvoie le triplet
`(class, method_id, fn_id)` où `class` est la *classe qui déclare* la méthode,
obtenue en remontant `base_chain` :

`calls/resolution.rs:56-64`
```rust
ctx.program.base_chain(class).find_map(|c| {
    let entry = ctx.naming.sigs.method_overloads(c, method)? … ;
    Some((c, entry.method, entry.function))   // c = classe définissante
})
```

Puis la substitution générique est calculée depuis ce `class` :

`calls/method.rs:162-169`
```rust
let subst =
    crate::hir_builder::stdlib_class::method_substitution(ctx, class).unwrap_or_default();
…
check_call_signature_subst(ctx, fn_id, &mut hir_args, span, &subst);
```

Or `method_substitution` lit les `type_args` du `TypeId` passé
(`stdlib_class/instantiate/mod.rs:382` : `HirTypeDef::Class { type_args, .. } …`),
et la doc de `check_call_signature_subst` (`calls/signature.rs:70-73`) ainsi que
le commentaire d'appel disent explicitement « **the receiver's `type_args`**
drive the substitution ». Tant que la méthode est déclarée *localement* sur le
receiver, `class == receiver.ty.peel_class_id()` et tout coïncide. Dès qu'une
méthode **générique est héritée** (`class` = base ≠ receiver), `subst` provient
des `type_args` de la base — qui peuvent être vides (base monomorphisée) ou dans
un ordre de paramètres-type différent de celui du receiver.

**Pourquoi c'est un risque.** Le `TypeParam(i)` substitué dans la signature de la
méthode héritée pointe vers le mauvais argument-type : soit la substitution est
sautée (`subst` vide → `expected T0, got string` ré-apparaît, diagnostic
illisible — exactement le défaut que la passe voulait corriger), soit un mauvais
type est substitué (faux positif/négatif de typecheck d'argument). C'est un bug
logique latent (S2), pas une corruption mémoire : le `HirCallTarget` reste
correct, seul le contrôle de type d'argument dérive. Il est latent uniquement
parce que « classe générique + méthode héritée + appel typé » n'est pas couvert
par les samples actuels.

**Correction/durcissement proposé (iso-sémantique).** Ne PAS changer le
comportement à l'aveugle (aucune feature). Deux options, par ordre de préférence :
1. **Verrouiller d'abord par un test** `test_method_call_inherited_generic_method_*`
   qui exerce une classe générique dont une méthode est héritée, et capter le
   comportement réel ; puis aligner la source sur le résultat correct
   (substituer depuis `receiver.ty.peel_class_id()` plutôt que `class`) dans le
   *même* commit. La substitution doit suivre le **receiver concret** : c'est lui
   qui porte les `type_args` du site d'appel. À iso-sémantique sur les samples
   verts (où `class == receiver_id`), ce changement est neutre.
2. À défaut, corriger la doc/commentaire pour qu'ils décrivent l'état réel
   (« defining class's type_args ») afin que `search returns the truth`
   (CONV-036) — mais cela fige un comportement probablement faux.

**Sévérité : S2.**

---

### F2 — Double conversion des arguments sur le miss « méthode primitive inconnue » → diagnostics dupliqués + inflation de NodeId

**Le fait.** Chemin receiver primitif (string/numérique) de `method_call` :

`calls/method.rs:70-87`
```rust
if is_string_receiver || is_numeric_receiver {
    let recv_ty = receiver.ty.clone();
    let extra: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect(); // (1)
    let result = if is_string_receiver { primitives::try_string_method(…, extra, …) } …;
    if let Some(call) = result { return call; }
    …
    ctx.err(SemanticError::method_not_found(&recv_ty_str, method, span));
    ctx.walk_args_for_errors(args);   // (2) reconvertit les MÊMES args
    return ctx.make_error(span, HirType::Unit);
}
```

`walk_args_for_errors` (`ctx/lower_ctx.rs:312-316`) rappelle
`convert_expression` sur chaque argument. Les arguments ont déjà été convertis en
(1) ; en (2) ils sont convertis une seconde fois.

**Pourquoi c'est un risque.** `convert_expression` a des effets de bord :
émission de diagnostics pour un argument lui-même erroné, `note_builtin_usage`,
et surtout l'attribution de nouveaux `HirNodeId`. Sur un appel comme
`"x".bogus(undefinedVar)`, le diagnostic d'argument (`undefinedVar` non défini)
est émis **deux fois**, et le compteur de NodeId est gonflé inutilement. C'est le
seul chemin du périmètre qui convertit puis re-walk les mêmes args : tous les
autres chemins d'erreur (free_function `callee_not_callable`, `undefined_function`,
etc.) ne convertissent les args qu'une fois via `walk_args_for_errors`.

**Correction/durcissement proposé (iso-sémantique).** Les `extra` étant déjà
convertis, supprimer le second `walk_args_for_errors(args)` : les expressions
converties (donc déjà visitées pour erreurs) sont simplement abandonnées par le
`make_error`. Remplacer
```rust
ctx.err(SemanticError::method_not_found(&recv_ty_str, method, span));
ctx.walk_args_for_errors(args);
```
par
```rust
ctx.err(SemanticError::method_not_found(&recv_ty_str, method, span));
// `extra` already converted the args once — re-walking would emit each
// nested-arg diagnostic twice and mint duplicate NodeIds.
drop(extra); // ou laisser `extra` sortir de portée sans second walk
```
(Le plus propre : déplacer `extra` dans une variable qui meurt là, sans appel
supplémentaire.) Comportement de diagnostic *amélioré* (dédupliqué) ; aucun
sample `compile_pass` affecté, et les `compile_fail` sur ce chemin émettent
toujours `method_not_found`.

**Sévérité : S3.**

---

### F3 — `try_enum_ctor_path` rescanne linéairement `program.types` au lieu de l'accès indexé canonique

**Le fait.** `calls/free_function.rs:269-296` :
```rust
let ns_id = … ctx.naming.ids.lookup_type(n)? … ;
let (enum_name, idx, disc, field_tys) = ctx
    .program
    .types
    .iter()
    .find(|(id, _)| *id == ns_id)        // scan O(n) du vecteur de types
    .and_then(|(_, d)| match d { HirTypeDef::Enum { … } => … })?;
```

L'invariant de tout le reste du codebase est `types[i].0 == TypeId(i)` :
`HirProgram::type_def(id)` indexe directement (`queries.rs:92`
`&self.types[id.0 as usize].1`), `set_type` écrit `(id, def)` à l'index `id.0`
(`program/mod.rs:337`), et dans ce même périmètre `return_ty.rs:26` /
`method.rs:99-101` indexent par `.0`. Le `.iter().find(|(id,_)| *id == ns_id)`
est donc une recomputation évitable.

**Pourquoi c'est un risque.** Pas un bug (résultat identique tant que l'invariant
tient) mais une incohérence structurelle : deux conventions d'accès au même
vecteur cohabitent, et le scan est O(types) à chaque `Enum::Variant(args)`.
Surtout, il masque l'invariant : un lecteur ne sait plus si l'index==id est
garanti.

**Correction/durcissement proposé (iso-sémantique).** Utiliser l'accès canonique :
```rust
let (enum_name, idx, disc, field_tys) = match ctx.program.type_def(ns_id) {
    axle_hir::HirTypeDef::Enum { name, variants, .. } => variants
        .iter().enumerate().find(|(_, v)| v.name == *name_arg)
        .map(|(i, v)| (name.clone(), i as u32, v.discriminant, v.fields.clone())),
    _ => None,
}?;
```
(`type_def` ne renvoie pas d'`Option` ; comme `ns_id` vient de `lookup_type` il
est dans la table, l'indexation est sûre — ou, par prudence défensive identique
à `method.rs:99`, passer par `.types.get(ns_id.0 as usize)`.) Résultat
strictement identique, O(1), une seule convention d'accès.

**Sévérité : S3.**

---

### F4 — Le chemin statique « builtin-class » saute `check_builtin_signature`

**Le fait.** `Console::println(...)` / `Foo.bar(...)` sur une classe builtin
construit le `Call` directement, sans contrôle d'arité/type :

`calls/method.rs:242-259`
```rust
if ctx.stdlib_meta.prelude.builtin_classes.contains_key(name) {
    if let Some(id) = axle_hir::builtins::id_for_method(method) {
        ctx.note_builtin_usage(id);
        let hir_args = args.iter().map(|a| convert_expression(ctx, a)).collect();
        let ret_ty = axle_hir::builtins::return_type_for(id).unwrap_or(HirType::Unit);
        return Some(ctx.make_expr(span, ret_ty, HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Builtin(id), args: hir_args, … })));
    }
}
```

Le chemin fonction-libre, lui, applique `check_builtin_signature` à tout
`HirCallTarget::Builtin` (`calls/free_function.rs:53-55`). La même cible builtin
atteinte par `::`/`.` sur une classe builtin n'a aucune garde.

**Pourquoi c'est un risque.** Incohérence de garde entre deux chemins menant au
même `HirCallTarget`. Impact réel aujourd'hui faible : `check_builtin_signature`
n'a un effet que pour `__print`/`__println` (variadiques → no-op de toute façon),
les autres builtins transitant par le chemin fonction-libre. Mais c'est une
asymétrie latente : tout builtin non-variadique rendu adressable par classe
builtin échapperait au contrôle d'arité ici alors qu'il serait vérifié ailleurs.

**Correction/durcissement proposé (iso-sémantique).** Appeler la même garde que
le chemin fonction-libre avant de construire le nœud :
```rust
let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
super::signature::check_builtin_signature(ctx, id, &hir_args, span);
```
(`check_builtin_signature` est `pub(super)` dans `calls/signature.rs` — déjà
accessible depuis `method.rs`.) Sur les builtins actuellement atteignables ainsi
(variadiques), c'est un no-op : aucun sample affecté, garde rendue uniforme.

**Sévérité : S3.**

---

### F5 — Clone systématique du receiver dans le chemin méthode-sur-valeur (y compris sur succès)

**Le fait.** `calls/method.rs:141-156` :
```rust
let prelim_args: Vec<HirExpr> = if is_static {
    user_hir_args
} else {
    std::iter::once(receiver.clone()).chain(user_hir_args).collect()  // clone
};
let (class, method_id, fn_id) = match resolution {
    Some(r) => r,
    None => {
        let recv_ty = ctx.pretty_type(&receiver.ty);   // receiver encore utilisé ici
        …
    }
};
```

Le `receiver.clone()` est fait **avant** le `match resolution`, donc même quand
la résolution réussit. Le clone n'est nécessaire que parce que `receiver.ty` est
relu dans le bras d'erreur (ligne 151). Sur le chemin nominal (succès), le
`receiver` original n'est plus jamais lu après la construction de `prelim_args` —
le clone est gaspillé.

**Pourquoi c'est un risque.** Pas de bug ; coût mémoire/CPU inutile par appel de
méthode instance (un `HirExpr` peut être volumineux : sous-arbre complet du
receiver). G-1 (« clone with a reason ») : ici le clone esquive un emprunt, pas
une nécessité de durée de vie.

**Correction/durcissement proposé (iso-sémantique).** Ne capturer que le type
nécessaire au diagnostic d'erreur, et *consommer* le receiver dans la liste
d'args :
```rust
let recv_ty_for_err = receiver.ty.clone();   // léger : seulement le HirType
let prelim_args: Vec<HirExpr> = if is_static {
    user_hir_args
} else {
    std::iter::once(receiver).chain(user_hir_args).collect()   // move, pas clone
};
let (class, method_id, fn_id) = match resolution {
    Some(r) => r,
    None => { let recv_ty = ctx.pretty_type(&recv_ty_for_err); … }
};
```
Résultat identique, un clone de `HirType` (petit) au lieu d'un clone de `HirExpr`
(arbre).

**Sévérité : S4.**

---

### F6 — Lacunes de tests unitaires sur les chemins les plus sensibles à la sûreté (statique `::`, intrinsics ownership, interface)

**Le fait.** `dispatch/calls_tests.rs` couvre : fonction libre (succès / inconnu /
callee non-identifiant), méthode-sur-valeur (miss, résolution table, surcharge
par classe non-apparentée), builtin-class return type. `concurrency.rs` couvre
`spawn`/`await`/E0509. **Aucun test** pour :
- `static_method_call` / `static_identifier_call` : la distinction
  *static vs instance* (CONV-012 — pas de `This` synthétique sur le chemin
  static). C'est précisément l'invariant le plus dangereux du périmètre (un arg
  de trop = mismatch ABI), et il n'a aucune couverture directe.
- `shared_transition_call` (`wrap`/`try_unwrap`/`downgrade`) — arité + type
  résultat (`HeapShared`/`Nullable<HeapOwned>`/`HeapWeak`).
- `weak_transition_call` (`upgrade`) — arité + `Nullable<HeapShared>`.
- `interface_method_call` — résolution dans la clôture `extends`, `method_index`,
  E0030.
- `task_methods::concurrency_method_call` — `join`/`isAlive`/`timeout`,
  cross-world (`join` sur Future, `await` sur Task).

CONV-033 (happy path + au moins un cas d'erreur par unité) n'est pas tenu pour
ces unités.

**Pourquoi c'est un risque.** Les régressions sur l'injection de receiver
(F1/CONV-012) ou sur l'arité des intrinsics ownership passeraient inaperçues :
un `This` injecté à tort sur le chemin static ou un arg manquant sur
`Shared::wrap` produit du HIR mal formé que seul `module.verify()` côté codegen
attraperait — trop tard, et pas en sema.

**Correction/durcissement proposé (iso-sémantique).** Ajouter sous
`calls_tests.rs` (ou un module frère) :
- `test_static_method_call_static_kind_no_receiver_injected` : classe avec
  `static fn`, vérifier que `c.args.len() == user_args.len()` (pas de receiver).
- `test_static_method_call_instance_kind_synthesizes_heapalloc_receiver` :
  vérifier `args[0]` est un `HeapAlloc` de la classe.
- `test_shared_wrap_arity_error` / `test_shared_wrap_returns_heapshared`.
- `test_weak_upgrade_returns_nullable_shared`.
- `test_concurrency_join_on_future_emits_e0719` (cross-world).
Tous purement additifs : aucun risque de régression.

**Sévérité : S3.**

---

## Axes audités jugés SAINS (pour éviter une « correction » destructrice)

- **Sûreté mémoire / pointeurs (priorité n°1)** : aucun `unsafe`, aucun deref de
  pointeur brut, aucun cast `as ptr`, aucun GEP, aucune alloc/free directe ni
  manipulation de refcount dans ce périmètre. Les intrinsics `Shared`/`Weak`
  produisent des *variantes HIR* typées (`ShareOwned`/`TryUnwrapShared`/
  `Downgrade`/`UpgradeWeak`) ; la traduction mémoire est déléguée à codegen. RAS.
- **CONV-012 (pas de `This` synthétique sur static)** : respecté. `static_method_call`
  (`method.rs:314-317`) met `hir_args = user_hir_args` sans receiver quand
  `is_static_method()`. Aucun `args.insert(0, This)`.
- **Famille panic / unwrap (CONV-021/023)** : aucun `unwrap`/`panic`/`todo`/
  `unreachable` en prod. Le seul `.expect("timeout args: len checked == 1
  above")` (`task_methods.rs:67`) porte son invariant (CONV-022). Les arms
  « impossibles » de `vector_builtins` émettent un diagnostic récupérable
  (`unreachable_internal`) plutôt que de paniquer (CONV-023 OK).
- **Bornes des tables** : `method.rs:99-101` accède au type interface via
  `.types.get(iface_id.0 as usize)` (défensif), `base_chain` /
  `resolve_in_interface_closure` sont bornés contre les cycles
  (`MAX_INHERITANCE_DEPTH`, `seen`). RAS.
- **Match exhaustifs (CONV-003)** : `return_ty::resolve_return_type` énumère tous
  les `HirCallTarget`, `vector_builtin_return_type` tous les `VectorOp`,
  `dispatch_method`/`dispatch_vec_instance` couvrent tous les `VectorOp` sans
  `_` masquant (les arms « impossibles » sont énumérés, pas wildcardés). Aucun
  `_ =>` susceptible de masquer un futur variant.
- **SSOT (CONV-005/008/009)** : les symboles `stringX` passent par
  `axle_common::abi::stdlib_text` (`primitives.rs`), aucun littéral ABI en dur,
  aucun message multi-ligne inline, aucun `{:?}` sur un type dans un diagnostic
  (les rendus passent par `ctx.pretty_type`).
- **Cohérence `HirCallTarget` ↔ args** : vérifiée pour tous les chemins —
  instance prepend receiver, static non, interface prepend receiver, builtin
  pas de receiver, vector `store` met le receiver en dernier (commenté et
  intentionnel). Aucun « mauvais `HirCallTarget` » ni divergence d'arg-count
  détectés hors F1.
- **Tailles de fichiers (CONV-017)** : tous < 450 lignes prod (max =
  `vector_builtins/mod.rs` 429, `method.rs` 348). RAS.
- **Doc `//!` de module + doc pub** : présents et substantiels sur tous les
  fichiers du périmètre.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression si corrigé |
|---|---------|---------------|----------|------------------------|
| F1 | Substitution générique clé sur la classe définissante (≠ receiver) ; doc divergente ; faux dès qu'une méthode générique est héritée | `calls/method.rs:162-169` + `calls/resolution.rs:56-64` | **S2** | Nulle (verrouiller par test d'abord) |
| F2 | Double conversion des args sur miss méthode primitive → diagnostics dupliqués + NodeId gonflés | `calls/method.rs:72,85` | **S3** | Nulle (dédup) |
| F3 | Scan linéaire de `program.types` au lieu de l'accès indexé canonique | `calls/free_function.rs:273-296` | **S3** | Nulle |
| F4 | Chemin statique builtin-class saute `check_builtin_signature` | `calls/method.rs:242-259` | **S3** | Nulle (no-op sur variadiques) |
| F5 | Clone systématique du receiver `HirExpr` même sur succès | `calls/method.rs:144` | **S4** | Nulle |
| F6 | Lacunes de tests : static `::`/CONV-012, `Shared`/`Weak`, interface, task | `calls/calls_tests.rs` | **S3** | Nulle (additif) |

Aucun finding S1. Le périmètre est sûr en mémoire ; le point le plus important à
traiter est **F1** (bug logique de typecheck d'argument latent sur
générique+héritage), à aborder par un test de verrouillage avant tout
changement de source.
