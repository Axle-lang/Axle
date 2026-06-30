# Sema — Expression Call Dispatch Audit

**Date:** 2026-06-29

**Scope:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/` (tous les fichiers sauf `vector_builtins/`) + le dispatcher top-level `expr/dispatch/{mod,concurrency}.rs` et le routage parent `expr/mod.rs`. Focus : comment les cibles d'appel deviennent `HirCallTarget`, le chemin static-fn (pas de `This` synthétique — CONV-012), la résolution de surcharge / méthode, et les chemins d'erreur.

Fichiers lus intégralement :
`calls/mod.rs`, `calls/free_function.rs` (393 l.), `calls/method.rs` (429 l.), `calls/resolution.rs` (114 l.), `calls/signature.rs` (211 l.), `calls/return_ty.rs` (115 l.), `calls/safe_method.rs` (123 l.), `calls/trait_dispatch.rs` (157 l.), `calls/primitives.rs` (110 l.), `calls/shared_call.rs` (88 l.), `calls/weak_call.rs` (39 l.), `calls/task_methods.rs` (92 l.), `dispatch/mod.rs`, `dispatch/concurrency.rs` (211 l.), `expr/mod.rs` (321 l.).
Helpers vérifiés : `LowerCtx::walk_args_for_errors`, `is_subclass_or_same`, `HirProgram::base_chain`.

---

## Résumé

| Sévérité | Nombre |
|---|---|
| S1 (crash / mémoire / miscompile dur) | 0 |
| S2 (logique / archi / drift / miscompile sémantique) | 5 |
| S3 (convention / dette / doc-drift) | 5 |
| S4 (nommage / idiome / sur-généralité) | 2 |

Points sains à noter : aucun `.unwrap()` / `panic!` / `Span::dummy()` en production ; le seul `.expect()` (`task_methods.rs:67`) énonce son invariant (CONV-022) ; tous les accès indexés `…get(id.0 as usize)` sont bornés (pas de panic d'indice) ; `base_chain` et `resolve_in_trait_closure` sont tous deux bornés contre un graphe cyclique ; le chemin static-fn ne préfixe **jamais** un `This` synthétique (CONV-012 respecté — `is_static` ⇒ `prelim_args = user_hir_args`) ; aucun fichier ne dépasse le cap 450 lignes.

---

## Findings

### [S2] Double conversion des arguments sur le chemin « méthode introuvable » de `method_call`

**Fichier:ligne** `calls/method.rs:148` (conversion) puis `calls/method.rs:185` (re-walk)

**Problème** Les arguments utilisateur sont convertis une première fois ligne 148 :
```rust
let user_hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
```
Ils sont déplacés dans `prelim_args` (175-179), puis si `resolution == None` (méthode introuvable), le bras d'erreur ré-walk les **mêmes** AST args :
```rust
None => {
    ctx.err(SemanticError::method_not_found(...));
    ctx.walk_args_for_errors(args);   // <- 2ᵉ conversion
    return ctx.make_error(span, HirType::Unit);
}
```
`walk_args_for_errors` (`lower_ctx.rs:364`) appelle `convert_expression` sur chaque arg — donc chaque argument est lowered deux fois.

**Pourquoi** C'est exactement le bug que le chemin primitif documente et évite explicitement (`method.rs:101-108` : « re-walking them here would double every nested-arg diagnostic and inflate the NodeId counter, so `extra` is simply dropped »). Sur ce bras-ci, le `extra` n'est pas droppé : chaque erreur imbriquée dans un argument (`obj.unknownMethod(undefinedVar + 1)`) est diagnostiquée **deux fois**, et le compteur de NodeId est gonflé d'autant. Les NodeId gonflés faussent toute table indexée par NodeId en aval.

**Correction proposée** Sur le bras `None`, ne pas re-walker : les `user_hir_args` ont déjà été convertis (et leurs erreurs émises). Émettre seulement `method_not_found` et retourner l'erreur — `user_hir_args` (ou `prelim_args`) sont simplement droppés, comme le fait le chemin primitif. Idéalement, ne convertir les args qu'après une résolution de nom réussie, ou réutiliser la même logique « convert-once » partout.

CONV-001 (anti-drift) / cohérence interne avec `method.rs:101-108`.

---

### [S2] Même double-walk dans `static_method_call`

**Fichier:ligne** `calls/method.rs:375` (conversion) puis `calls/method.rs:384` (re-walk)

**Problème** Identique au précédent sur le chemin static-style :
```rust
let user_hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect(); // 375
let resolution = resolve_overload(...).or_else(|| resolve_method(...));
let (class, method_id, fn_id) = match resolution {
    Some(r) => r,
    None => {
        ctx.err(SemanticError::method_not_found(...));
        ctx.walk_args_for_errors(args);  // 384 — 2ᵉ conversion
        return ctx.make_error(span, HirType::Unit);
    }
};
```

**Pourquoi** Mêmes conséquences : diagnostics imbriqués dupliqués + inflation du compteur NodeId pour un `ClassName::unknownStatic(badArg)`.

**Correction proposée** Idem : supprimer le `walk_args_for_errors(args)` redondant ; les args sont déjà lowered en 375.

CONV-001 / cohérence interne.

---

### [S2] Les effets de bord du récepteur sont perdus pour `value.staticMethod()`

**Fichier:ligne** `calls/method.rs:43` (conversion récepteur) + `calls/method.rs:175-179`

**Problème** Quand un appel `value.staticMethod()` se résout vers une méthode statique sur un **récepteur-valeur** (cas explicitement accepté, cf. commentaire 160-164 « rare on a value receiver »), le HIR du récepteur est calculé (43) puis abandonné :
```rust
let receiver = convert_expression(ctx, object);   // 43 — peut contenir un appel à effet de bord
...
let prelim_args = if is_static {
    user_hir_args            // <- `receiver` n'est PAS chaîné : son HIR est droppé
} else { once(receiver).chain(user_hir_args).collect() };
```
Si `object` est lui-même un appel à effet de bord — `getThing().staticMethod()` — l'évaluation de `getThing()` disparaît du programme émis.

**Pourquoi** En Java (modèle de référence du desugar), `instance.staticMethod()` évalue tout de même l'expression réceptrice. Ici le sous-arbre est silencieusement supprimé : c'est un miscompile sémantique (effet de bord perdu), même s'il est rare. Aucun garde-fou amont ne rejette un récepteur à effet de bord (le rejet `static_access_via_dot` ne frappe que les *noms de type* nus, pas les expressions-valeurs).

**Correction proposée** Deux options : (a) rejeter `expr.staticMethod()` sur récepteur-valeur avec un diagnostic « use `Class::method()` » (cohérent avec la migration `.`→`::` déjà en place pour les noms de type) ; ou (b) conserver l'évaluation du récepteur en l'émettant comme statement de séquencement avant l'appel (block-expr `{ receiver; Class::method(args) }`). L'option (a) est la plus simple et la plus cohérente avec la politique `::`.

CONV-001 (sema décide la forme correcte) — (à confirmer : dépend de la politique langage voulue sur ce cas).

---

### [S2] La résolution de surcharge ignore l'élargissement numérique → mauvaise surcharge choisie / mauvais diagnostic

**Fichier:ligne** `calls/resolution.rs:108-114` (`types_compatible`) appelé via `method_matches_args` (75-102), point de chute `method.rs:155-158`

**Problème** `types_compatible` n'accepte que l'égalité exacte (ou le sous-typage de classe). L'élargissement numérique (`i32 → i64`, `i32 → f64`…) — pourtant accepté plus tard par `check_call_signature` — n'est pas reconnu ici. Conséquence pour un récepteur à **plusieurs** surcharges de même nom :
```
fn f(x : i64)        // overload A
fn f(x : string)     // overload B
obj.f(42)            // 42 : i32
```
`resolve_overload` échoue à matcher A (i32 ≠ i64) et B (i32 ≠ string), puis `.or_else(resolve_method)` retombe sur **la première surcharge par nom** (`resolution.rs:30-33`, `entry…first()`). Si c'est B (`string`), `check_call_signature` émet alors « expected string, got i32 » alors que A aurait matché par élargissement.

**Pourquoi** Le fallback name-only ne tient pas compte de la compatibilité par élargissement, donc le choix de surcharge dépend de l'ordre de déclaration et peut mal-diagnostiquer (voire mal-compiler si les deux surcharges sont numériques de largeurs différentes et que la première « gagne » par truncation silencieuse via `IntTruncation`, cf. `signature.rs:182-186`). Le commentaire `resolution.rs:73-74` reconnaît la dette (« a future pass adds widening here »), mais l'impact est correctness, pas seulement confort.

**Correction proposée** Faire de `types_compatible` (ou un second passage de scoring) un test de *compatibilité d'assignabilité* incluant l'élargissement numérique, et préférer la surcharge dont les paramètres matchent le plus étroitement (exact > élargi). À défaut d'un vrai scoring, au minimum considérer les candidats élargissables avant le fallback name-only.

CONV-001 — (à confirmer : impact réel dépend de l'existence de surcharges numériques multiples dans le corpus).

---

### [S2] Substitution générique appliquée aux paramètres de la méthode *définissante* avec les `type_args` du *récepteur*

**Fichier:ligne** `calls/method.rs:197-209`

**Problème** `subst` est calculé depuis `receiver_class_id` (l'instanciation concrète) :
```rust
let subst = receiver_class_id
    .and_then(|id| stdlib_class::method_substitution(ctx, id))
    .unwrap_or_default();
