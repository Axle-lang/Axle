# Audit sprint-08 — `axle_sema::hir_builder::stdlib_class` + `instantiate`

> **Re-vérification 2026-07-04 (HEAD ad2658d1).** Les 7 findings sont
> **RÉSOLUS**, à un résidu près : un commentaire de test obsolète dans
> `crates/axle_hir/src/ty/mod.rs:221-224` répète encore l'affirmation fausse
> « stdlib handle class → "i32" » (voir Finding 1) — hors du périmètre
> d'écriture de cet audit (`axle_hir`), signalé pour `@dev`. Statut détaillé
> + preuves sous chaque finding.

**Thématique** : instanciation des classes stdlib, synthèse des métadonnées en HIR, mapping FFI, monomorphisation des génériques.
**Sévérité dominante** : S2 (une faille de soundness de typage liée à l'effacement par dimension ABI ; le reste = dette/doc).
**Risque de régression des corrections proposées** : faible. Toutes les corrections sont iso-sémantiques (doc, helper partagé, code mort, tests, garde explicite) ; aucune ne touche le chemin de mangling ni la forme HIR émise.

Périmètre lu intégralement :
`stdlib_class/{mod,register,register_methods,native_fn,free_function,type_ref,synthesize,synthesize_interface}.rs`
`stdlib_class/instantiate/{mod,subst,method_clone,body_subst}.rs`
Recoupé avec : `axle_common::abi::{stdlib_symbol,symbol_dispatch}`, `axle_hir::ty::classify`, `axle_stdlib/build.rs`, `axle_stdlib/axle/collections/arraylist.axle`, `axle_sema/tests/generics.rs`, `expr/dispatch/calls/method.rs`.

---

## Constat global de calibrage (ce qui est SAIN)

Avant les findings, ce qui est solide et NE doit PAS être « corrigé » :

- **Sûreté mémoire** : aucun `unsafe`, aucun cast de pointeur, aucune arithmétique de pointeur, aucun `as ptr` dans tout le périmètre. La synthèse produit des nœuds HIR purs ; les seuls dangers mémoire (GEP, sizeof) sont délégués à codegen via des champs stampés. `body_subst.rs` est exemplaire : il remappe explicitement `Field.origin`, `MallocArray.elem`, `CmpBinary.unified_ty`, `Cast.to`, `*Alloc.ty`, `TypeCheck.against`, `Method{class}` — exactement les annotations que codegen lit pour GEP/sizeof/dispatch, et le `match` est exhaustif sans bras `_` (conforme CONV-003/028). Le commentaire explique correctement le segfault évité.
- **Panic family / unwrap** : zéro `.unwrap()` / `panic!` / `unreachable!` / `todo!` en code de production. Les `?` propagent proprement (`.get(...)?`, `.ok()?`), les fallbacks sont garde-fous (`.unwrap_or_default()`, `.unwrap_or(false)`).
- **Garde de profondeur** : `MAX_INSTANTIATE_DEPTH = 64` borne correctement la récursion auto-référentielle (`class Bad<T>{x:Bad<Box<T>>}`), avec décrément sur tous les chemins de retour, y compris le retour anticipé au plafond.
- **Hygiène des compteurs d'ids** : chaque site de synthèse (`with_saved_fn_counters`, et le save/restore manuel de `synthesise_native_fn`) sauve/restaure `next_local_id`/`next_param_id` — la synthèse mid-lowering (`new HashMap()` dans `main`) ne corrompt pas les `LocalId` de l'appelant. C'est un piège réel et il est traité.
- **Bornage des accès table** : `program.types.get(id.0 as usize)` partout au lieu d'indexation directe — un id de pré-passe sans slot rempli renvoie `None` et bail proprement (commentaire ligne 145-146 de `instantiate/mod.rs`), pas de panique d'index.
- **Dispatch ctor** : le calcul de `ctor_method_idx = method_ids.len()` reste cohérent même quand `register_methods` saute une méthode (drift métadonnée → diagnostic + `continue`), car l'index interne utilise aussi `method_ids.len()`. Pas de collision de `MethodId`.

---

## Findings

### Finding 1 — Doc SSOT `MONO_DIMS` contredit le comportement réel : « classe → i32 » vs « classe → i64 » — **RÉSOLU (2026-07-04, un résidu signalé)**

> **Résolution.** La doc de `MONO_DIMS`
> (`crates/axle_common/src/abi/stdlib_symbol.rs:62-73`) dit désormais la
> vérité : « `i32` absorbs `i8`/`i16`/`i32`/`bool`/`char` **only** ; `i64`
> absorbs `i64` **and every Axle class type** … Routing a class through the
> `i32` slot would truncate every store at the FFI boundary », et pointe
> `mono_dimension_in` comme décideur unique. Côté `axle_hir`, la doc de
> `mono_dimension` (déplacée dans `ty/dimension.rs:94-113`) est correcte :
> classe / wrapper de classe → `None`, collapse `i64` délégué au helper sema.
> **Résidu signalé (hors périmètre d'écriture)** : le commentaire du test
> `mono_dimension_class_wrappers_return_none`
> (`crates/axle_hir/src/ty/mod.rs:221-224`) répète encore « stdlib handle
> class → "i32", user heap class → "i64" » — faux (toute classe → `i64`,
> sans contexte programme) ; une ligne à corriger par `@dev`.
> Texte d'origine conservé ci-dessous.

**Le fait.** Deux documents qui sont la SSOT de la dimension de monomorphisation se contredisent frontalement.

`axle_common/src/abi/stdlib_symbol.rs:62-64` (doc de `MONO_DIMS`) :
```
/// - `i32` absorbs `i8` / `i16` / `i32` / `bool` / `char` and
///   every Axle class type (instances are i32 handles at the
///   runtime ABI, so a single `Vec<i32>` backs `Vec<MyClass>`).
```
`axle_hir/src/ty/classify.rs:178-182` répète : « they collapse to `"i32"` (stdlib handle classes) or `"i64"` (heap-allocated user classes) ».

Mais le code qui DÉCIDE réellement, `instantiate/mod.rs:68-85` (`mono_dimension_in`), collapse **toute** classe — handle stdlib *et* pointeur heap — vers `"i64"` :
```rust
if user_id.is_some() {
    return Some("i64");
}
```
avec un commentaire (l.64-67) affirmant l'inverse de la doc `MONO_DIMS` : « Handle classes MUST collapse to `"i64"`, never `"i32"` ».

**Pourquoi c'est un risque.** Le pretty-name de l'instance (`ArrayList<i64>`) est construit à partir de `mono_dims` ; `axle_stdlib/build.rs::parse_generic_instance_name` re-parse ce pretty-name pour mangler le symbole, et `arraylist.axle` ne fournit que les shims `_i32_/_i64_/_f64_/_string_`. La chaîne réelle est donc cohérente sur **i64** pour les classes (le shim `__arraylist_new_i64` existe, le store de pointeur 64-bit n'est pas tronqué). La doc `MONO_DIMS`/`classify.rs` qui dit « i32 » est **fausse et dangereuse** : un futur contributeur lisant la SSOT pourrait router une classe vers `_i32_`, tronquant chaque store `ArrayList<File>` au boundary FFI — exactement le bug que le commentaire de `mono_dimension_in` dit éviter. Une doc qui ment est pire qu'absente (CONV-035/036).

**Correction proposée (iso-sémantique).** Aucune modification de code de comportement. Corriger la doc de `MONO_DIMS` (`stdlib_symbol.rs:62-64`) et le commentaire de `classify.rs:178-182` pour dire la vérité : *« `i64` absorbs every Axle class type — both i64-handle stdlib classes and heap-pointer user classes are 64-bit values; `i32` absorbs `i8/i16/i32/bool/char` only »*. Pointer le lecteur vers `mono_dimension_in` comme le décideur unique.

**Sévérité : S3** (dette/doc, mais doc SSOT activement trompeuse sur un point de sûreté mémoire — à corriger en priorité parmi les S3).

---

### Finding 2 — Effacement de type par dimension ABI : `ArrayList<File>` et `ArrayList<Socket>` partagent l'instance, donc `.get()` renvoie le mauvais type statique — **RÉSOLU (2026-07-03, reconfirmé 2026-07-04)**

> **Reconfirmation 2026-07-04.** Toujours vrai sur HEAD :
> `let cache_key = (template_id, instantiation_key(&resolved_args));`
> (`instantiate/mod.rs:303`), `instantiation_key` (`:68-70`),
> `method_substitution` rendant les `type_args` exacts de l'instance
> (`instantiate/queries.rs:15-28`), doc de module « full monomorphisation »
> (`instantiate/mod.rs:1-28`).
>
> **Résolution.** Le cache d'instanciation n'est plus clé sur la dimension ABI
> mais sur les arguments CONCRETS :
> `let cache_key = (template_id, instantiation_key(&resolved_args));`
> (`crates/axle_sema/src/hir_builder/stdlib_class/instantiate/mod.rs:303`).
> `ArrayList<File>` et `ArrayList<Socket>` sont deux instances distinctes, chacune
> avec ses `type_args` exacts, et `method_substitution` retourne les arguments de
> cette instance précise — « `ArrayList<Socket>` returns `[Socket]`, not whatever
> class of the same FFI dimension was seen first »
> (`instantiate/queries.rs:19-28`). L'effacement handle-erased qui typait
> `socketList.get(0)` en `File` a disparu. Le texte d'origine est conservé
> ci-dessous pour l'historique.

**Le fait.** La clé de cache de `try_instantiate` est `(template_id, mono_dims)` (`instantiate/mod.rs:216`). Deux arguments distincts qui partagent une dimension ABI collapsent vers la même clé. Sur un cache-hit, on renvoie l'instance existante :
```rust
let cache_key = (template_id, mono_dims.clone());
if let Some(&existing) = ctx.generic_instances.get(&cache_key) {
    return Some(wrap_class_or_handle(ctx, existing));
}
```
L'instance mise en cache a figé `type_args = resolved_args` du **premier** site (l.242). Or `method_substitution` (l.375-385) renvoie ce `type_args` pour typer le retour des appels de méthode (`expr/dispatch/calls/method.rs:162-167`).

Conséquence : si `ArrayList<File>` est instancié en premier, puis `ArrayList<Socket>` est rencontré, la variable `Socket` reçoit le TypeId de l'instance-File, et `socketList.get(0)` est typé statiquement comme `File`, pas `Socket`. Idem `Pair<i32, File>` vs `Pair<i32, Socket>` (clé `["i32","i64"]`).

**Pourquoi c'est un risque.** C'est une faille de soundness du système de types au niveau source : un `File` peut être affecté là où le type source promet un `Socket` sans diagnostic. Au niveau ABI ce n'est PAS un miscompile — `File` et `Socket` sont tous deux des i64 (handle/pointeur), les layouts GEP et le sizeof sont identiques, donc le binaire produit est correct. C'est un effacement de type volontaire (monomorphisation par dimension, design documenté en tête de `instantiate/mod.rs`). Le risque est conceptuel/de surface de typage, pas de corruption mémoire.

**Correction proposée (iso-sémantique au niveau binaire).** Ne PAS changer la stratégie de cache (la collapse ABI est le cœur du design et casser les 4 shims serait une feature). Deux options non destructrices :
1. Documenter explicitement la limite dans la doc-tête de `instantiate/mod.rs` et dans `method_substitution` : « le type-arg rendu est celui du *premier* site de la dimension ; les types-classe sont effacés vers leur dimension ABI, donc le retour des méthodes génériques sur deux classes de même dimension est typé sur la première vue ». Cela transforme un piège silencieux en contrat connu.
2. (Optionnel, si on veut fermer la faille sans toucher l'ABI) garder la clé de cache sur `mono_dims` pour le *corps cloné* mais indexer `method_substitution` sur les `resolved_args` réels du site d'appel plutôt que sur le `type_args` figé — hors périmètre strict, à confier à `@architect`.

**Sévérité : S2** (faille de soundness logique, pré-existante et by-design ; aucune corruption mémoire). Calibré honnêtement : ce n'est pas un crash.

---

### Finding 3 — Classe stdlib sans champ mais avec corps : ctor routé vers un `_new` natif inexistant (latent) — **RÉSOLU (2026-07-04)**

> **Résolution.** Le découplage proposé est appliqué : `is_regular_heap`
> (`synthesize.rs:161-167`) ne dépend plus de `!fields.is_empty()` — « the
> presence of a body method is the sole discriminator — *independent* of
> whether the class carries fields (a field-less utility class with a body
> still belongs on the struct-alloc path, not the native `_new` shim) »
> (`synthesize.rs:152-160`). La condition handle reste
> `!fields.is_empty() && !is_exception_heap && !is_regular_heap`
> (`synthesize.rs:168`), et la branche `is_regular_heap` route vers
> `register_external_ctor` / template générique (`synthesize.rs:215-243`).
> Bonus au-delà de l'audit : le throwable field-less reçoit un
> `register_empty_ctor` défini (pas de `_new` fantôme, `synthesize.rs:200-213`).
> Texte d'origine conservé ci-dessous.

**Le fait.** Dans `synthesize.rs`, la classification handle/heap/regular dépend de `!class_export.fields.is_empty()` :
```rust
let is_regular_heap = !class_export.fields.is_empty()   // l.158
    && !is_exception_heap
    && class_export.methods.iter().any(...corps non-native...);
if !class_export.fields.is_empty() && !is_exception_heap && !is_regular_heap {  // l.166
    ctx.program.add_stdlib_handle_class(type_id);
} else {
    ctx.naming.sigs.class_type_ids.insert(type_id);   // l.169
}
```
Une classe **sans champ** mais portant un corps de méthode Axle compilé (cas hypothétique) tombe dans le `else` (`class_type_ids`) et `is_regular_heap` est `false` (à cause du `!fields.is_empty()`). Le ctor est alors synthétisé par `register_synthetic_ctor` (branche `else` de `synthesize.rs:225-235`), qui émet un stub natif nommant `__axle_stdlib_<module>_<Class>_new` — symbole que rien ne définit côté Rust pour une classe à corps Axle.

**Pourquoi c'est un risque.** `new <CetteClasse>()` produirait un *undefined symbol* au link. Le cas ne se déclenche pas dans la stdlib actuelle (les holders statiques `Math`/`System` ne sont jamais instanciés via `new`, et les classes à corps ont toutes des champs), donc c'est purement latent. Mais le discriminant `is_regular_heap` repose sur la présence de champs, ce qui couple deux propriétés indépendantes (avoir un état vs avoir un corps).

**Correction proposée (iso-sémantique sur la stdlib actuelle).** Découpler : faire dépendre `is_regular_heap` uniquement de « possède au moins une méthode à corps non-native », indépendamment de `!fields.is_empty()`. La condition handle reste `!fields.is_empty() && !is_exception_heap && !is_regular_heap`. Sur la stdlib courante le résultat est identique (toute classe à corps a des champs), donc aucun changement observable ; mais une future classe-utilitaire field-less à corps serait correctement routée vers `register_external_ctor`. À valider par `cargo test -p axle_cli --test integration`.

**Sévérité : S3** (robustesse du modèle de classification ; latent, non déclenché).

---

### Finding 4 — Duplication du save/restore de compteurs : `synthesise_native_fn` n'utilise pas `with_saved_fn_counters` — **RÉSOLU (2026-07-04)**

> **Résolution.** Le corps de `synthesise_native_fn` est enveloppé dans
> `super::free_function::with_saved_fn_counters(ctx, |ctx| { … })`
> (`native_fn.rs:101-143`) ; le save/restore manuel a disparu et le
> commentaire (`native_fn.rs:94-100`) énonce « one invariant, one helper ».
> Texte d'origine conservé ci-dessous.

**Le fait.** `free_function.rs:18-31` expose `with_saved_fn_counters`, le helper canonique pour la garde de compteurs d'ids, et tous les autres sites l'utilisent (`register.rs`, `synthesize_interface.rs`, `free_function.rs`). Mais `native_fn.rs:93-134` ré-implémente la même séquence à la main :
```rust
let saved_local = ctx.fn_ctx.next_local_id;
let saved_param = ctx.fn_ctx.next_param_id;
ctx.fn_ctx.next_param_id = 0;
... // corps
ctx.fn_ctx.next_local_id = saved_local;
ctx.fn_ctx.next_param_id = saved_param;
```

**Pourquoi c'est un risque.** Drift : si l'invariant de garde évolue (p.ex. un troisième compteur `next_hir_node_id` à protéger), le site dupliqué sera oublié et fuira son compteur dans la fonction appelante — précisément le bug `LocalId(0)` collision que le helper existe pour empêcher. C'est une duplication d'invariant load-bearing (esprit CONV-005…009 : un comportement partagé existe une fois).

**Correction proposée (iso-sémantique).** Envelopper le corps de `synthesise_native_fn` (de `make_native_params` jusqu'à `push_function` inclus) dans `with_saved_fn_counters(ctx, |ctx| { ... })` et supprimer le save/restore manuel. Sémantique identique (le helper fait exactement le même save/restore, dont la remise à 0 de `next_param_id`). Retirer alors le commentaire dupliqué l.86-98.

**Sévérité : S3** (dette / SSOT du helper).

---

### Finding 5 — `instantiate/mod.rs` (cœur de la monomorphisation) n'a aucun test unitaire in-module — **RÉSOLU (2026-07-04)**

> **Résolution.** `instantiate/mod.rs` porte un `#[cfg(test)] mod tests`
> (`:409-503`) couvrant exactement la liste proposée :
> `test_mono_dimension_in_user_class_collapses_to_i64` (`:418`),
> `test_mono_dimension_in_class_wrappers_collapse_to_i64` (HeapOwned /
> HeapShared / Borrow / ArenaRef, `:423`),
> `test_mono_dimension_in_shared_of_class_collapses_to_i64` (`:435`),
> `test_mono_dimension_in_primitive_defers_to_hir` (`:449`),
> `test_mono_dimension_in_wrapped_primitive_has_no_flat_abi` (`:458`),
> `test_mono_dimension_in_composite_returns_none` (`:467`),
> `test_wrap_class_or_handle_heap_class_wraps_heapowned` (`:486`) et
> `test_wrap_class_or_handle_handle_class_stays_bare` (`:498`).
> Texte d'origine conservé ci-dessous.

**Le fait.** `instantiate/mod.rs` (385 lignes) ne contient aucun `#[cfg(test)] mod tests`. Les fonctions clés `mono_dimension_in`, `wrap_class_or_handle`, `rebuild_method_table`, `clone_field_layout`, `method_substitution` ne sont couvertes par AUCUN test direct (`grep` sur les `*test*.rs` du périmètre = 0 match). Les tests d'intégration `axle_sema/tests/generics.rs` couvrent les 4 modes d'échec + le happy path `ArrayList<i32>`, mais pas :
- la collapse classe→`i64` (`mono_dimension_in` sur `User`, `HeapOwned<User>`, `Borrow<User>`),
- le wrap conditionnel handle vs heap (`wrap_class_or_handle`),
- la non-collision de cache pour deux dimensions distinctes (`ArrayList<i32>` vs `ArrayList<i64>` → deux instances),
- le rebuild de table de méthodes (clé courte préservée, fid remappé).

**Pourquoi c'est un risque.** `mono_dimension_in` est le point exact où un retour `"i32"` au lieu de `"i64"` tronquerait un store de pointeur (Finding 1) — sans test, une régression de cette ligne passe inaperçue jusqu'au segfault runtime. CONV-032/033 exige happy path + cas d'erreur par unité testable.

**Correction proposée (iso-sémantique, ajout pur).** Ajouter `#[cfg(test)] mod tests` à `instantiate/mod.rs` avec, au minimum :
- `test_mono_dimension_in_user_class_collapses_to_i64`, idem pour `HeapOwned/HeapShared/Borrow/ArenaRef` enveloppant `User`.
- `test_mono_dimension_in_primitive_defers_to_hir` (`i8`→`i32`, `f32`→`f64`, `bool`→`i32`).
- `test_mono_dimension_in_composite_returns_none` (`Array`, `Tuple`, `Nullable`).
- `test_wrap_class_or_handle_heap_class_wraps_heapowned` vs `test_..._handle_class_stays_bare`.
Ces tests n'exercent que des helpers purs/quasi-purs, sans I/O, donc zéro impact sur le comportement.

**Sévérité : S3** (lacune de tests sur le code le plus à risque mémoire du périmètre).

---

### Finding 6 — Code mort / no-op dans `substitute_body_types` — **RÉSOLU (2026-07-04)**

> **Résolution.** La boucle no-op `p.id = ParamId::new(p.id.0)` et son
> commentaire faux ont disparu : `grep ParamId::new` sur
> `hir_builder/stdlib_class/` ne renvoie plus que des fixtures de test dans
> `register.rs`. Le clonage/remap des corps passe depuis par les helpers
> partagés `HirTypeIdRewrite` / `refresh_subtree_ids`
> (commits `3cbee672` / `3db973ef` / `d126061d`).
> Texte d'origine conservé ci-dessous.

**Le fait.** `method_clone.rs:221-223` :
```rust
for p in &mut new_fn.params {
    p.id = axle_hir::ParamId::new(p.id.0);
}
```
`ParamId::new(p.id.0)` reconstruit un id identique à partir de son propre `.0` : c'est un no-op intégral (le commentaire l.220 dit « reconstruct the id to keep the slot frozen », mais rien n'est gelé — l'id était déjà celui-là, hérité via `..p.clone()` dans `map_ty`).

**Pourquoi c'est un risque.** Bruit qui suggère une intention non réalisée. Un lecteur peut croire qu'une renumérotation a lieu et bâtir dessus. Le commentaire est faux (CONV-029 : intent/why, pas un WHAT mensonger).

**Correction proposée (iso-sémantique).** Supprimer la boucle l.221-223 et le commentaire associé. Aucun effet (l'opération ne change rien).

**Sévérité : S4** (info / nettoyage).

---

### Finding 7 — `mono_dimension_in` : `HeapShared`/`HeapWeak`/`ArenaRef` enveloppant un non-`User` retournent `None` silencieusement, là où `mono_dimension()` pur n'est jamais consulté pour ces wrappers — **RÉSOLU (2026-07-04)**

> **Résolution.** La doc-tête de `mono_dimension_in`
> (`instantiate/mod.rs:72-104`) documente exactement la clarification
> demandée : « Only a wrapper that bottoms out in a **class** is flattened.
> A wrapper around a primitive — `HeapShared<i32>`, `Borrow<i64>` — has no
> class id, so it falls through to `mono_dimension`, which returns `None`
> for every wrapper … so it is correctly rejected as "no flat ABI". »
> Le helper repose désormais sur le réducteur canonique
> `HirType::peel_class_id` (`:105-110`), et le comportement est verrouillé
> par `test_mono_dimension_in_wrapped_primitive_has_no_flat_abi` (`:458`).
> Texte d'origine conservé ci-dessous.

**Le fait.** `mono_dimension_in` (l.69-84) ne réussit que si le wrapper enveloppe un `User(id)` ; sinon il tombe sur `ty.mono_dimension()` (l.84). Or `HirType::mono_dimension()` (`classify.rs:183-188`) renvoie `None` pour `HeapOwned/HeapShared/HeapWeak/Borrow/ArenaRef` quel que soit l'intérieur. Donc un argument générique `HeapShared<i32>` (un `i32` partagé) ou `Borrow<i64>` retourne `None` → `generic_arg_no_flat_abi` → `HirType::Error`.

**Pourquoi c'est un risque.** Faible/non-déclenché : un type-arg `HeapShared<primitif>` n'a pas de surface source réaliste dans les collections stdlib actuelles (on écrit `ArrayList<i32>`, pas `ArrayList<shared i32>`). Mais le code laisse penser (via le match étendu sur les 5 wrappers) qu'il gère ces formes, alors qu'il ne les gère que pour les classes. Incohérence entre l'intention apparente du match et le résultat.

**Correction proposée (iso-sémantique).** Documenter dans la doc-tête de `mono_dimension_in` que seuls les wrappers de **classe** sont aplatis (`Wrapper<User>` → `i64`), et que tout autre `Wrapper<primitif>` est délibérément refusé comme « no flat ABI » (les primitifs ne se passent jamais par référence à travers le boundary FFI générique). Pas de changement de code.

**Sévérité : S4** (clarification ; comportement actuel correct pour la surface réelle).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Type | Régression corrigée |
|---|---------|---------------|----------|------|----------------------|
| 1 | Doc SSOT `MONO_DIMS`/`classify` dit « classe → i32 », le code fait « → i64 » | `abi/stdlib_symbol.rs:62-64`, `ty/classify.rs:178-182` vs `instantiate/mod.rs:68-85` | **S3** | doc trompeuse sur la sûreté | nulle (doc only) |
| 2 | Effacement par dim ABI : `.get()` typé sur la 1ʳᵉ classe vue de même dimension — **RÉSOLU 2026-07-03** (cache sur args concrets `instantiate/mod.rs:303` ; `method_substitution` sur les vrais `type_args` `queries.rs:19-28`) | `instantiate/mod.rs:303` ; `instantiate/queries.rs:19-28` | **S2** | soundness de typage — clos | — |
| 3 | Classe field-less à corps → ctor `_new` natif inexistant (latent) | `synthesize.rs:158-170,225-235` | **S3** | undefined-symbol latent | nulle sur stdlib actuelle |
| 4 | Save/restore compteurs dupliqué au lieu de `with_saved_fn_counters` | `native_fn.rs:93-134` | **S3** | drift d'invariant | nulle (helper équivalent) |
| 5 | Aucun test unitaire sur le cœur d'instanciation | `instantiate/mod.rs` (385 l., 0 test) | **S3** | régression mémoire non détectée | nulle (ajout pur) |
| 6 | No-op `ParamId::new(p.id.0)` + commentaire faux | `method_clone.rs:220-223` | **S4** | bruit / intention fausse | nulle |
| 7 | `mono_dimension_in` n'aplatit que `Wrapper<User>`, match trompeur | `instantiate/mod.rs:69-84` | **S4** | clarté | nulle |

**Priorité d'action** : 1 (doc dangereuse, rapide) → 4 + 6 (nettoyage mécanique sûr) → 5 (filet de tests) → 3 (durcissement classification). Le 2 est clos (2026-07-03) par le cache sur arguments concrets.

**Statut 2026-07-04** : les 7 findings sont clos sur HEAD (preuves sous chaque
finding). Unique action restante, hors périmètre de cet audit : corriger le
commentaire du test `mono_dimension_class_wrappers_return_none`
(`crates/axle_hir/src/ty/mod.rs:221-224`) qui répète « handle class → "i32" » —
une ligne, pour `@dev`.

Aucune faille de sûreté mémoire (S1) trouvée : le périmètre est sans `unsafe`, sans pointeur brut, et les annotations type-driven que codegen GEP/sizeof sont remappées exhaustivement par `body_subst.rs`.