```
puis appliqué via `check_call_signature_subst(ctx, fn_id, …, &subst)` aux paramètres de `fn_id` — qui, pour une méthode **héritée**, est déclarée sur la **classe de base** et référence les `TypeParam(i)` de la *base*. Le commentaire (189-196) assume que les indices coïncident, tout en admettant « an inherited generic method is declared on a base whose type_args may be empty or **in a different order** ».

**Pourquoi** Si la classe dérivée réordonne / renomme les paramètres de type par rapport à la base (`class D<U,V> extends B<V,U>`), substituer `TypeParam(i)` de la base par `receiver.type_args[i]` du dérivé est incorrect → type d'argument/retour erroné, donc IR potentiellement invalide ou typecheck faux. Cas latent, dépend du support réel du réordonnancement générique à l'héritage.

**Correction proposée** Composer la substitution le long de la chaîne `base_chain` : mapper les `type_args` du récepteur vers ceux de la classe *définissante* via la clause `extends B<…>` de chaque maillon, plutôt que d'appliquer directement les `type_args` du récepteur aux indices de la base. À défaut, restreindre/diagnostiquer le réordonnancement générique à l'héritage.

CONV-001 — (à confirmer : nécessite de vérifier si Axle autorise le réordonnancement des params de type à l'héritage).

---

### [S3] Duplication substantielle : queue de résolution de `method_call` vs `static_method_call`

**Fichier:ligne** `calls/method.rs:155-223` vs `calls/method.rs:363-429`

**Problème** Les deux fonctions partagent la même séquence : convertir les user args → `resolve_overload(...).or_else(resolve_method)` → bras `None` (method_not_found + walk_args_for_errors + make_error) → `is_static = f.kind.is_static_method()` → construire `prelim_args` (static : user args ; instance : préfixer un récepteur) → calculer le type de retour → `check_call_signature*` → construire `HirCallTarget::Method`. Les seules différences réelles : (a) la source du récepteur (valeur convertie vs `new ClassName()` synthétisé), et (b) la substitution générique (présente dans `method_call`, absente dans `static_method_call`).

**Pourquoi** Deux copies d'une logique de résolution/dispatch fragile = double surface de bug (les deux double-walks ci-dessus en sont la preuve : il a fallu les corriger en double). Tout futur correctif (le scoring d'élargissement, la composition de subst) devra être appliqué deux fois — canal de drift.

**Correction proposée** Extraire un helper unique `finish_method_call(ctx, defining_class, method_id, fn_id, receiver_class_id, receiver_provider, user_args, span, method_span)` paramétré par une stratégie de récepteur (un `enum ReceiverSource { Value(HirExpr), SynthAlloc(TypeId) }`) ; `method_call` et `static_method_call` ne gardent que la résolution amont + le choix de la source de récepteur. La subst générique devient alors uniforme pour les deux chemins (corrige aussi le finding S3 « subst absente en static » ci-dessous).

CONV-018 (1 responsabilité) / G-1.

---

### [S3] `static_method_call` n'applique pas la substitution générique

**Fichier:ligne** `calls/method.rs:394` (`fn_return_type`) et `:415` (`check_call_signature`)

**Problème** Contrairement à `method_call` (qui calcule `subst` et utilise `check_call_signature_subst` + `substitute(&raw_ret, &subst)`), `static_method_call` type le retour via `fn_return_type` brut et vérifie les args via `check_call_signature` sans subst.

**Pourquoi** Pour une méthode (instance, désugarée `new ClassName()`) sur une classe générique atteinte par `ClassName::method()`, aucun `type_args` n'est disponible au site → subst vide, donc en pratique inoffensif **aujourd'hui**. Mais c'est une asymétrie de comportement non documentée : si un jour `ClassName<T>::method()` devient exprimable, ce chemin produira `T0` au lieu du type substitué (le bug précis que `check_call_signature_subst` a été créé pour corriger, cf. `signature.rs:69-73`).

**Correction proposée** Unifier via le helper du finding précédent ; la subst (vide ou non) traverse alors les deux chemins de façon identique.

CONV-001 / cohérence.

---

### [S3] Documentation périmée : `static_identifier_call` / `static_method_call` prétendent servir la forme `.` (point)

**Fichier:ligne** `calls/method.rs:277-281` et `calls/method.rs:357-362`

**Problème** Les doc-comments affirment « Shared by the `ClassName.method()` (dot) and `ClassName::method()` (`::`) call forms » et « `ClassName.method(args)` — static-style dispatch ». Or `method_call:33-42` rejette désormais toute forme `.` sur un nom de type (`static_access_via_dot`, migration vers `::`). La forme point n'atteint plus jamais ces fonctions — elles ne sont appelées que depuis `free_function::scoped_path_call` (chemin `::`).

**Pourquoi** Le grep `static_identifier_call` ne renvoie qu'un seul appelant (`free_function.rs:176`, branche `::`). La doc décrit un chemin mort, ce qui induit en erreur (CONV-035/036 : la recherche doit renvoyer la vérité ; CONV-031 : description timeless et exacte de l'état courant).

**Correction proposée** Réécrire les doc-comments pour ne mentionner que la forme `::` (et, pour `static_method_call`, dire « `ClassName::method(args)` … desugars to `(new ClassName()).method(args)` for instance methods »).

CONV-035 / CONV-036 / CONV-031.

---

### [S3] `check_contract_args` (trait) pointe l'erreur d'arité sur la déclaration du contrat, pas sur le site d'appel

**Fichier:ligne** `calls/trait_dispatch.rs:138-141`

**Problème** En cas de mauvais nombre d'arguments :
```rust
let span = user_args.first().map(|a| a.span).unwrap_or(contract.span);
ctx.err(SemanticError::wrong_argument_count(expected, found, span));
```
Si l'appel ne passe **aucun** argument (`stream.read()` attendu avec 1 param), `user_args` est vide → `span = contract.span`, c'est-à-dire la déclaration de la méthode dans le trait (souvent dans la stdlib / un autre fichier).

**Pourquoi** Le diagnostic ariadne pointe alors la définition du trait au lieu de l'appel fautif. `trait_method_call` dispose pourtant de `span` (site d'appel) et `method_span` mais ne les transmet pas à `check_contract_args`.

**Correction proposée** Passer le `span` (ou `method_span`) du site d'appel à `check_contract_args` et l'utiliser comme fallback à la place de `contract.span`.

CONV-024 (span pertinent) / qualité diagnostic.

---

### [S3] Pas de détection d'ambiguïté de surcharge

**Fichier:ligne** `calls/resolution.rs:56-64` (`resolve_overload` — `find(...)` prend le premier match)

**Problème** Quand plusieurs surcharges matchent les types d'arguments, le premier de la liste gagne silencieusement (« When multiple overloads match we pick the first (no ambiguity detection yet) », 41-42).

**Pourquoi** Une véritable ambiguïté (deux surcharges également valides) devrait être un diagnostic, pas un choix dépendant de l'ordre de déclaration. Dette connue, à tracer.

**Correction proposée** Lorsque ≥2 candidats matchent avec la même « spécificité », émettre un diagnostic d'appel ambigu. À documenter dans `remaining.md` si non traité.

CONV-034 / dette.

---

### [S4] `resolve_return_type` : 6 bras inatteignables depuis son unique appelant

**Fichier:ligne** `calls/return_ty.rs:14-54`, appelé seulement par `free_function.rs:58`

**Problème** `resolve_return_type` est `pub(super)` et n'a qu'un appelant (`function_call`), dont la `target` ne peut être que `Function` / `Builtin` / `Import` (issue de `IdentTarget`, voir `free_function.rs:109-137`). Les bras `Method`, `TraitMethod`, `Constructor`, `VectorBuiltin`, `Lambda` ne sont jamais empruntés par ce chemin (les sites Method/TraitMethod construisent leur type via `fn_return_type` / `contract.return_type` en direct).

**Pourquoi** Match total exhaustif (bien pour CONV-003 si l'on considère `HirCallTarget` comme un point de routage), mais ici 6 bras sur 8 sont du code mort vis-à-vis de l'appelant réel — surface de maintenance sans valeur.

**Correction proposée** Soit restreindre la signature à un sous-ensemble (`enum IdentResolvedTarget`) reflétant ce que `function_call` produit réellement, soit documenter que `resolve_return_type` est un SSOT de typage générique destiné à d'éventuels futurs appelants. Faible priorité.

CONV-018 / sur-généralité.

---

### [S4] Fall-through silencieux d'une classe-builtin vers `lookup_type` quand la méthode n'est pas un builtin

**Fichier:ligne** `calls/method.rs:316-341` puis chute en `:344`

**Problème** Dans `static_identifier_call`, si `name` est une classe builtin (`Console`, …) mais `id_for_method(method)` renvoie `None` (méthode non builtin), on sort du `if let Some(id)` et on continue vers `lookup_type(name)` → `static_method_call` (ou `None`). Le diagnostic final dépend de la présence (ou non) de `name` dans la table de types.

**Pourquoi** Pour `Console::notAMethod()`, l'utilisateur peut recevoir un `method_not_found` sur une classe synthétique opaque ou un « not callable » peu parlant selon l'enregistrement de `Console` dans `lookup_type`. Comportement correct (une erreur sort), mais qualité de diagnostic non garantie.

**Correction proposée** Si `name` est une classe builtin connue et la méthode n'est pas reconnue, émettre un `method_not_found` ciblé sur la classe builtin plutôt que de laisser le fall-through décider. Faible priorité.

Qualité diagnostic.

---

## Doublons

1. **Queue de résolution/dispatch méthode** — `method.rs:155-223` (`method_call`) ≈ `method.rs:363-429` (`static_method_call`). Voir finding S3 dédié. Helper proposé : `finish_method_call(...)` avec `enum ReceiverSource { Value(HirExpr), SynthAlloc(TypeId) }`.
2. **Détermination `is_static`** — répétée à `method.rs:165-169`, `method.rs:388-393`, et `resolution.rs:91` (`func.kind.is_static_method()`). Cohérente, mais centralisable derrière un petit helper `ctx.is_static_fn(fn_id)` (panic-safe via `.get`).
3. **Bras `None` → `method_not_found` + `walk_args_for_errors` + `make_error`** — copié dans `method_call` (182-187), `static_method_call` (381-386). Disparaît avec le helper unifié (et corrige les deux double-walks S2 en un seul point).
4. **Conversion des args + check signature + construction `HirCallExpr{ target: Function(fid) }`** — motif répété dans `free_function::build_function_call` (246-266), `primitives::lower_to_free_fn` (74-110), `method::try_impl_self_method` (230-261). Les trois construisent un appel `Function` avec récepteur/args en tête + `check_call_signature`. Un constructeur partagé `make_function_call(ctx, fid, args, callee_span, span)` réduirait la surface.
5. **Bornes d'arité `args.len() != 1`** — `shared_call.rs` (3×) et `weak_call.rs` (1×). Acceptable (intrinsèques mono-arg), mais un helper `expect_unary_intrinsic(ctx, args, err_factory)` supprimerait la répétition du trio `err + walk_args_for_errors + make_error`.

---

## Fichiers trop longs / découpage

Aucun fichier du périmètre ne dépasse le cap CONV-017 (450 lignes de production) :

| Fichier | Lignes |
|---|---|
| `method.rs` | 429 |
| `free_function.rs` | 393 |
| `signature.rs` | 211 |
| `trait_dispatch.rs` | 157 |
| `safe_method.rs` | 123 |
| `return_ty.rs` | 115 |
| `resolution.rs` | 114 |
| `primitives.rs` | 110 |
| `task_methods.rs` | 92 |
| `shared_call.rs` | 88 |
| `weak_call.rs` | 39 |
| `mod.rs` | 33 |

`method.rs` (429) est le plus proche du cap ; l'extraction du helper `finish_method_call` (Doublons §1/§3) la ferait redescendre confortablement tout en supprimant la duplication — découpage recommandé pour cette raison (pas pour le cap).

---

## Centralisation / SSOT

- **Sentinelle `ImportId::new(0)`** (`free_function.rs:121`) : documentée comme placeholder jamais observé (tous les consommateurs matchent `Import(_)` en wildcard). Acceptable tant que l'import lowering n'est pas livré ; à surveiller (le `0` deviendra un vrai id).
- **`MAX_INHERITANCE_DEPTH`** correctement consommé depuis `axle_common::limits` dans `trait_dispatch.rs:113` et `base_chain` — pas de copie locale (CONV-007 respecté).
- **Type de retour des builtins** : `static_identifier_call` (`method.rs:329`) et `resolve_return_type` (`return_ty.rs:47`) passent tous deux par `axle_hir::builtins::return_type_for` — SSOT correcte.
- **Type de retour vecteur** : `vector_builtin_return_type` (`return_ty.rs:73`) est annoté SSOT partagée avec `make_vec_call` — bon.
- **Pas de littéral de message inline** : tous les diagnostics passent par des factories `SemanticError::*` (CONV-008 respecté). Aucun `format!("{:?}", ty)` (CONV-009 respecté ; `pretty_type` utilisé partout).
- **Magie `skip = if static {0} else {1}`** (`resolution.rs:91`) : décalage du récepteur implicite, local et lisible — acceptable, pas un seuil partagé.

---

## Synthèse priorisée

**À corriger en priorité (S2)**
1. `method.rs:185` — supprimer le `walk_args_for_errors` redondant sur le bras `None` de `method_call` (double diagnostic + inflation NodeId). Modèle de fix déjà présent au chemin primitif (101-108).
2. `method.rs:384` — idem pour `static_method_call`.
3. `method.rs:43/175` — décider de la politique pour `value.staticMethod()` : rejeter (recommandé, cohérent `.`→`::`) ou séquencer le récepteur. Aujourd'hui : effet de bord du récepteur silencieusement perdu.
4. `resolution.rs:108` — intégrer l'élargissement numérique (et un mini-scoring exact>élargi) dans le matching de surcharge ; sinon ordre-dépendant + mauvais diagnostic sur surcharges multiples.
5. `method.rs:197` — composer la substitution générique le long de `base_chain` pour les méthodes héritées (sinon réordonnancement de params de type non sain). (à confirmer selon support langage.)

**Dette structurante (S3)**
6. Unifier les deux queues de dispatch méthode via `finish_method_call(...)` — résout #1, #2, la subst absente en static, et fait redescendre `method.rs` sous 350 l.
7. Réécrire les doc-comments « dot form » périmés (`method.rs:277, 357`) — la forme `.` est rejetée en amont.
8. `trait_dispatch.rs:139` — pointer l'erreur d'arité sur le site d'appel, pas sur le contrat.
9. Tracer la détection d'ambiguïté de surcharge dans `remaining.md`.

**Faible priorité (S4)**
10. `return_ty.rs` — restreindre/documenter les bras inatteignables de `resolve_return_type`.
11. `method.rs:316` — diagnostic ciblé pour `BuiltinClass::notAMethod()`.

**Contrat de test préservé** : toutes les corrections proposées sont des suppressions de double-travail, des unifications, ou des resserrements de diagnostic ; aucune ne modifie le verdict pass/fail d'un sample ni un invariant cross-pass. Les fixes #3, #4, #5 touchent au comportement et **doivent** être accompagnés d'un sample (`compile_fail` pour #3 si rejet, `compile_pass` de régression pour #4) avant d'être landés (CONV-034).
