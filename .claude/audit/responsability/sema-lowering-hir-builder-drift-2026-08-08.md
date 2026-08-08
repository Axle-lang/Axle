# Audit de responsabilité — l'étage de lowering AST→HIR et les checks bloquants

> Ledger de reprise. Branche `enrichssment`. Tranche exclusive :
> `hir_builder/**`, `hir_checks/**`, `assignability/**`, `pretty/**`,
> `error/**`, `lib.rs` — tout sous `crates/2-sema/axle_sema/src/`.
>
> Complète `.claude/roadmap/responsibility-audit.md` (codegen / runtime /
> kernels / `axle_hir`) sans le recouper. Ce qui y est déjà écrit n'est pas
> répété ; les points confirmés le sont en une ligne.

## Périmètre & méthode

**Question posée.** Le contrat du dépôt est « sema décide, codegen
transcrit ». L'audit codegen a montré que codegen re-dérive. La question
symétrique est : **sema décide-t-il vraiment, et écrit-il ce qu'il décide ?**
Un fait que le builder connaît au moment du lowering et qu'il ne stampe pas
est perdu — il sera redérivé plus tard, moins bien, par une passe qui voit
moins de contexte. C'est la même dérive, un étage plus haut.

Trois axes tenus pendant la lecture :

1. **Le fait est-il écrit ?** Le builder résout un nom, une staticité, une
   arité, une provenance — puis jette. Qui le redérive ?
2. **Le fait est-il dérivé de la propriété ou de l'orthographe ?** Le
   dépôt paie déjà pour cette erreur (`arg_is_moved` branché sur
   `HirCallTarget::Method`). Elle est ici encore présente et vivante.
3. **Le défaut est-il conservateur, et dans quel sens ?** Un `unwrap_or`,
   un `_ =>`, un `if let` sans `else` est une décision de compilation qui
   n'a pas de nom et pas de garde.

**Méthode.** 215 fichiers de la tranche lus ou balayés. Comptages
mécaniques sur l'arbre (hors modules de test) :

| Motif | `hir_builder` | `hir_checks` | `assignability` | `pretty` | `error` |
|---|---:|---:|---:|---:|---:|
| bras `_ =>` | 165 | 32 | 8 | 2 | 5 |
| `matches!` | 331 | 22 | 11 | 1 | 1 |
| famille `unwrap_or*` | 77 | 12 | 1 | 7 | 0 |

Ces trois nombres ne sont pas des violations en soi — ils sont la **surface
de dérive**. Chaque constat ci-dessous en découpe une part nommée.

**Le résultat n'est pas une liste dispersée, c'est quatre motifs
systémiques :**

1. **Le builder décide par l'orthographe.** Préfixe `__` = privé, préfixe
   `__lambda_` = lambda hoistée, nom `"Shared"` / `"Weak"` / `"Async"` =
   récepteur intrinsèque. Aucun de ces faits n'est un champ.
2. **Le builder connaît et jette.** La staticité d'un appel, la classe
   pelée d'un `throw`, la provenance d'un type (stdlib / user / synthétisé
   / monomorphisé), l'origine d'un `HirLocal` — calculés pendant le
   lowering, jamais stampés, redérivés en aval.
3. **Deux tables tenues en phase par rien.** `numeric_rank` vs
   `HirType::is_integer`, `pretty::type_name` (scan linéaire, « la table
   n'est pas alignée ») vs `assignability::is_subclass_of` (indexation
   directe, « la table est alignée ») vs `axle_hir::type_def`
   (`.get(id.0)`). Deux de ces trois affirmations ne peuvent pas être
   vraies ensemble.
4. **La couverture de test est inversement corrélée au risque.** Les
   fichiers les plus décisionnels de la tranche — résolution de méthode,
   vérification de signature, synthèse de classe stdlib, pré-enregistrement
   des ids — n'ont aucun test unitaire ; les fichiers de rendu en ont.

---

## Cartographie exhaustive des fichiers

Légende du verdict :

- **sain** — responsabilité claire, taille tenue, pas de dérive relevée.
- **découper** — dépasse ou frôle les 450 lignes de production (CONV-017),
  ou mélange deux responsabilités séparables.
- **responsabilité** — le fichier décide quelque chose qui appartient
  ailleurs, ou redérive un fait déjà connu.
- **non testé** — production ≥ 100 lignes décisionnelles, zéro module de
  test inline et pas de fichier de test frère.

`prod` = lignes hors module `#[cfg(test)] mod …` (même frontière que
`tools/watchdogs/check_file_lengths.sh`). `tot` = lignes du fichier.

### `hir_builder/` — racine, contexte, pipeline

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `hir_builder/mod.rs` | 301 | 331 | Point d'entrée AST→HIR ; `build_with_ctx` délègue à `SemaPipeline` | sain |
| `hir_builder/ctx/mod.rs` | 27 | 27 | Câblage du module `ctx` | sain |
| `hir_builder/ctx/lower_ctx.rs` | 520 | 763 | Le porteur d'état threadé dans tout le walk AST→HIR | découper (allowlist du watchdog) |
| `hir_builder/ctx/function_ctx.rs` | 145 | 145 | État par-fonction extrait de `LowerCtx` | sain |
| `hir_builder/ctx/callable.rs` | 96 | 96 | Résolution d'un nom nu en cible appelable | responsabilité (C3) |
| `hir_builder/ctx/snapshot.rs` | 163 | 163 | Snapshot/restore par-fonction pour les fonctions imbriquées | sain |
| `hir_builder/pipeline/mod.rs` | 11 | 11 | Câblage | sain |
| `hir_builder/pipeline/orchestrate.rs` | 376 | 376 | `SemaPipeline` — driver à étapes nommées | non testé |
| `hir_builder/pipeline/front.rs` | 160 | 160 | Moitié avant : synthèse, enregistrement de noms, exports, mangling | non testé |
| `hir_builder/pipeline/checks_schedule.rs` | 155 | 219 | La table de schedule des checks bloquants | sain |
| `hir_builder/pipeline/support.rs` | 41 | 41 | Données + helpers purs du pipeline | sain |
| `hir_builder/scope.rs` | 187 | 325 | Scope lexical pour la résolution de noms | sain |
| `hir_builder/tables.rs` | 446 | 528 | Tables de noms + signatures partagées par le pipeline | découper (frôle le cap) |
| `hir_builder/synthesis.rs` | 417 | 513 | Pré-passes de synthèse prélude / `use` | découper |
| `hir_builder/declaration_visitor.rs` | 93 | 93 | Walker traits + génériques partagé par deux pré-passes | sain |
| `hir_builder/exports.rs` | 88 | 88 | Index d'exports cross-crate | sain |
| `hir_builder/null_scope.rs` | 89 | 170 | Table de narrowing `Nullable<T>` | sain |
| `hir_builder/null_propagate.rs` | 107 | 291 | Propagation du narrowing null depuis les conditions | sain |
| `hir_builder/type_scope.rs` | 94 | 162 | Table de smart-cast prouvée par `is` | sain |
| `hir_builder/type_propagate.rs` | 87 | 193 | Propagation du narrowing `is` | sain |
| `hir_builder/util/mod.rs` | 5 | 5 | Câblage | sain |
| `hir_builder/util/root_binding.rs` | 60 | 200 | Résout la liaison racine derrière une chaîne d'accès | sain |

### `hir_builder/passes/` — pré-passes déclaratives

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `passes/mod.rs` | 301 | 400 | Les trois passes déclaratives séquentielles | sain |
| `passes/preregister_ids.rs` | 349 | 349 | Passe 1 — `RegisterVisitor`, mint des `TypeId`/`FunctionId` | non testé |
| `passes/preregister_signatures.rs` | 249 | 249 | Passe 2 — `SignatureVisitor` | non testé |
| `passes/field_layouts.rs` | 100 | 100 | Passe 2.5 — layouts de champs hérités, indépendants de l'ordre | sain |
| `passes/inheritance_check.rs` | 183 | 318 | Passe 2.6 — validation d'héritage indépendante de l'ordre | sain |
| `passes/lower_decls.rs` | 387 | 560 | Passe 3 — `LowerDeclarationsVisitor` | sain |
| `passes/global_const_eval.rs` | 191 | 531 | Évaluation des initialiseurs de constantes globales | sain |
| `passes/xcrate.rs` | 68 | 68 | Résolution `use <dep>::…` cross-crate | sain |

### `hir_builder/expr/` — dispatch et feuilles

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `expr/mod.rs` | 387 | 389 | Le dispatcher AST-expression → HIR | découper (frôle le cap) |
| `expr/tests.rs` | 317 | 317 | Tests du dispatcher d'expressions | — |
| `expr/leaves/mod.rs` | 8 | 8 | Câblage | sain |
| `expr/leaves/identifier.rs` | 215 | 298 | `Identifier(name)` résolu via `ScopeEnv` | responsabilité (C4) |
| `expr/leaves/literals.rs` | 258 | 258 | Littéral AST → littéral HIR | non testé |
| `expr/leaves/scoped_path.rs` | 186 | 429 | `Namespace::name` — variante d'enum ou constante associée | sain |
| `expr/leaves/self_expr.rs` | 56 | 101 | `self` — récepteur de la méthode englobante | sain |
| `expr/access_grp/mod.rs` | 8 | 8 | Câblage | sain |
| `expr/access_grp/access.rs` | 375 | 490 | `obj.field`, `obj?.field` | sain |
| `expr/access_grp/lvalue.rs` | 295 | 543 | Expression AST utilisée comme cible d'affectation → lvalue HIR | sain |
| `expr/access_grp/pointer_ops.rs` | 131 | 245 | Opérations mono-opérande sur pointeur | sain |
| `expr/assignment/mod.rs` | 410 | 677 | `x = v`, `x += v`, `x++`, … | découper |
| `expr/assignment/classify.rs` | 55 | 55 | Classificateurs d'opérateur pour l'affectation composée | sain |
| `expr/assignment/narrowing.rs` | 85 | 85 | Invalidation du narrowing à l'écriture | sain |
| `expr/assignment/rmw.rs` | 203 | 402 | Reconnaissance read-modify-write `a[e] = a[e] OP v` | sain |
| `expr/binary/mod.rs` | 7 | 7 | Câblage | sain |
| `expr/binary/arith.rs` | 208 | 395 | `+ - * / %` | sain |
| `expr/binary/bit.rs` | 70 | 205 | `& \| ^ << >> >>>` | sain |
| `expr/binary/cmp.rs` | 128 | 235 | `== != < <= > >=` | sain |
| `expr/binary/logic.rs` | 48 | 108 | `&& \|\|` | sain |
| `expr/binary/range.rs` | 96 | 209 | `a..b` / `a..=b` | sain |
| `expr/coerce/mod.rs` | 8 | 8 | Câblage | sain |
| `expr/coerce/type_ops.rs` | 405 | 846 | `expr as T`, `expr is T`, `expr !is T` | découper |
| `expr/coerce/string_concat.rs` | 144 | 357 | Concaténation de chaînes et interpolation | sain |
| `expr/coerce/unary.rs` | 83 | 162 | Unaire AST → `Unary` HIR | sain |
| `expr/ctrl/mod.rs` | 92 | 213 | Bloc / ternaire / bloc async | sain |
| `expr/ctrl/catch_expr.rs` | 203 | 302 | `expr catch e { handler }` | sain |
| `expr/ctrl/lambda.rs` | 349 | 526 | `(params) => body`, `async (params) => body` | responsabilité (C1) |
| `expr/ctrl/lambda_capture.rs` | 185 | 185 | Collecte de captures + réécriture de corps | non testé |
| `expr/ctrl/match_expr/mod.rs` | 308 | 693 | `match value { … }` | sain |
| `expr/ctrl/match_expr/pattern_lower.rs` | 421 | 590 | Lowering des motifs de `match` | découper (frôle le cap) |
| `expr/ctrl/match_type.rs` | 135 | 213 | `match type <T> { … }` — switch de types compile-time | sain |
| `expr/mem/mod.rs` | 14 | 14 | Câblage | sain |
| `expr/mem/allocation.rs` | 331 | 331 | `new`, `malloc`, allocation arène / pile | sain |
| `expr/mem/allocation_tests.rs` | 205 | 205 | Tests d'allocation | — |
| `expr/mem/array_concat.rs` | 344 | 344 | `[a, ...b, c]`, `a + b` sur tableaux | non testé |
| `expr/mem/collections.rs` | 476 | 751 | Littéraux de collection + accès indexé | découper (allowlist du watchdog) |
| `expr/mem/ctor_check.rs` | 164 | 164 | Validation de signature de constructeur | non testé |
| `expr/mem/owning_array.rs` | 174 | 174 | Désucrage d'un littéral de tableau à éléments possédants | non testé |

### `hir_builder/expr/dispatch/` — la surface d'appel

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `dispatch/mod.rs` | 10 | 10 | Câblage | sain |
| `dispatch/concurrency.rs` | 146 | 261 | `spawn f(...)`, `await future` | sain |
| `dispatch/calls_tests.rs` | 604 | 604 | Tests des lowerings d'appel | — |
| `dispatch/calls/mod.rs` | 44 | 44 | Câblage du groupe d'appel | sain |
| `dispatch/calls/free_function.rs` | 392 | 513 | `f(args)` | responsabilité (C1) |
| `dispatch/calls/method.rs` | 409 | 409 | `obj.method(args)` + static | **responsabilité (C1) + non testé** |
| `dispatch/calls/resolution.rs` | 149 | 149 | Résolution de méthode + choix de surcharge | non testé |
| `dispatch/calls/signature.rs` | 245 | 245 | Vérifications d'arité + de types d'arguments | non testé |
| `dispatch/calls/return_ty.rs` | 127 | 127 | Recherche du type de retour d'une cible résolue | non testé |
| `dispatch/calls/static_call.rs` | 171 | 171 | `ClassName::method(args)` | **responsabilité (C2) + non testé** |
| `dispatch/calls/enum_ctor.rs` | 132 | 132 | `Enum::Variant(args)` | non testé |
| `dispatch/calls/primitives.rs` | 129 | 129 | Dispatch de membre sur récepteur primitif | non testé |
| `dispatch/calls/safe_method.rs` | 49 | 49 | `object?.method(args)` | sain |
| `dispatch/calls/safe_nav.rs` | 128 | 128 | Le désucrage `?.` partagé | non testé |
| `dispatch/calls/shared_call.rs` | 88 | 88 | `Shared::wrap` / `try_unwrap` / `downgrade` | responsabilité (C2) |
| `dispatch/calls/weak_call.rs` | 39 | 39 | `Weak::upgrade(w)` | responsabilité (C2) |
| `dispatch/calls/async_call.rs` | 112 | 112 | `Async::all(futures)` | responsabilité (C2) |
| `dispatch/calls/task_methods.rs` | 92 | 92 | Dispatch de méthode sur `Task` / `Future` | non testé |
| `dispatch/calls/struct_receiver.rs` | 34 | 34 | Adapte un récepteur valeur au `self` pointeur attendu | sain |
| `dispatch/calls/lambda_args.rs` | 129 | 232 | Propagation du type attendu vers un argument lambda | sain |
| `dispatch/calls/trait_dispatch.rs` | 168 | 168 | Appel sur récepteur typé trait | non testé |
| `dispatch/calls/trait_fallback.rs` | 126 | 126 | Fallbacks de méthode fournis par un trait | non testé |
| `dispatch/calls/trait_box/mod.rs` | 220 | 260 | Coercion valeur → boîte de trait | sain |
| `dispatch/calls/trait_box/synth.rs` | 306 | 306 | Synthèse de la classe boîte / ctor / shim d'unbox | non testé |
| `dispatch/calls/unchecked_index.rs` | 164 | 164 | `getUnchecked` / `setUnchecked` | non testé |
| `dispatch/calls/vector_builtins/mod.rs` | 413 | 413 | Dispatch des méthodes SIMD | découper + non testé |
| `dispatch/calls/vector_builtins/shape.rs` | 181 | 181 | Helpers de forme + validateurs d'arguments | non testé |
| `dispatch/calls/vector_builtins/lane.rs` | 113 | 113 | `v[k]`, `v.lane(k)`, `v.withLane(k, x)` | non testé |
| `dispatch/calls/vector_builtins/helpers.rs` | 110 | 110 | Gardes + constructeurs de récupération partagés | sain |
| `dispatch/calls/vector_builtins/splat.rs` | 82 | 82 | `Splat` / `LiteralConstruct` | sain |
| `dispatch/calls/vector_builtins/blend.rs` | 68 | 68 | `select(mask, a, b)` | sain |
| `dispatch/calls/vector_builtins/mask.rs` | 53 | 99 | `movemask(v)` | sain |
| `dispatch/calls/vector_builtins/memory.rs` | 40 | 40 | `load(buf, i)` | sain |

### `hir_builder/stmt/` et `function/`

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `stmt/mod.rs` | 186 | 260 | Le dispatcher statement AST → HIR | sain |
| `stmt/block.rs` | 109 | 200 | `Block` AST → `HirBlock` | sain |
| `stmt/var_decl.rs` | 294 | 369 | `let x : T = init;` / `const` | sain |
| `stmt/loops.rs` | 323 | 416 | `while`, `do-while`, `for` C-style, `for-of` | responsabilité (C5) |
| `stmt/exceptions.rs` | 228 | 371 | `throw`, `try/catch`, `try(resources)` | responsabilité (C6) |
| `stmt/if_stmt.rs` | 81 | 117 | `if / else if / else` | sain |
| `stmt/misc.rs` | 200 | 278 | `synchronized`, `defer`, `free`, … | sain |
| `stmt/return_stmt.rs` | 52 | 104 | `return;` / `return expr;` | sain |
| `function/mod.rs` | 382 | 688 | `FunctionDecl` AST → `HirFunction` | sain |
| `function/builder.rs` | 440 | 440 | `HirFunctionBuilder` — l'implémentation partagée | découper + non testé |
| `function/lower_param.rs` | 60 | 60 | Lowering d'un `Parameter` unique | sain |
| `function/trait_methods.rs` | 137 | 137 | Corps `impl Self` et défauts de trait greffés | non testé |
| `function/fp_mode.rs` | 41 | 41 | `@fast` / `@strict` → `FpMode` | sain |
| `synth_dtor/mod.rs` | 408 | 775 | Synthèse d'un destructeur par classe possédante | découper |
| `synth_dtor/field_cleanup.rs` | 174 | 174 | Classification de nettoyage par champ | non testé |

### `hir_builder/type_def/` et `types/`

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `type_def/mod.rs` | 118 | 294 | Déclarations de type AST → `HirTypeDef` | sain |
| `type_def/class.rs` | 401 | 401 | `ClassDecl` → `HirTypeDef::Class` / `Exception` | découper + non testé |
| `type_def/enum_.rs` | 286 | 455 | `EnumDecl` → `HirTypeDef::Enum` | sain |
| `type_def/struct_.rs` | 101 | 101 | `StructDecl` → `HirTypeDef::Struct` | sain |
| `type_def/trait_def.rs` | 289 | 289 | `TraitDecl` → `HirTypeDef::Trait` | non testé |
| `type_def/trait_default.rs` | 436 | 714 | Greffe des corps de méthode par défaut sur une classe | découper |
| `type_def/trait_default_value.rs` | 261 | 261 | Idem sur un struct ou un enum | non testé |
| `type_def/when_methods.rs` | 157 | 157 | Groupes de méthodes conditionnelles `when T : Bound` | non testé |
| `type_def/layout.rs` | 72 | 72 | Aplatissement du layout de champs hérités | sain |
| `type_def/alias.rs` | 19 | 19 | `TypeAliasDecl` → `HirTypeDef::Alias` | sain |
| `types/mod.rs` | 450 | 452 | `AxleType` → `HirType` | **découper (au cap)** |
| `types/names.rs` | 69 | 141 | Analyse pure de nom de type | sain |
| `types/named_refs.rs` | 64 | 121 | Collecte des références `Named { name }` | sain |
| `types/tests.rs` | 228 | 228 | Tests de résolution de type | — |

### `hir_builder/stdlib_class/`

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `stdlib_class/mod.rs` | 182 | 182 | Synthèse des déclarations HIR des classes stdlib | non testé |
| `stdlib_class/synthesize.rs` | 378 | 548 | Synthèse par classe depuis `HirClassExport` | responsabilité (C8) |
| `stdlib_class/synthesize_trait.rs` | 221 | 221 | Synthèse par trait depuis `HirTraitExport` | non testé |
| `stdlib_class/register.rs` | 405 | 473 | Synthèse des quatre formes de constructeur | découper |
| `stdlib_class/register_methods.rs` | 103 | 103 | Enregistrement par méthode | non testé |
| `stdlib_class/type_ref.rs` | 190 | 485 | `HirTypeRef` sérialisé → `HirType` | sain |
| `stdlib_class/generic_template.rs` | 258 | 258 | Reconstruction du template d'une classe générique | non testé |
| `stdlib_class/free_function.rs` | 211 | 211 | Synthèse d'une fonction libre stdlib native | non testé |
| `stdlib_class/native_fn.rs` | 144 | 144 | Synthèse d'une `HirFunction` `native` miroir | non testé |
| `stdlib_class/body_remap.rs` | 124 | 171 | Remap d'un corps générique reconstruit | sain |
| `stdlib_class/instantiate/mod.rs` | 439 | 554 | Instanciation de classe générique | découper (frôle le cap) |
| `stdlib_class/instantiate/subst.rs` | 236 | 464 | Helpers de substitution de `HirType` | sain |
| `stdlib_class/instantiate/bounds.rs` | 297 | 297 | Vérification des bounds de l'instanciation | non testé |
| `stdlib_class/instantiate/method_clone.rs` | 292 | 292 | Clonage de méthode par instanciation | non testé |
| `stdlib_class/instantiate/element_ownership.rs` | 262 | 262 | Re-dérivation de l'ownership d'élément par instance | non testé |
| `stdlib_class/instantiate/element_reclaim.rs` | 211 | 211 | Moitié « reclaim » de l'ownership d'élément | non testé |
| `stdlib_class/instantiate/free_fn.rs` | 125 | 125 | Monomorphisation par appel d'une fonction libre générique | non testé |
| `stdlib_class/instantiate/match_type_fold.rs` | 123 | 123 | Résolution `match type` pendant l'instanciation | non testé |
| `stdlib_class/instantiate/when_materialise.rs` | 105 | 105 | Matérialisation des méthodes `when T : Bound` | non testé |
| `stdlib_class/instantiate/body_subst.rs` | 90 | 90 | Substitution de type dans un corps de méthode | non testé |
| `stdlib_class/instantiate/table_rebuild.rs` | 75 | 75 | Reconstruction des tables annexes par instanciation | non testé |
| `stdlib_class/instantiate/queries.rs` | 45 | 45 | Requêtes post-instanciation | sain |

### `hir_builder/bounds/` et `int_eval/`

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `bounds/mod.rs` | 192 | 484 | Inférence de bornes compile-time pour l'indexation | sain |
| `bounds/infer.rs` | 223 | 528 | Inférence d'intervalle pour une expression HIR | responsabilité (C9) |
| `bounds/propagate.rs` | 175 | 392 | Propagation de contraintes depuis les conditions `if` | sain |
| `bounds/scope.rs` | 227 | 310 | État flow-sensitive lu par le check de bornes | responsabilité (C9) |
| `int_eval/mod.rs` | 144 | 311 | Évaluation entière compile-time des expressions pures | sain |
| `int_eval/limits.rs` | 55 | 117 | Intervalle de valeurs par type entier signé | responsabilité (C10) |

### `hir_checks/`

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `hir_checks/mod.rs` | 45 | 64 | Câblage des checkers | sain |
| `hir_checks/harness.rs` | 27 | 27 | Le driver partagé `for_each_user_function` | sain |
| `hir_checks/async_check.rs` | 334 | 723 | Gardes structurelles sur les corps `async fn` (E0721-E0726) | sain |
| `hir_checks/double_await.rs` | 376 | 783 | Analyse d'usage linéaire des handles `Task`/`Future` | découper |
| `hir_checks/exception_check.rs` | 442 | 561 | Couverture d'exception (E0005) | découper |
| `hir_checks/closeable_check.rs` | 230 | 562 | Fuite de `Closeable` local (E0511) | sain |
| `hir_checks/closure_capture.rs` | 77 | 174 | Closure capturante franchissant une frontière de concurrence | sain |
| `hir_checks/ctor_field_init.rs` | 346 | 346 | E0740 — champ heap non-nullable non initialisé | non testé |
| `hir_checks/return_type.rs` | 103 | 287 | Compatibilité de type de l'expression de retour | sain |
| `hir_checks/range_check.rs` | 77 | 230 | `for-of` sur un itérable non-`Range<T>` | sain |
| `hir_checks/trait_conformance.rs` | 405 | 736 | Conformité de trait (E0026 / E0029) | découper |
| `hir_checks/trait_field_gate.rs` | 94 | 94 | E0709 — champ typé trait pas totalement supporté | non testé |
| `hir_checks/value_trait_use.rs` | 109 | 109 | E0605 — trait sans implémenteur utilisé comme type valeur | non testé |
| `hir_checks/unsupported_features.rs` | 164 | 324 | Rejet des formes HIR que codegen ne sait pas abaisser | sain |
| `hir_checks/main_present.rs` | 38 | 123 | E0001 — pas de `main` | sain |
| `hir_checks/flow/mod.rs` | 60 | 120 | Câblage des checks de flot | sain |
| `hir_checks/flow/reachable_return.rs` | 33 | 394 | Retour manquant sur un chemin | sain |
| `hir_checks/flow/bare_return.rs` | 31 | 89 | `return;` nu dans une fonction non-void | sain |
| `hir_checks/flow/bool_condition.rs` | 66 | 216 | Condition non booléenne | sain |
| `hir_checks/flow/break_continue.rs` | 131 | 353 | `break` / `continue` hors boucle | sain |
| `hir_checks/flow/definite_assignment/mod.rs` | 450 | 885 | E0010 — lecture d'un local possiblement non initialisé | **découper (au-dessus du cap)** |
| `hir_checks/flow/definite_assignment/collect.rs` | 141 | 294 | Collecteurs de pré-scan | sain |
| `hir_checks/ownership/mod.rs` | 44 | 108 | Câblage des règles d'ownership | sain |
| `hir_checks/ownership/borrow_escape.rs` | 318 | 534 | Échappement d'emprunt (E0513) | sain |
| `hir_checks/ownership/mutate.rs` | 54 | 162 | E0281 — `mut<T>` jamais muté | sain |
| `hir_checks/ownership/receiver_mut.rs` | 145 | 145 | E0283 — `self` en lecture seule muté | non testé |
| `hir_checks/ownership/flow/mod.rs` | 93 | 502 | Tracker d'ownership flow-sensitive | sain |
| `hir_checks/ownership/flow/state.rs` | 177 | 209 | Treillis d'état du tracker | sain |
| `hir_checks/ownership/flow/tracker.rs` | 76 | 76 | Le bundle contexte + accumulateurs | sain |
| `hir_checks/ownership/flow/diagnostics.rs` | 160 | 160 | Effets de bord par nœud du walker | non testé |
| `hir_checks/ownership/flow/walk/mod.rs` | 94 | 94 | Walker récursif | sain |
| `hir_checks/ownership/flow/walk/stmt.rs` | 199 | 199 | Walker au niveau statement | non testé |
| `hir_checks/ownership/flow/walk/expr.rs` | 296 | 416 | Walker au niveau expression | sain |
| `hir_checks/ownership/flow/walk/branches.rs` | 137 | 137 | Helper de point fixe de boucle | non testé |

### `assignability/`, `pretty/`, `error/`, `lib.rs`

| Fichier | prod | tot | Rôle | Verdict |
|---|---:|---:|---|---|
| `assignability/mod.rs` | 262 | 668 | Le jeu de règles canonique d'assignabilité | responsabilité (C11) |
| `assignability/rules.rs` | 302 | 302 | Dispatchers de règles par forme | responsabilité (C12) |
| `pretty/mod.rs` | 153 | 283 | Rendu utilisateur d'un `HirType` | responsabilité (C13) |
| `pretty/hir_dump/mod.rs` | 261 | 360 | Pretty-printer indenté d'un `HirProgram` | sain |
| `pretty/hir_dump/expr.rs` | 535 | 610 | Rendu côté expression | découper (allowlist du watchdog) |
| `pretty/hir_dump/stmt.rs` | 403 | 500 | Rendu côté statement | sain |
| `pretty/hir_dump/ops.rs` | 45 | 84 | Tables opérateur → orthographe de surface | sain |
| `error/mod.rs` | 22 | 22 | Câblage des diagnostics | sain |
| `error/code.rs` | 421 | 460 | Codes d'erreur numériques, un variant par slot `Exxxx` | sain |
| `error/diag.rs` | 159 | 219 | `SemanticError` + la macro `def_error!` | sain |
| `error/msg/mod.rs` | 23 | 23 | Câblage des factories thématiques | sain |
| `error/msg/access.rs` | 154 | 154 | Diagnostics d'accès membre / site d'appel | sain |
| `error/msg/arith.rs` | 86 | 86 | Diagnostics d'opérateurs | sain |
| `error/msg/async_rules.rs` | 49 | 49 | Diagnostics async structurels | sain |
| `error/msg/bounds.rs` | 25 | 25 | Diagnostics de bornes | sain |
| `error/msg/concurrency.rs` | 99 | 99 | Diagnostics de concurrence | sain |
| `error/msg/exception.rs` | 88 | 88 | Diagnostics d'exception | sain |
| `error/msg/flow.rs` | 282 | 282 | Diagnostics de flot de contrôle | sain |
| `error/msg/globals.rs` | 19 | 19 | Diagnostics de globales top-level | sain |
| `error/msg/internal.rs` | 159 | 159 | Diagnostics d'invariant interne | sain |
| `error/msg/memory.rs` | 27 | 27 | Diagnostics de sûreté mémoire (`unsafe`) | sain |
| `error/msg/name.rs` | 202 | 202 | Diagnostics de résolution de nom | sain |
| `error/msg/oop.rs` | 168 | 168 | Diagnostics orientés objet | sain |
| `error/msg/ownership.rs` | 76 | 76 | Diagnostics d'ownership / refcount | sain |
| `error/msg/pattern.rs` | 56 | 56 | Tags portés par `HirPattern::Unsupported` | responsabilité (C14) |
| `error/msg/simd.rs` | 122 | 122 | Diagnostics de dispatch vectoriel | sain |
| `error/msg/types.rs` | 269 | 269 | Famille des mésappariements de type | sain |
| `error/msg/unsupported.rs` | 144 | 144 | Diagnostics des formes non abaissables | sain |
| `lib.rs` | 22 | 74 | Surface publique de la crate | sain |

**Total : 215 fichiers cartographiés** (dont 5 fichiers entièrement de test,
marqués `—`).

---

## Constats

### C1 — `HirPattern::Unsupported(String)` : sema sait pourquoi, et l'oublie dans une chaîne — P0

**Symptôme.** Quand une forme de motif n'est pas abaissable, sema en
connaît la raison exacte parmi **onze** cas énumérés. Il l'encode en
`String` et l'attache au HIR. Codegen la ressort verbatim dans un
`CodegenError::Unsupported` **sans span**. Et pour trois de ces onze cas,
**sema n'émet aucun diagnostic du tout** — le programme traverse toute la
sema en vert et meurt au backend.

**Preuve.**

- Le porteur : `crates/0-base/axle_hir/src/pattern.rs:96`
  `Unsupported(String)`.
- Les onze tags : `crates/2-sema/axle_sema/src/error/msg/pattern.rs:18-56`
  (`NULL_ON_NON_NULLABLE`, `FLOAT_LITERAL`, `STRING_LITERAL`,
  `NON_LITERAL_EXPR`, `VARIANT`, `STRUCT_UNKNOWN_TYPE`,
  `STRUCT_TYPE_MISMATCH`, `STRUCT_UNKNOWN_FIELD`, `OR_BINDING`,
  `RANGE_LO_NOT_NUMERIC`, `RANGE_HI_NOT_NUMERIC`).
- Les sites de production, tous dans
  `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`
  : `:83`, `:88`, `:90`, `:92`, `:241`, `:261`, `:276`, `:288`, `:335`,
  `:346`, `:356`.
- **Les trois sans diagnostic** : `:88` (`match x { 1.5 => … }`), `:90`
  (`match s { "hello" => … }`), `:92` (tout le reste — un appel, une
  expression composée en position de motif).
- Le consommateur :
  `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs:194`
  `HirPattern::Unsupported(what) => Err(unsupported(…))`.
- Le check censé fermer cette classe,
  `crates/2-sema/axle_sema/src/hir_checks/unsupported_features.rs`, ne
  contient **aucune** occurrence de `Pattern` ni de `Match` (vérifié par
  grep sur le fichier entier).

**Pourquoi c'est un risque.** `.claude/docs/sema/lowering/ast-to-hir-contract.md:11`
affirme : « Unlowered shapes are rejected at sema time, **with a span**. »
C'est faux pour les motifs. `match s { "hello" => … }` — la forme la plus
naturelle qu'un utilisateur écrira en découvrant `match` — produit une
erreur backend sans fichier, sans ligne, sans colonne. La doc ment
(CONV-035). Et le `_ =>` de `:92` est un puits : n'importe quelle forme
d'expression future en position de motif y tombe silencieusement.

**Correction proposée.**

Dans `crates/0-base/axle_hir/src/pattern.rs`, remplacer le payload `String`
par un fait typé, match total :

```rust
/// Pourquoi une forme de motif n'est pas abaissable. Chaque variante est
/// décidée par `hir_builder::expr::ctrl::match_expr::pattern_lower` et lue
/// par `hir_checks::unsupported_features` (qui la transforme en E07xx avec
/// le span de l'arm) et par le rendu de diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnsupportedPattern {
    NullOnNonNullable,
    FloatLiteral,
    StringLiteral,
    NonLiteralExpr,
    VariantDestructuring,
    StructUnknownType,
    StructTypeMismatch,
    StructUnknownField,
    OrPatternBinding,
    RangeLowerNotNumeric,
    RangeUpperNotNumeric,
}

impl UnsupportedPattern {
    /// L'orthographe utilisateur de la forme refusée.
    pub fn describe(self) -> &'static str { /* match total */ }
    /// `true` quand sema a déjà émis un diagnostic typé pour cette forme :
    /// le check en aval ne double pas le message, il vérifie seulement
    /// qu'aucun cas `false` n'atteint codegen.
    pub fn diagnosed_upstream(self) -> bool { /* match total */ }
}
```

`HirPattern::Unsupported(UnsupportedPattern)` porte alors un `Copy` de
1 octet au lieu d'une allocation `String` par arm refusé.

Le motif doit aussi porter son span pour que le check puisse pointer :
`HirPattern::Unsupported { reason: UnsupportedPattern, span: Span }`.
Puis dans `hir_checks/unsupported_features.rs`, une règle qui visite chaque
arm de `HirExprKind::Match` et émet
`SemanticError::match_pattern_unsupported(reason.describe(), span)` pour
tout `reason` dont `diagnosed_upstream()` est `false`. Enfin,
`error/msg/pattern.rs` disparaît (ses onze `const` deviennent les bras de
`describe()`) et le site `match_expr.rs:194` côté codegen devient un
`internal_err` — plus un `Unsupported`, ce qui décrémente le compteur de
`check_unsupported_in_codegen.sh`.

**Garde.** Trois samples `tests/samples/compile_fail/` :
`match_string_literal_pattern.axle`, `match_float_literal_pattern.axle`,
`match_call_in_pattern.axle`, chacun attendant le nouveau E07xx **avec sa
ligne**. Les trois compilent aujourd'hui côté sema — le test échoue donc
sans le fix, ce qui est la condition posée par `CLAUDE.md`.

---

### C2 — Le builder décide par l'orthographe du nom — P0

**Symptôme.** Quatre faits sémantiques distincts sont dérivés de la façon
dont un identifiant est **écrit**, pas de ce qu'il **est**. C'est
exactement l'erreur que `CLAUDE.md` documente comme payée
(« `arg_is_moved` branchait sur `HirCallTarget::Method` … chaque corps de
réponse http fuyait »).

**Preuve.**

| Fait dérivé | Site | Orthographe interrogée |
|---|---|---|
| visibilité d'une méthode (privée à sa classe) | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:316` | `method.starts_with("__")` |
| récepteur intrinsèque `Shared` | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/static_call.rs:28,54` | `name == "Shared"` |
| récepteur intrinsèque `Weak` | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/static_call.rs:29,61` | `name == "Weak"` |
| récepteur intrinsèque `Async` | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/static_call.rs:69` | `name == "Async"` |
| fonction générique candidate à la monomorphisation | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/free_function.rs:481,486` | `f.name.ends_with("id")` / `f.name.contains("id")` |
| lambda hoistée | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/lambda_args.rs:140` | `f.name.starts_with("__lambda_")` |
| index du champ « message » d'une exception | `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs:198` | `f.name == "message"` |
| méthode `concat` sur récepteur tableau | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:56` | `method == "concat"` |

**Pourquoi c'est un risque.** Trois conséquences distinctes.

1. **`starts_with("__")` (visibilité).** La visibilité d'une méthode est
   une propriété de sa déclaration. Aujourd'hui une classe utilisateur qui
   nomme une méthode `__init` la rend privée sans l'avoir demandé, et une
   méthode stdlib renommée sans son préfixe devient publique en silence.
   Le préfixe `__` sert *aussi*, dans le même fichier, à router les
   `BuiltinId` (`static_call.rs:82`) : deux faits sans rapport partagent
   un canal d'encodage.
2. **`ends_with("id")` (`free_function.rs:481`).** Une fonction libre
   nommée `pyramid`, `valid`, `grid` satisfait `ends_with("id")`. Le code
   est dans un module de test (ligne 481 est dans la moitié `#[cfg(test)]`
   du fichier — production s'arrête à 392) mais l'assertion qu'il porte
   verrouille un comportement par une propriété fausse : le test passe
   pour la mauvaise raison, et il continuera de passer si la
   monomorphisation cesse de fonctionner et qu'une autre fonction finit
   par `id`.
3. **`"Shared"` / `"Weak"` / `"Async"`.** Ce sont des noms de classes
   stdlib. Rien n'empêche un programme utilisateur de déclarer
   `class Shared { … }` — `is_static_receiver` répond `true` avant même de
   consulter `ctx.naming.ids.lookup_type(name)`, donc
   `Shared::wrap(x)` de l'utilisateur est intercepté par l'intrinsèque.

**Correction proposée.**

*(a) Visibilité — un champ, pas un préfixe.* Dans
`crates/0-base/axle_hir/src/program/function.rs` :

```rust
/// D'où une méthode est appelable. Décidé à la déclaration
/// (`hir_builder::type_def::class`) et lu par le gate d'accès.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MethodVisibility {
    /// Appelable depuis n'importe où.
    #[default]
    Public,
    /// Appelable uniquement depuis un corps de la classe qui la déclare —
    /// ni depuis une sous-classe, ni depuis une fonction libre. Ce qui
    /// permet à une analyse de bornes de faire confiance aux invariants
    /// que la méthode maintient : tous ses appelants sont lexicalement
    /// dans la classe et vus ensemble.
    DeclaringClassOnly,
}
```

Champ `visibility: MethodVisibility` sur `HirFunction`, absorbé par
`..Default::default()` (CONV-026), écrit à la déclaration
(`hir_builder/type_def/class.rs` et
`hir_builder/stdlib_class/register_methods.rs`).
`check_private_method_access` (`method.rs:310-321`) devient :

```rust
pub(super) fn check_private_method_access(
    ctx: &mut LowerCtx,
    callee: FunctionId,
    method: &str,
    defining_class: TypeId,
    span: Span,
)
```

et lit `ctx.program.functions[callee.0].visibility` au lieu du préfixe.

*(b) Récepteurs intrinsèques — un enum, pas trois `==`.* Dans
`crates/0-base/axle_common/src/abi.rs`, sous-module `type_name`, les trois
`pub const SHARED: &str = "Shared";` etc. (CONV-005 s'applique : ce sont
des noms que la stdlib et le compilateur partagent). Puis dans
`static_call.rs` :

```rust
/// Le récepteur nu que le lowering intercepte avant toute résolution de
/// type utilisateur. Chaque variante a un module de lowering dédié.
enum IntrinsicReceiver { Shared, Weak, Async }

impl IntrinsicReceiver {
    /// `None` quand `name` n'est pas un récepteur intrinsèque : le
    /// lowering repart sur la table des types déclarés.
    fn from_name(name: &str) -> Option<Self> { /* match total sur les consts */ }
}
```

et `static_identifier_call` devient un `match` total sur
`IntrinsicReceiver::from_name(name)` — plus trois `if` séquentiels. Le
gate « l'utilisateur peut-il déclarer `class Shared` ? » devient une
décision explicite : soit `from_name` est consulté *après*
`ctx.naming.ids.lookup_type(name)` (l'utilisateur gagne), soit une
E0xxx nomme le conflit à la déclaration.

*(c) Lambda hoistée.* Le fait « cette `HirFunction` est le corps hoisté
d'une lambda » est une propriété du nœud, pas de son nom. `HirFunction`
porte déjà `kind: HirFunctionKind` — ajouter `HirFunctionKind::Lambda` (ou
un champ `origin: FunctionOrigin { UserDeclared, HoistedLambda,
SynthesizedDtor, StdlibNative, Monomorphised { template: FunctionId } }`,
voir C7) et le test de `lambda_args.rs:140` interroge ce champ.

**Garde.** Pour (a) : un sample `compile_fail` déclarant
`class C { fn __helper() : void {} }` appelé depuis une classe **et** un
sample `compile_pass` avec une méthode utilisateur nommée `__setup` que le
gate ne doit **pas** refuser une fois la visibilité portée par le champ.
Pour (b) : un sample déclarant `class Shared` en code utilisateur —
aujourd'hui il ne produit pas ce qu'on croit. Pour (c) : un test
`test_hoisted_lambda_carries_lambda_origin_not_name_prefix` qui renomme la
lambda hoistée et vérifie que la reconnaissance survit.

---

### C3 — `HirType::Unit` comme valeur de récupération silencieuse en mode stdlib — P0

**Symptôme.** Un nom de type non résolu dans une source stdlib devient
`HirType::Unit`, sans diagnostic. `Unit` est ensuite absorbé par
l'assignabilité **dans les deux directions** en contexte `CallArgument` et
`MatchArm`, et en source pour `VariableInit` et `Return`.

**Preuve.**

- Le site : `crates/2-sema/axle_sema/src/hir_builder/types/mod.rs:421-429`
  `resolve_unknown_named` — `if !self.is_stdlib_module { … E0014 … } else
  { HirType::Unit }`.
- L'absorption qui le rend invisible :
  `crates/2-sema/axle_sema/src/assignability/rules.rs:253` (VariableInit,
  source), `:256-257` (CallArgument / MatchArm, **les deux sens**),
  `:262` (Return, source).
- Le commentaire du site l'admet, `types/mod.rs:418-420` : « otherwise
  assignability would silently accept `let x : UnknownType = 42` via the
  Unit-absorbs-anything coercion » — la phrase décrit le danger et le
  laisse ouvert pour le mode stdlib.

**Pourquoi c'est un risque.** Une faute de frappe dans une signature
stdlib (`fn read(b : ByteBuffr) : i32`) résout `ByteBuffr` en `Unit`. Le
paramètre devient `void`. La signature Axle et le shim
`#[axle_native]` divergent. `axle_stdlib/build.rs` panique sur toute
divergence de mangling FFI — mais uniquement sur le **nom mangleé**, pas
sur l'arité effective d'un paramètre `Unit`. La classe de bug est : le
compilateur produit un appel dont l'ABI ne correspond pas au shim, et
personne ne l'apprend avant l'édition de liens (ou, pire, à l'exécution).

Ce n'est pas un cas théorique : la même mécanique est ce qui a rendu
nécessaire le garde-fou `stdlib_metadata()` qui panique sur un blob
invalide (§« tripwires transversales » de `CLAUDE.md`).

**Correction proposée.** Le mode stdlib n'a pas besoin d'un défaut
silencieux, il a besoin d'un **jeu de noms autorisés**. Les types
d'exception implicites que le commentaire cite (`IOException`, …) sont
énumérables : ils vivent déjà dans
`axle_hir::naming::CHECKED_EXCEPTION_NAMES` (utilisé à
`crates/2-sema/axle_sema/src/hir_checks/exception_check.rs:399`).

```rust
fn resolve_unknown_named(&mut self, name: &str) -> HirType {
    if self.is_stdlib_module && axle_hir::naming::is_implicit_stdlib_exception(name) {
        // Une source stdlib référence les racines d'exception avant que
        // leur déclaration soit visible ; le nom est dans la liste close
        // que `axle_hir::naming` publie, donc le repli est vérifié et non
        // deviné.
        return HirType::Unit;
    }
    self.errors.push(SemanticError::undefined_type(name, self.span));
    HirType::Error
}
```

Ce qui transforme un défaut ouvert en défaut **nommé et clos** : un
nouveau nom inconnu dans une source stdlib devient une erreur de build de
`axle_stdlib`, pas un `Unit` qui voyage.

**Garde.** Un test unitaire dans `hir_builder/types/tests.rs` :
`test_resolve_unknown_named_in_stdlib_mode_errors_outside_allowlist` —
construire un `LowerCtx` avec `is_stdlib_module = true`, résoudre un nom
absurde, assert `HirType::Error` + un `undefined_type` dans `ctx.errors`.
Aujourd'hui il retournerait `Unit` avec zéro erreur.

---

### C4 — Deux listes de génériques builtin tenues en phase par un diagnostic d'exécution — P1

**Symptôme.** `builtin_generic_wrapper(name, args)` décide *si* un nom est
un générique builtin ; `resolve_builtin_generic` décide *lequel*. Deux
tables. Leur désynchronisation est détectée à l'exécution par une
`SemanticError::builtin_generic_wrapper_desync`.

**Preuve.**
`crates/2-sema/axle_sema/src/hir_builder/types/mod.rs:361-362` (première
table, via `builtin_generic_wrapper` déclaré dans
`crates/2-sema/axle_sema/src/hir_builder/types/names.rs`) et `:384-411`
(seconde table : `TASK_TYPE_NAME`, `FUTURE_TYPE_NAME`, `SHARED_TYPE_NAME`,
`WEAK_TYPE_NAME`, puis `_ =>` desync à `:404-410`).

**Pourquoi c'est un risque.** C'est la forme exacte que l'audit codegen a
supprimée pour `drop_enum::field_drop` : deux classifications tenues en
phase par un garde qui ne s'exprime qu'*après* la divergence. Ici le garde
est meilleur (un diagnostic typé, pas un `debug_assert!` évaporé en
release) — donc **P1 et non P0** — mais la structure reste : ajouter un
cinquième wrapper builtin demande deux éditions, et l'oubli produit une
`HirType::Error` là où l'utilisateur a écrit un type parfaitement valide.

**Correction proposée.** Une table. Dans
`crates/2-sema/axle_sema/src/hir_builder/types/names.rs` :

```rust
/// Les quatre noms génériques que le compilateur abaisse lui-même en un
/// `HirType` dédié plutôt qu'en `User(TypeId)`. Une seule table : le
/// `from_name` et le `wrap` sont deux projections du même enum, donc
/// elles ne peuvent pas diverger.
pub(super) enum BuiltinGeneric { Task, Future, Shared, Weak }

impl BuiltinGeneric {
    pub(super) fn from_name(name: &str) -> Option<Self> { /* match total */ }
    /// Construit le `HirType` porteur autour de l'argument résolu.
    /// `Shared` / `Weak` pèlent la couche `HeapOwned` redondante qu'un nom
    /// de classe acquiert (les classes Axle sont des types référence).
    pub(super) fn wrap(self, inner: HirType) -> HirType { /* match total */ }
}
```

`resolve_named` devient :

```rust
if let Some(g) = BuiltinGeneric::from_name(name) {
    if let [inner] = generic_args {
        return g.wrap(self.resolve(inner));
    }
}
```

`SemanticError::builtin_generic_wrapper_desync` est retirée de
`error/msg/*` **et** son slot `ErrorCode` retiré de `error/code.rs` (ou
marqué retiré, selon la politique du catalogue) : le cas qu'elle décrivait
ne peut plus exister.

**Garde.** Le compilateur Rust lui-même : le `match` total sur
`BuiltinGeneric` casse la compilation à l'ajout d'une cinquième variante.
C'est ce que `.claude/roadmap/responsibility-audit.md` demande en §
Vérification (« rendre les `match` exhaustifs côté sema : le compilateur
devient le gardien »).

---

### C5 — Trois affirmations incompatibles sur l'alignement de `HirProgram::types` — P1

**Symptôme.** Trois endroits du dépôt affirment trois choses différentes
sur la même structure `types: Vec<(TypeId, HirTypeDef)>`.

**Preuve.**

| Fichier:ligne | Affirmation |
|---|---|
| `crates/0-base/axle_hir/src/program/mod.rs:640-643` | `push_type` mint `TypeId::new(self.types.len())` puis pousse — **l'index EST l'id, par construction** |
| `crates/0-base/axle_hir/src/program/queries.rs:88-94` | `type_def` fait `.get(id.0 as usize)` et `.expect("TypeId is always minted from this program's push_type")` — **s'appuie sur l'alignement** |
| `crates/2-sema/axle_sema/src/assignability/mod.rs:107-110` | « TypeId is the index into `types`, so a direct `[i].1` is O(1) » — **s'appuie sur l'alignement** |
| `crates/2-sema/axle_sema/src/pretty/mod.rs:138-141` | « the table is **not** guaranteed to be index-aligned (`types[n].0 == TypeId(n)` is not an enforced invariant) so direct indexing would be unsound » — **nie l'alignement** |

**Pourquoi c'est un risque.** Deux issues, les deux mauvaises.

- Si `pretty/mod.rs` a raison, alors `assignability::is_subclass_of` et
  `axle_hir::type_def` indexent à côté : un `is_subclass_of` qui lit la
  mauvaise `HirTypeDef` accepte ou refuse une affectation entre classes
  sans rapport — c'est un miscompile silencieux (le mauvais vtable, le
  mauvais layout de champs), pas un diagnostic.
- Si `pretty/mod.rs` a tort — ce que la lecture de `push_type` /
  `set_type` établit — alors `type_name` fait un **scan linéaire** sur
  chaque rendu de type dans chaque diagnostic, justifié par un commentaire
  faux. Le coût est O(N) par nom de type affiché, sur un chemin appelé en
  boucle par `pretty_with` pour un type composé.

La lecture du code tranche : `push_type` mint depuis `len()`, `set_type`
écrit à `id.0` en préservant l'id. **L'alignement tient.** Donc
`pretty/mod.rs:138-141` est une doc fausse (CONV-035) et un coût gratuit.

**Correction proposée.** Deux mouvements.

1. Faire de l'invariant une **propriété du type**, pas d'un commentaire.
   `HirProgram::types` devrait être un `Vec<HirTypeDef>` — le `TypeId` de
   chaque entrée est son index, le stocker à côté est une seconde source
   de vérité pour la même identité. La migration est mécanique
   (`types[i].1` → `types[i]`, `types.iter().map(|(id, d)| …)` →
   `.enumerate()`), mais elle touche hors de cette tranche : à porter au
   ledger `axle_hir`, pas ici.
2. Immédiatement, dans la tranche : `pretty::type_name` lit
   `types.get(id.0 as usize)` et le commentaire est réécrit pour citer
   `push_type` comme la raison de l'alignement. Signature inchangée.

```rust
/// Nom déclaré d'un type utilisateur. `None` si l'id n'adresse aucun slot.
///
/// L'index est l'id : `HirProgram::push_type` mint
/// `TypeId::new(types.len())` avant de pousser, et `set_type` écrit à
/// `id.0` en préservant l'id — c'est le même invariant sur lequel
/// `axle_hir::HirProgram::type_def` s'appuie.
pub fn type_name(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Option<&str> {
    let (_, def) = types.get(id.0 as usize)?;
    …
}
```

**Garde.** Un test dans `pretty/mod.rs` :
`test_type_name_reads_by_index_not_scan` — construire une table de trois
types dont le deuxième porte un nom unique, vérifier que
`type_name(&t, TypeId::new(1))` le retourne. Puis, dans `axle_hir`, un
`debug_assert` dans `push_type` (ou un test
`push_type_keeps_index_aligned_with_id`) qui **échoue** si quelqu'un
insère un jour une entrée hors de `push_type`.

---

### C6 — `numeric_rank` et `HirType::is_integer` : deux tables, aucun lien — P1

**Symptôme.** La règle de non-rétrécissement de `VariableInit` teste
d'abord `from.is_integer() && to.is_integer()` (une classification qui
vit dans `axle_hir`), puis compare deux `numeric_rank` (une table qui vit
dans `axle_sema`). Quand un type est entier mais n'a pas de rang, les deux
`unwrap_or` transforment le trou en **acceptation**.

**Preuve.**
`crates/2-sema/axle_sema/src/assignability/rules.rs:285-287` :

```rust
if from.is_integer() && to.is_integer() {
    return numeric_rank(from).unwrap_or(0) <= numeric_rank(to).unwrap_or(u8::MAX);
}
```

La table de rangs :
`crates/2-sema/axle_sema/src/assignability/mod.rs:217-227` — six entrées
(`I8`, `I16`, `I32`, `I64`, `F32`, `F64`), `_ => return None`.

**Pourquoi c'est un risque.** Le jour où `HirType` gagne un variant
entier — `U8`, `Usize`, un entier de largeur arbitraire — `is_integer()`
répondra `true` (c'est la classification naturelle à écrire) et
`numeric_rank` répondra `None`. Le calcul devient `0 <= 255` : **vrai**.
`let x : i8 = <valeur u64>` passe. C'est un rétrécissement silencieux à
l'initialisation, c'est-à-dire une troncature que le langage promet de
refuser (l'utilisateur doit écrire un `as`). Et le sens du défaut n'est
pas documenté : `unwrap_or(0)` / `unwrap_or(u8::MAX)` est
anti-conservateur des deux côtés à la fois, ce que `CLAUDE.md` interdit
explicitement (« Say which way "conservative" runs »).

**Correction proposée.** Supprimer les `unwrap_or` : quand un des deux
rangs manque, la question n'a pas de réponse, donc la réponse est *non*.

```rust
if from.is_integer() && to.is_integer() {
    // Deux rangs ou rien : un entier sans rang est un variant `HirType`
    // que la table de `numeric_rank` ne connaît pas encore. Refuser est
    // conservateur contre un rétrécissement silencieux à l'init (une
    // troncature que le langage exige d'écrire avec `as`) ; le prix est
    // un faux refus sur un type entier nouvellement ajouté, qui se voit
    // immédiatement.
    return match (numeric_rank(from), numeric_rank(to)) {
        (Some(a), Some(b)) => a <= b,
        _ => false,
    };
}
```

Mieux : déplacer `numeric_rank` dans `axle_hir` à côté de `is_integer` /
`is_float` / `is_numeric` (`crates/0-base/axle_hir/src/ty/classify.rs`,
déjà l'hôte des prédicats à match total et déjà dans l'allowlist du
watchdog pour cette raison), de sorte que les deux prédicats soient deux
projections du **même** match sur `HirType`. C'est la correction
structurelle ; le `match` ci-dessus est le filet en attendant.

**Garde.** Un test dans `assignability/mod.rs` :
`test_variable_init_rejects_integer_without_rank` — impossible à écrire
tant que tous les entiers ont un rang, donc la vraie garde est le
déplacement dans `classify.rs` où le compilateur force l'exhaustivité. En
attendant : `test_numeric_rank_covers_every_integer_hir_type`, un test qui
énumère `HirType` et assert que tout variant satisfaisant `is_integer()`
retourne `Some(_)`.

---

### C7 — La provenance d'une `HirFunction` n'est pas portée — P1

**Symptôme.** Le builder sait exactement d'où vient chaque `HirFunction`
qu'il pousse : déclarée par l'utilisateur, hoistée depuis une lambda,
synthétisée comme destructeur, synthétisée comme shim natif stdlib,
monomorphisée depuis un template, greffée depuis un défaut de trait. Ce
fait n'est écrit nulle part. Plusieurs consommateurs le redérivent — par
le nom (C2), par la présence d'un corps, par l'appartenance à une table
annexe.

**Preuve.** Les six sites de production, chacun connaissant sa propre
provenance :

| Provenance | Site de production |
|---|---|
| déclarée utilisateur | `crates/2-sema/axle_sema/src/hir_builder/function/mod.rs` (via `HirFunctionBuilder`) |
| lambda hoistée | `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda.rs` (`hoist_to_function`) |
| destructeur synthétisé | `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/mod.rs` |
| shim natif stdlib | `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/native_fn.rs`, `stdlib_class/free_function.rs` |
| monomorphisation | `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/method_clone.rs`, `instantiate/free_fn.rs` |
| défaut de trait greffé | `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default.rs`, `type_def/trait_default_value.rs`, `hir_builder/function/trait_methods.rs` |
| boîte de trait synthétisée | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/trait_box/synth.rs` |

Les redérivations : `lambda_args.rs:140` (par le préfixe du nom), et
— hors tranche, cité pour l'impact — `hir_checks::harness.rs:for_each_user_function`
qui filtre « `is_native` seulement » et dont le doc de
`.claude/docs/sema/README.md:63` précise que « stdlib carried bodies are
**NOT** skipped there; a check that must ignore them adds that guard
itself » : chaque check qui doit ignorer un corps stdlib porté réécrit son
propre test.

**Pourquoi c'est un risque.** Le motif « chaque check ajoute son propre
garde » est un générateur de divergence : deux checks qui répondent
différemment à « cette fonction est-elle du code utilisateur ? » émettent
des diagnostics sur des ensembles différents. Un diagnostic manquant sur
une fonction synthétisée est une fuite ou un double-free non signalé ; un
diagnostic *de trop* sur un corps stdlib porté est un faux positif qui
bloque la compilation d'un programme correct.

**Correction proposée.** Un champ, écrit une fois par site de production.
Dans `crates/0-base/axle_hir/src/program/function.rs` :

```rust
/// D'où vient le corps de cette fonction. Décidé au site qui la pousse
/// dans `HirProgram`, jamais redérivé du nom ni de la présence d'un corps.
///
/// Le champ répond à trois questions que les passes posent séparément
/// aujourd'hui : « est-ce du code que l'utilisateur a écrit ? » (diagnostics),
/// « est-ce un corps porté depuis la stdlib ? » (checks à relaxer), « est-ce
/// une copie d'un template ? » (déduplication, inline, rapport d'erreur).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FunctionOrigin {
    /// Écrite par l'utilisateur dans la source en cours de compilation.
    #[default]
    UserDeclared,
    /// Corps d'une lambda hoistée en fonction de premier ordre.
    HoistedLambda,
    /// Destructeur synthétisé pour une classe qui possède des ressources.
    SynthesizedDtor,
    /// Shim `native` miroir d'un symbole `#[axle_native]`.
    StdlibNativeShim,
    /// Corps porté depuis les métadonnées stdlib (template générique
    /// reconstruit), pas encore spécialisé.
    StdlibCarriedBody,
    /// Copie spécialisée d'un template pour un jeu d'arguments concrets.
    Monomorphised { template: FunctionId },
    /// Corps par défaut d'un trait greffé sur un implémenteur.
    GraftedTraitDefault { trait_ty: TypeId },
    /// Méthode de la classe boîte synthétisée pour une coercion
    /// valeur → trait.
    TraitBoxShim { boxed: TypeId },
}
```

Absorbé par `..Default::default()` (CONV-026), donc aucun littéral
`HirFunction` existant ne change ; les huit sites listés ci-dessus posent
leur variante explicitement.

Puis `hir_checks/harness.rs` gagne un second driver nommé :

```rust
/// Itère les fonctions dont le corps vient de la source utilisateur —
/// la question que chaque check pose aujourd'hui avec son propre garde.
pub(crate) fn for_each_authored_function(program: &HirProgram, f: impl FnMut(&HirFunction));
```

**Garde.** Un test `test_for_each_authored_function_skips_carried_stdlib_body`
sur un programme réel (`crate::tests::analyze_code` avec un `use std::…`),
pas sur du HIR construit à la main — le précédent `ctor_init` (`CLAUDE.md`)
dit exactement pourquoi. Plus un invariant dans
`crates/2-sema/axle_sema/tests/invariants.rs` :
`every_pushed_function_carries_a_non_default_origin_when_synthesised`.

---

### C8 — La classe pelée d'un `throw` est stampée puis re-pelée deux fois — P1

**Symptôme.** `hir_builder` pèle le type levé jusqu'à son `TypeId` de
classe et le stampe. `exception_check` re-pèle le même type, deux fois,
sans lire le stamp.

**Preuve.**

- Le stamp :
  `crates/2-sema/axle_sema/src/hir_builder/stmt/exceptions.rs:40`
  `let thrown_class = v.ty.peel_class_id();` puis `:44` (écrit sur le
  nœud).
- Re-peel n°1 :
  `crates/2-sema/axle_sema/src/hir_checks/exception_check.rs:284`
  `e.ty.peel_class_id()`.
- Re-peel n°2 :
  `crates/2-sema/axle_sema/src/hir_checks/exception_check.rs:353`
  (dans `thrown_chains`, appelé depuis `:274`).
- La cause structurelle : `check_throw` (`:270`) reçoit `e: &HirExpr`, pas
  le `HirThrowStmt` — l'appelant a jeté le porteur avant d'appeler.

**Pourquoi c'est un risque.** Trois peels du même fait, dont deux dans le
check qui décide de la couverture d'exception (E0005). Le peel est une
fonction pure (`HirType::peel_class_id`) donc ils ne divergent pas
*aujourd'hui* — mais la remarque de `.claude/roadmap/responsibility-audit.md`
§P2 (« nom d'exception stdlib : `stmt::exceptions` écrit déjà
`thrown_class` par le même peel ») indique que le même peel produit un
**second** fait qui, lui, n'est pas stampé. Chaque consommateur qui repart
du type brut est un consommateur qui devra un jour refaire un peel plus
riche, et le fera différemment.

Plus important : `thrown_chains` (`:350-364`) recalcule la chaîne
d'ancêtres **par site de throw**, alors que
`HirProgram::subclass_closure` porte exactement cette information — mais
elle est stampée par `hir_analyses::subclass_closure`, qui tourne **après**
les checks. Le check a besoin du fait ; le fait arrive trop tard.

**Correction proposée.** Deux mouvements, dans cet ordre.

1. Passer le porteur, pas le type. `check_throw(&mut self, t: &HirThrowStmt)`
   et lire `t.thrown_class` au lieu de `e.ty.peel_class_id()` à `:284`.
   Coût : une signature.
2. Sortir la chaîne d'ancêtres du check et en faire un fait partagé, sur
   le modèle déjà établi par `hir_shared/ownership_facts.rs` — un module
   qui existe précisément parce que « deux passes qui tournent trop loin
   l'une de l'autre pour partager un champ stampé doivent répondre à la
   même question identiquement » (`.claude/docs/sema/README.md:66`). Nouveau
   fichier `crates/2-sema/axle_sema/src/hir_shared/exception_facts.rs` :

```rust
/// Les chaînes d'ancêtres d'exception, construites une fois avant les
/// checks et lues par `exception_check` (couverture E0005), par la
/// classification checked/unchecked et par le rendu de diagnostic.
///
/// L'analyse `hir_analyses::subclass_closure` répond à la question
/// inverse (les descendants) et tourne après les checks ; les deux
/// dérivent du même graphe `base`, ce module est le côté ascendant
/// disponible tôt.
pub(crate) struct ExceptionFacts {
    ancestors: HashMap<TypeId, Vec<TypeId>>,
    names: HashMap<TypeId, Vec<String>>,
}

impl ExceptionFacts {
    /// Un seul parcours du graphe `base` de tout le programme, borné par
    /// `axle_common::limits::MAX_INHERITANCE_DEPTH` comme
    /// `assignability::is_subclass_of`.
    pub(crate) fn build(program: &HirProgram) -> Self;
    /// Ancêtres du plus dérivé au plus général, `self` inclus.
    pub(crate) fn ancestors(&self, class: TypeId) -> &[TypeId];
    /// Idem, en noms déclarés (niveaux nommés seulement).
    pub(crate) fn ancestor_names(&self, class: TypeId) -> &[String];
}
```

`thrown_chains` disparaît ; `exception_check` construit les faits une fois
en entrée de passe.

**Garde.** Un test `test_exception_facts_ancestors_match_thrown_chains`
qui, sur un programme réel avec une hiérarchie à trois niveaux, compare la
chaîne du nouveau module à celle que le check produisait. Puis un
invariant : `exception_coverage_reads_stamped_thrown_class` dans
`tests/invariants.rs` — vérifier qu'un `HirThrowStmt` dont `thrown_class`
est `None` mais dont le type pèle vers une classe est impossible (le stamp
et le peel ne peuvent pas être en désaccord).

---

### C9 — `is_assignable` publique mais interdite en production — P2

**Symptôme.** `pub fn is_assignable` est exportée depuis un module de
production, et sa propre doc dit de ne pas l'utiliser en production.

**Preuve.** `crates/2-sema/axle_sema/src/assignability/mod.rs:177-186` :
« Production sema **must** call `LowerCtx::is_assignable_in` instead ». Le
grep confirme : les 30 appels de `is_assignable(` dans la crate sont
**tous** dans des `#[cfg(test)] mod` (`assignability/mod.rs:317…572`).
Zéro appelant de production.

**Pourquoi c'est un risque.** Une API publique dont le contrat est « ne
m'appelez pas » est un piège à la première contribution. Le mode dégradé
qu'elle applique — `User(a) ↔ User(b)` accepté seulement si `a == b` —
produit un **faux diagnostic** (rejet d'une affectation légale de
sous-classe vers base), pas un crash : le genre d'erreur qu'on ne voit
qu'après qu'un utilisateur l'a signalée.

**Correction proposée.** La rendre `pub(crate)` et l'annoter
`#[cfg(test)]`, ou — si un consommateur externe (LSP) en dépend, ce qui
n'est pas le cas dans l'arbre — la renommer
`is_assignable_without_hierarchy` pour que le nom porte la restriction.
La forme minimale :

```rust
/// Variante sans hiérarchie de classes : `User(a) ↔ User(b)` n'accepte
/// que l'identité. Réservée aux fixtures de test qui n'ont aucune classe
/// en portée — la production passe par `LowerCtx::is_assignable_in`, qui
/// branche le marcheur de hiérarchie.
#[cfg(test)]
pub(crate) fn is_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool
```

**Garde.** Le compilateur : hors test, le symbole n'existe plus. Aucun
watchdog nécessaire.

---

### C10 — `AssignContext::MatchArm` porte trois situations de langage — P2

**Symptôme.** Un variant d'énumération nommé d'après une seule situation
en couvre trois, par coïncidence historique de règles.

**Preuve.**
`crates/2-sema/axle_sema/src/assignability/mod.rs:164-170` : le doc du
variant nomme lui-même les trois helpers fusionnés
(`match_expr::arm_types_compatible`, `collections::elems_compatible`,
`cmp_binary::cmp_compatible`) et justifie : « these three helpers shared
the same rules ». `mod.rs:133-136` généralise : « Reuse of a variant
across call sites is intentional when those sites had the same rule set ».

**Pourquoi c'est un risque.** La justification est « ils avaient les mêmes
règles », au passé. Le jour où l'unification d'éléments de tableau doit
diverger de l'unification de bras de `match` — par exemple pour interdire
un mélange numérique dans un littéral de tableau, dont la largeur
d'élément gouverne le pas du GEP — le changement modifie *aussi* la
comparaison `==` et les bras de `match`, silencieusement. Le nom du
variant ne dit pas qu'il porte trois contrats.

**Correction proposée.** Trois variants qui délèguent, plutôt qu'un
variant qui les confond :

```rust
pub enum AssignContext {
    VariableInit,
    CallArgument,
    Return,
    TernaryBranch,
    /// Unification des corps de bras d'un `match`.
    MatchArm,
    /// Unification des éléments d'un littéral de collection. La largeur
    /// d'élément gouverne le pas du GEP, donc c'est la situation la plus
    /// susceptible de devoir se resserrer.
    CollectionElement,
    /// Opérandes d'une comparaison d'égalité ou d'ordre.
    ComparisonOperand,
}
```

et, dans `rules.rs`, les trois nouveaux variants apparaissent partout où
`MatchArm` apparaît aujourd'hui (`:216-219`, `:256-257`) — un `match`
total, aucun changement de comportement, mais la prochaine divergence
devient une édition locale et visible.

**Garde.** Un test paramétré
`test_is_assignable_collection_element_matches_match_arm_today` qui
affirme l'égalité des verdicts sur un tableau de paires de types : il
documente que la fusion actuelle est intentionnelle, et il devra être
retiré explicitement le jour où l'une des trois situations diverge.

---

### C11 — Le contrat `ast-to-hir` promet des spans que la tranche ne tient pas — P1

**Symptôme.** `.claude/docs/sema/lowering/ast-to-hir-contract.md:11`
énumère les formes non abaissables et affirme qu'elles sont « caught by
the `unsupported_features` check … **before codegen** ». L'inventaire réel
de `hir_checks/unsupported_features.rs` (164 lignes de production) ne
couvre pas les motifs (C1).

**Preuve.** Grep sur
`crates/2-sema/axle_sema/src/hir_checks/unsupported_features.rs` : zéro
occurrence de `Pattern`, zéro de `Match`. Le fichier liste
`HirExprKind::Lambda` / `AsyncBlock`, `HirStmtKind::TryResources`,
`NestedItemRef::Type`, les cibles `spawn` non planifiables — pas les arms.

**Pourquoi c'est un risque.** C'est la doc qui sert de contrat entre sema
et codegen. Un agent (ou un contributeur) qui la lit conclut que tout ce
qui atteint codegen est abaissable, et écrit un lowerer codegen sans
chemin d'échec. Le compteur de `check_unsupported_in_codegen.sh` est le
seul témoin restant, et il compte les sites — pas les formes qui les
atteignent.

**Correction proposée.** Une fois C1 appliqué, mettre à jour
`ast-to-hir-contract.md:11` pour nommer explicitement
`HirPattern::Unsupported` dans la liste des formes rejetées avec span, et
citer le nouveau code E07xx. Tant que C1 n'est pas fait, la doc doit dire
la vérité actuelle : « les formes de motif non abaissables atteignent
codegen et y échouent sans span — voir le constat C1 du ledger ». Une doc
qui ment est pire qu'une doc absente (CONV-035).

**Garde.** `@coherence` sur la paire (doc, `unsupported_features.rs`) à
chaque édition de l'un des deux.

---

### C12 — Une layout de champs absente devient une layout tronquée, sans diagnostic — P0

**Symptôme.** L'ordre des champs d'une classe **est** l'offset GEP que
codegen émet. Deux composeurs de layout — le pré-passe et le lowerer
canonique — traitent « la layout de la base est introuvable » comme
« la base n'a pas de champs ». Le résultat est une classe dérivée dont les
champs propres occupent les slots de la base.

**Preuve.**

- `crates/2-sema/axle_sema/src/hir_builder/passes/field_layouts.rs:95-97` :
  ```rust
  let base_layout = base_id
      .and_then(|bid| ctx.naming.sigs.field_layouts.get(&bid).cloned())
      .unwrap_or_default();
  ```
- Le lowerer canonique fait la même chose :
  `crates/2-sema/axle_sema/src/hir_builder/type_def/class.rs:141-146` —
  `let Some(base_layout) = … else { return (own_fields, own_layout); };`
  puis `if base_layout.is_empty() { return (own_fields, own_layout); }`.
- L'index est bien la position : `FieldLayoutEntry`
  (`crates/2-sema/axle_sema/src/hir_builder/ctx/lower_ctx.rs`, via
  `hir_builder::ctx`) ne porte pas de champ `index` ; c'est
  `layout::prepend_base_layout`
  (`crates/2-sema/axle_sema/src/hir_builder/type_def/layout.rs:27-41`)
  qui construit l'ordre, base d'abord.
- Les deux gardes muettes qui produisent l'absence :
  `field_layouts.rs:66` (`if depth > MAX_INHERITANCE_DEPTH || !done.insert(id) { return; }`)
  et le cas où `classes.get(&bid)` est `None` — une base stdlib dont la
  synthèse n'a pas eu lieu (`field_layouts.rs:77-81`, dont le commentaire
  `:74-76` *suppose* que `stdlib_class::synthesize` a déjà écrit la
  layout).

**Pourquoi c'est un risque.** C'est la pire classe de bug du dépôt telle
que `ARCHITECTURE.md` la nomme : « IR corruption with no diagnostic ». La
`HirTypeDef::Class { fields }` produite devient le type de struct LLVM ;
un `Sub*` remonté en `Base*` puis lu sur un champ hérité lit hors des
bornes de l'objet. Aucun diagnostic, aucun `debug_assert`, aucune trace.

Le sens du défaut n'est pas dit. `unwrap_or_default()` est conservateur
*contre un panic* et anti-conservateur *contre une layout fausse* —
exactement la dualité que `CLAUDE.md` exige de nommer (« Say which way
"conservative" runs »).

**Reachabilité honnête.** Deux chemins.

1. **Chaîne > `MAX_INHERITANCE_DEPTH` (64).** `ensure_layout` abandonne à
   `:66` sans écrire ni signaler. Improbable en code écrit à la main,
   atteignable en code généré.
2. **Base stdlib non synthétisée.** Le chemin réel. Le commentaire
   `:74-76` est une hypothèse, pas une garantie : si un jour un ordre de
   synthèse change, ou si une base est atteinte par un chemin que
   `stdlib_class::synthesize` ne couvre pas, la layout manque et personne
   ne l'apprend.

Le cas *cyclique* (`!done.insert(id)`) est couvert en pratique : `check_inheritance`
émet E0032 et la compilation échoue avant codegen — mais seulement si le
cycle est plus court que 64 (voir C13).

**Correction proposée.** Un layout composé sans sa base est un échec, pas
un défaut. Les deux sites deviennent explicites, et le fait « je n'ai pas
pu composer » est nommé.

Dans `crates/2-sema/axle_sema/src/hir_builder/passes/field_layouts.rs` :

```rust
// Une base déclarée mais dont la layout manque signifie que la chaîne
// n'a pas pu être aplatie — la profondeur a été atteinte, ou la base est
// une classe stdlib jamais synthétisée. Composer sans elle décalerait
// chaque champ propre d'exactement le nombre de champs hérités, ce que
// codegen transcrirait en offsets GEP faux. Refuser bruyamment.
let base_layout = match base_id {
    Some(bid) => match ctx.naming.sigs.field_layouts.get(&bid) {
        Some(l) => l.clone(),
        None => {
            ctx.err(SemanticError::base_layout_unavailable(
                &decl.name, decl.span,
            ));
            return;
        }
    },
    None => Vec::new(),
};
```

Symétriquement dans `type_def/class.rs:141` : le `else` retourne
aujourd'hui la layout propre ; il doit émettre le même diagnostic. Le cas
`base_layout.is_empty()` (`:144`) reste légitime — une base sans champ —
et doit être distingué du cas « absente » par le `match`, pas confondu
avec lui.

Un nouveau code `E0xxx` dans `crates/2-sema/axle_sema/src/error/code.rs`
+ sa factory dans `error/msg/oop.rs`, avec le hint : « déclarez la classe
de base avant, ou réduisez la profondeur de la hiérarchie ».

**Garde.** Deux tests unitaires dans un nouveau
`hir_builder/passes/field_layouts.rs` `mod tests` (le fichier n'en a
aucun — voir C19) :

- `test_preregister_field_layouts_missing_base_layout_emits_diagnostic` —
  enregistrer une classe dérivée dont la base a un `TypeId` connu mais
  aucune entrée `field_layouts` ; assert le nouveau diagnostic. Échoue
  aujourd'hui (zéro erreur, layout tronquée).
- `test_preregister_field_layouts_own_field_index_follows_base_length` —
  base à 2 champs, dérivée à 1 champ ; assert que la layout de la dérivée
  a 3 entrées et que le champ propre est en position 2.

Plus un invariant dans `crates/2-sema/axle_sema/tests/invariants.rs` :
`every_derived_class_layout_starts_with_its_base_layout` — parcourir
`program.types`, et pour chaque `Class { base: Some(b), fields }` vérifier
que `fields` commence par les champs de `b` non masqués. C'est la propriété
que le bug viole, exprimée sans référence au mécanisme.

---

### C13 — Quatre gardes `MAX_INHERITANCE_DEPTH` qui perdent un diagnostic — P1

**Symptôme.** La profondeur d'héritage est bornée à quatre endroits. Aux
quatre, le dépassement retourne la valeur qui signifie « tout va bien »,
sans rien signaler.

**Preuve.**

| Site | Retour au dépassement | Ce que le retour signifie en aval |
|---|---|---|
| `crates/2-sema/axle_sema/src/hir_builder/passes/field_layouts.rs:66` | `return` (rien écrit) | « pas de layout » → C12 |
| `crates/2-sema/axle_sema/src/hir_builder/passes/inheritance_check.rs:148-150` (`chain_revisits_self`) | `None` | « la chaîne est acyclique » → **E0032 jamais émis** |
| `crates/2-sema/axle_sema/src/hir_builder/passes/inheritance_check.rs:173-175` (`chain_reaches`) | `false` | « cette classe n'étend pas `Exception` » → un `throw` sur elle devient E0001 à tort, ou pire, passe |
| `crates/2-sema/axle_sema/src/hir_builder/stmt/misc.rs:176-178` (`resolve_super_target`) | `None` | « pas de constructeur de base » → `super_arg_check` **jamais appelé** (`misc.rs:87`), donc `super(1,2,3)` sur un ctor à zéro argument compile |
| `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/mod.rs:150-160` (`nearest_dtor_base`) | `None` | « pas de destructeur de base à chaîner » → **fuite mémoire silencieuse** |

**Pourquoi c'est un risque.** Une borne de récursion est un aveu : « je
refuse de continuer ». Le refus doit être visible. Ici il est déguisé en
réponse, et chacune des cinq réponses est celle qui **désactive** une
vérification ou un nettoyage. Cinq portes qui s'ouvrent au même seuil.

**Correction proposée.** Un type de retour qui distingue les deux.

```rust
/// Le verdict d'une marche de la chaîne d'héritage bornée par
/// `axle_common::limits::MAX_INHERITANCE_DEPTH`.
///
/// `Exhausted` n'est pas `No` : la question n'a pas reçu de réponse, et
/// tout appelant qui les confond désactive silencieusement son propre
/// contrôle.
pub(crate) enum ChainVerdict<T> {
    /// La marche s'est terminée avec ce résultat.
    Settled(T),
    /// La borne de profondeur a été atteinte — aucun verdict.
    Exhausted,
}
```

Chacun des cinq sites retourne `ChainVerdict`, et chacun des cinq
appelants traite `Exhausted` par un diagnostic
`SemanticError::inheritance_depth_exceeded(&class_name, span)` — un seul
code E0xxx pour les cinq, le message nommant l'opération abandonnée.

Ce constat se combine avec C4 de l'audit racine (§1.5 « marche de la
chaîne d'héritage bornée » — cinq copies) : la bonne correction est
**d'abord** unifier les cinq marches derrière un itérateur, **puis** de
mettre le verdict dessus. Le fichier hôte proposé :
`crates/2-sema/axle_sema/src/hir_builder/util/base_chain.rs` (nouveau).

```rust
/// Itère la chaîne de bases HIR de `start`, bornée par
/// `axle_common::limits::MAX_INHERITANCE_DEPTH`. Le dernier élément
/// produit est `Exhausted` quand la borne a coupé la marche — un
/// consommateur qui ignore ce cas désactive son propre contrôle.
pub(crate) fn hir_base_chain(
    types: &[(TypeId, HirTypeDef)],
    start: TypeId,
) -> impl Iterator<Item = ChainVerdict<TypeId>> + '_;
```

**Garde.** Un sample `compile_fail` avec une chaîne de 65 classes,
attendant le nouveau `inheritance_depth_exceeded`. Aujourd'hui il compile
en vert avec des layouts tronquées. Et un test
`test_nearest_dtor_base_depth_cap_reports_exhausted_not_none`.

---

### C14 — Les surcharges partagent un slot de signature pré-enregistré — P0

**Symptôme.** La pré-passe qui enregistre les signatures provisoires
résout chaque méthode par une clé `class::method` dans une table
last-write-wins. Toutes les surcharges d'un même nom écrivent donc sur
**le même slot** : la dernière gagne, et les placeholders des autres
gardent `params: vec![]`.

**Preuve.**

- La résolution par clé :
  `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_signatures.rs:170-200`
  (`record_method`, via `naming::qualify(class, method)`).
- Le caractère last-write-wins est **documenté** au site de mint :
  `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs:169-174`
  — « the IdTable maps `class::method` to one fid (last write wins) ».
- La table qui résout correctement existe et n'est pas utilisée ici :
  `crates/2-sema/axle_sema/src/hir_builder/tables.rs:362`
  `class_method_decl_fids` — et la passe 3 s'en sert
  (`crates/2-sema/axle_sema/src/hir_builder/passes/lower_decls.rs:222`).
- Le trou d'`Option` avalée du même fichier :
  `preregister_signatures.rs:64-66` — `let Some(fid) = … else { return; };`
  sans `pre_pass_missing`, contrairement au frère `:96-99` qui, lui,
  diagnostique.

**Pourquoi c'est un risque.** Le programme qui l'exhibe :

```axle
class Box {
    fn take(self, x : i64) : i64 { return x + 1; }
    fn take(self, s : string) : i64 { return 99; }
}
fn early(b : Box) : i64 { return b.take(41); }
```

`early` est vérifié contre la signature provisoire du **dernier** `take`
(celui à `string`). Un appel légal est refusé, ou — selon l'ordre de
déclaration — un appel illégal passe la vérification d'arité/type de la
passe 2 et n'est rattrapé qu'en passe 3, avec un span différent.

Le bug ne se manifeste que sur une **référence avant** : c'est pourquoi
les tests existants de `lower_decls.rs:400-409` (qui déclarent puis
appellent) ne le voient pas. Un test qui passe pour la mauvaise raison.

**Correction proposée.** `record_method` résout par la même table que la
passe 3.

```rust
/// Enregistre la signature provisoire de CHAQUE surcharge déclarée sous
/// `method` dans `class`. La résolution passe par
/// `class_method_decl_fids` — la table qui garde un `FunctionId` par
/// déclaration — et non par l'`IdTable`, dont la clé `class::method` ne
/// distingue pas les surcharges (last-write-wins, documenté au site de
/// mint dans `preregister_ids`).
fn record_method(
    ctx: &mut LowerCtx,
    class: &str,
    decls: &[&axle_ast::declaration::FunctionDecl],
    span: Span,
)
```

et le `let … else { return; }` de `:64-66` devient un
`pre_pass_missing`, aligné sur son frère `:96-99`.

**Garde.** Le programme ci-dessus, en `compile_pass` sous
`tests/samples/compile_pass/method_overload_forward_reference.axle` — il
échoue aujourd'hui. Plus un test unitaire
`test_record_method_overloads_each_get_their_own_placeholder_signature`
dans `preregister_signatures.rs` (fichier sans aucun test, voir C19).

---

### C15 — Le domaine d'intervalles du kernel est réécrit à la main dans `bounds/` — P1

**Symptôme.** `axle_sema_kernel::interval` fournit un treillis
d'intervalles complet en `i128`, avec ses dix-neuf transferts monotones.
`hir_builder/bounds/` en réécrit une version dégradée en `i64`, dont
chaque opération doit gérer le débordement à la main.

**Preuve.**

| Réécriture | Site | Équivalent kernel |
|---|---|---|
| `struct IntRange { lo, hi: Option<i64> }` + `exact` / `from_range` / `unknown` | `crates/2-sema/axle_sema/src/hir_builder/bounds/scope.rs:53-79` | `Interval` (`crates/2-sema/axle_sema_kernel/src/interval/mod.rs:29-69`) |
| `constrain_hi` / `constrain_lo` | `bounds/scope.rs:133-160` | `Interval::meet` (`interval/mod.rs:143`) |
| `apply_cmp` (6 branches) | `bounds/propagate.rs:129-162` | `narrow_lt` / `narrow_le` / `narrow_gt` / `narrow_ge` / `narrow_eq` / `narrow_ne` (`interval/transfers.rs:34,46,56,68,77,87`) — **les six exactement** |
| `apply_arith` | `bounds/infer.rs:70-130` | `add` / `sub` / `mul` / `div` / `rem_by` (`transfers.rs:108,114,135,239,199`) |
| `apply_bit` | `bounds/infer.rs:146-222` | `and_mask` / `bitor_mask` / `bitxor` / `shl_const` / `shr` (`transfers.rs:151,277,297,216,265`) |
| négation d'intervalle | `bounds/infer.rs:26-45` | `Interval::neg` (`transfers.rs:126`) |
| test « tient dans un index » | `bounds/mod.rs:152-160` | `Interval::fits_index` (`interval/mod.rs:111`) |

La gymnastique `checked_add` / `checked_sub` / `checked_neg` de
`bounds/infer.rs` (`:36-37`, `:78-79`, `:87-90`, `:99-103`, `:114`,
`:190-196`, `:211-214`) existe **uniquement parce que le maison travaille
en `i64`** ; le kernel travaille en `i128` avec `NEG_INF` / `POS_INF`
(`interval/mod.rs:20-22`) et n'a pas ce problème.

**Pourquoi c'est un risque.** Deux domaines d'intervalles dans la même
crate, avec des arithmétiques différentes, produisent des verdicts
différents sur les mêmes bornes. Le précédent est nommé dans
`.claude/roadmap/responsibility-audit.md` §P4 : « Un seul prouveur de
non-négativité. Trois aujourd'hui … Arithmétiques différentes, aucun ne
lit l'autre. » Le domaine de `bounds/` en est un **quatrième**, cette
fois côté lowering, et il est le seul à tourner *avant* les checks.

Concrètement, `bounds/infer.rs` abandonne (`unknown()`) là où le kernel
conclut, parce que `checked_add` déborde en `i64` sur une borne proche de
`i64::MAX` — ce qui a exactement le goût du comportement que la migration
de `const_trip_count` en `i128` a déjà corrigé (§FAIT du ledger racine :
« `0..=i64::MAX` est maintenant *profitable* »).

**Correction proposée.** `IntRange` devient un alias de
`axle_sema_kernel::interval::Interval`, et les quatre fonctions de
transfert deviennent des appels.

```rust
// bounds/scope.rs
pub(crate) use axle_sema_kernel::interval::Interval as IntRange;
```

`apply_cmp` (`propagate.rs:129-162`) devient un `match` total sur `CmpOp`
qui appelle le `narrow_*` correspondant. `apply_arith` et `apply_bit`
deviennent des `match` totaux sur `ArithOp` / `BitOp`. Les sept
`checked_*` disparaissent avec le `i64`.

Puis, une fois `IntRange` unifié, la question posée en §P4 du ledger
racine (« un seul prouveur de non-négativité ») se pose à cinq et non à
quatre — et la réponse devient mécanique.

**Garde.** Les 61 tests existants de `bounds/` sont la garde : ils doivent
rester verts à la migration, **sauf** ceux qui encodent une limitation du
`i64` (un test qui affirme `unknown()` sur une borne proche de
`i64::MAX`). Chacun de ceux-là doit être mis à jour avec sa justification
écrite, exactement comme l'a été le test de `const_trip_count`.

---

### C16 — La terminaison d'un bloc est calculée au lowering, jetée, puis redérivée quatorze fois — P1

**Symptôme.** Le lowerer de bloc calcule si le bloc se termine (`return`,
`throw`, `break`, `continue`), s'en sert pour émettre E0021, puis détruit
le booléen. `HirBlock` ne porte aucun champ de sortie. Quatorze sites de
production redérivent le même fait en re-marchant le bloc.

**Preuve.**

- Le calcul : `crates/2-sema/axle_sema/src/hir_builder/stmt/block.rs:61-77`
  (`lower_stmts_with_dead_code_check`, booléen `terminated` aux `:66,73,76`),
  et `:83-91` (`is_ast_terminator`). Le booléen meurt à `:42`.
- Le porteur qui ne porte pas : `crates/0-base/axle_hir/src/stmt/mod.rs:162-168`
  (`HirBlock` — `statements`, `result`, rien d'autre).
- Les redérivations, via `axle_hir::control_flow::block_terminates` /
  `arm_leaves_join` :
  - `crates/2-sema/axle_sema/src/hir_builder/stmt/if_stmt.rs:58` — redérive
    vingt lignes après que `block.rs` l'a calculé
  - `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/catch_expr.rs:187`,
    plus une **réimplémentation locale** à `:197`
    (`fn block_terminates(hb: &HirBlock) -> bool` privé, alors que la
    fonction partagée existe et est utilisée par six autres passes)
  - `crates/2-sema/axle_sema/src/hir_checks/ctor_field_init.rs:71,202,204,266,271`
  - `crates/2-sema/axle_sema/src/hir_checks/flow/definite_assignment/mod.rs:157,163,252,259`
  - `crates/2-sema/axle_sema/src/hir_checks/flow/reachable_return.rs:25`
  - `crates/2-sema/axle_sema/src/hir_passes/self_tail_call/mod.rs:168`
    (hors tranche, cité pour l'impact)

**Pourquoi c'est un risque.** C'est le motif 3 de l'audit racine (« le HIR
perd ce qu'il sait ») dans sa forme la plus pure : le fait est calculé au
seul endroit qui a l'AST sous les yeux, puis quatorze consommateurs le
recalculent sur le HIR. La réimplémentation locale de `catch_expr.rs:197`
est la preuve que la duplication se propage : un quinzième consommateur a
déjà préféré réécrire plutôt que d'importer.

**Correction proposée.** Un champ sur `HirBlock`, dans
`crates/0-base/axle_hir/src/stmt/mod.rs` :

```rust
/// Comment le contrôle quitte ce bloc — décidé une fois au lowering, là
/// où l'AST est encore sous les yeux, et lu par chaque check / transform
/// qui re-marche le bloc aujourd'hui.
pub exit: HirBlockExit,

/// Les trois façons dont un bloc rend la main. Match total : ajouter une
/// forme de sortie casse chaque consommateur au lieu de le laisser dans
/// un `_ =>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HirBlockExit {
    /// Tombe dans le point de jonction englobant.
    #[default]
    FallsThrough,
    /// Quitte la fonction sur tous les chemins (`return`, `throw`, un
    /// appel divergent).
    LeavesFunction,
    /// Quitte la boucle englobante sur tous les chemins (`break`,
    /// `continue`).
    LeavesLoop,
}
```

Site d'écriture : `stmt/block.rs:44-47`, où le booléen existe déjà.
`axle_hir::control_flow::block_terminates` devient une projection
(`matches!(b.exit, LeavesFunction | LeavesLoop)`) — donc les quatorze
appelants n'ont rien à changer, et le fait cesse d'être recalculé.

**Garde.** Un test qui compare l'ancien et le nouveau, sur un programme
réel (pas du HIR à la main) :
`test_hir_block_exit_agrees_with_control_flow_block_terminates` — analyser
un corpus de formes (`return` nu, `throw`, `break` en boucle, `if`
terminant dans les deux branches, bloc vide) et assert l'égalité des deux
verdicts pour chaque bloc du programme. Le jour où ils divergent, le champ
est faux.

---

### C17 — La déclaration d'un binding est copiée-collée sur vingt-deux sites, avec des ordres divergents — P1

**Symptôme.** La séquence « mint un `LocalId` → construire le `Symbol` →
`scope.declare` → `push_local` » n'a aucun helper. Elle est réécrite
partout, et l'ordre des deux dernières étapes **varie d'un site à
l'autre**. Un site l'oublie complètement.

**Preuve.** Les sept sites de la moitié statements/fonctions :

| Site | Particularité |
|---|---|
| `crates/2-sema/axle_sema/src/hir_builder/stmt/var_decl.rs:120-138` | `declare` puis `current_locals.push(HirLocal { static_buf_count, .. })` |
| `crates/2-sema/axle_sema/src/hir_builder/stmt/exceptions.rs:168-184` | `push_local` **puis** `declare` |
| `crates/2-sema/axle_sema/src/hir_builder/stmt/exceptions.rs:206-219` | `declare` **puis** `push_local` — l'inverse du site précédent, dans le même fichier |
| `crates/2-sema/axle_sema/src/hir_builder/stmt/loops.rs:311-322` | `declare` **sans aucun `push_local`** |
| `crates/2-sema/axle_sema/src/hir_builder/function/builder.rs:268-288` | receveur par valeur |
| `crates/2-sema/axle_sema/src/hir_builder/function/builder.rs:290-316` | receveur pointeur |
| `crates/2-sema/axle_sema/src/hir_builder/function/lower_param.rs:20-59` | `declare` conditionnel sur doublon |

Et les quinze sites de la moitié expressions :
`expr/access_grp/access.rs:427`, `expr/access_grp/lvalue.rs:312,328,368,438,482,517`,
`expr/access_grp/pointer_ops.rs:202`, `expr/assignment/mod.rs:435`,
`expr/coerce/type_ops.rs:665,738`, `expr/ctrl/catch_expr.rs:68,97,99`,
`expr/ctrl/lambda.rs:313,460`, `expr/ctrl/match_expr/mod.rs:541,600`,
`expr/ctrl/match_expr/pattern_lower.rs:122,130,458`,
`expr/dispatch/calls/safe_nav.rs:60,61` — tous sous
`crates/2-sema/axle_sema/src/hir_builder/`.

**La conséquence directe** : `stmt/loops.rs:311-322`
(`declare_iter_binding`) ne crée **aucun `HirLocal`**. La variable
d'induction d'un `for-of` existe dans le `ScopeEnv` et dans le compteur
`next_local_id`, et nulle part ailleurs — son nom, son type et son span
sont perdus. C'est la cause racine de la mémoire
`for_of_induction_localid_holes` (« `f.locals` a des trous ;
`max(locals)+1` alias un induction vivant — a causé un miscompile
silencieux ») : le trou dans `f.locals` **est** ce `push_local` absent.
Le contournement vit toujours à
`crates/2-sema/axle_sema/src/hir_builder/function/builder.rs:421-423`,
dont le commentaire admet « it knows the `for-of` induction ids, which
never enter `locals` ».

**Pourquoi c'est un risque.** Le miscompile a déjà eu lieu une fois et a
été contourné, pas corrigé. Le contournement est un commentaire plus un
compteur séparé — deux choses qu'un refactor peut désaligner. Tant que la
séquence est copiée-collée, l'oubli reste inexprimé et donc réinventable.

**Correction proposée.** Un helper sur `LowerCtx`, à côté de `push_local`
(`crates/2-sema/axle_sema/src/hir_builder/ctx/lower_ctx.rs:377`) :

```rust
/// Mint un `LocalId`, l'enregistre dans la frame de scope courante et
/// pousse son `HirLocal` sur `current_locals` — les trois étapes que
/// chaque site de binding réécrit. Un binding qui n'entre pas dans
/// `current_locals` devient inexprimable : c'est le trou qui a produit
/// des ids d'induction absents de `f.locals`.
pub(crate) fn declare_local(
    &mut self,
    name: &str,
    ty: HirType,
    mutability: axle_ast::Mutability,
    origin: axle_hir::LocalOrigin,
    span: Span,
) -> LocalId;

/// Idem, quand l'appelant doit poser un champ non-défaut sur le
/// `HirLocal` (`static_buf_count`).
pub(crate) fn declare_local_with(
    &mut self,
    name: &str,
    ty: HirType,
    mutability: axle_ast::Mutability,
    origin: axle_hir::LocalOrigin,
    span: Span,
    tweak: impl FnOnce(&mut HirLocal),
) -> LocalId;
```

Le paramètre `origin` est le champ de C18 — les deux corrections se font
ensemble, parce que le seul moment où la provenance est connue est
précisément le site qui mint.

**Garde.** Le test que la mémoire réclame depuis le miscompile :
`test_for_of_induction_local_appears_in_function_locals` — analyser
`for (i of 0..3) { … }` et assert que `f.locals` contient un `HirLocal`
dont le `LocalId` est celui du motif d'induction. Échoue aujourd'hui.
Plus un invariant `no_local_id_referenced_by_hir_is_absent_from_locals`
dans `tests/invariants.rs`, qui ferme la classe entière.

---

### C18 — La provenance d'un `HirLocal` est encodée dans son nom — P1

**Symptôme.** Chaque site de binding sait pourquoi il crée le local
(`let` utilisateur, induction, liaison de `catch`, ressource de
`try(...)`, liaison de motif, temporaire de compilation). Aucun ne
l'écrit. Cinq consommateurs le redérivent en reniflant un préfixe de nom.

**Preuve.**

| Redérivation par le nom | Site | Préfixe interrogé |
|---|---|---|
| lambda hoistée | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/lambda_args.rs:140` | `__lambda_` |
| méthode privée | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:316` | `__` |
| état de coroutine | `crates/2-sema/axle_sema/src/hir_passes/async_lowering/mod.rs:647,790` | `__pend` |
| temporaire d'await | `crates/2-sema/axle_sema/src/hir_passes/async_lowering/mod.rs:897` | `__aw` |
| temporaire de `catch` | `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/catch_expr.rs:45` | `const CATCH_TMP_NAME: &str = "__catch_tmp"` |

Les trois derniers sont hors tranche ; ils sont cités parce que le champ
proposé les ferme aussi.

**Pourquoi c'est un risque.** Un nom est une donnée utilisateur. Un
utilisateur qui écrit `let __pending = 1;` dans une `async fn` entre en
collision avec le préfixe que la lowering async interroge. Aucune garde
n'empêche cette collision : les préfixes ne sont pas réservés à la
déclaration (le check de nom réservé, `expr/leaves/identifier.rs:283`, ne
couvre pas ces cinq préfixes).

**Correction proposée.** Un champ sur `HirLocal`, dans
`crates/0-base/axle_hir/src/program/binding.rs` :

```rust
/// Pourquoi ce binding existe. Décidé par le site de lowering qui le
/// mint ; aucun consommateur ne le redérive du nom.
pub origin: LocalOrigin,

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LocalOrigin {
    /// `let` / `const` écrit par l'utilisateur.
    #[default]
    UserBinding,
    /// Variable d'induction d'un `for x of …` ou d'un `for (…;…;…)`.
    Induction,
    /// Exception liée par un `catch (e : T)`.
    CatchBinding,
    /// Ressource liée par un `try (r = …)`.
    ResourceBinding,
    /// Liaison introduite par un motif de `match` ou une déstructuration.
    PatternBinding,
    /// Temporaire synthétisé par le compilateur — jamais visible dans la
    /// source.
    Temp(TempReason),
}

/// Quel désucrage a produit un temporaire. La variante existe pour que le
/// consommateur qui cherche « le receveur matérialisé d'un `?.` » le
/// demande, au lieu de reconnaître un préfixe de nom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TempReason {
    CatchResult,
    SafeNavReceiver,
    MaterializedOwnedString,
    CoroutineState,
    AwaitResult,
    LambdaCapture,
}
```

Sites d'écriture : les vingt-deux de C17, chacun posant sa variante — le
`origin` est le paramètre que `declare_local` exige, donc l'oubli est
impossible.

**Garde.** `test_hir_local_every_binding_carries_a_non_default_origin` :
sur un programme réel exerçant les six formes, assert qu'aucun `HirLocal`
synthétisé ne porte `UserBinding`. Et un sample `compile_pass` déclarant
`let __pending = 1;` dans une `async fn` — il doit compiler et fonctionner
une fois la reconnaissance par nom retirée.

---

### C19 — Dix-sept fichiers de production sans aucun test, dont les quatre plus décisionnels — P1

**Symptôme.** La couverture unitaire est inversement corrélée au risque.
Les fichiers de rendu et d'inférence sont bien couverts ; ceux qui
réservent les ids, assemblent les `HirFunction`, ordonnent les phases et
composent les layouts n'ont rien.

**Preuve.** Fichiers de production sans module de test inline ni fichier
de test frère, triés par lignes de production :

| Fichier | prod | Ce qu'un test manquant laisse passer |
|---|---:|---|
| `crates/2-sema/axle_sema/src/hir_builder/function/builder.rs` | 440 | l'assemblage de tout `HirFunction` (voir C20) |
| `crates/2-sema/axle_sema/src/hir_builder/pipeline/orchestrate.rs` | 376 | l'ordre des douze phases |
| `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs` | 349 | la réservation de slots |
| `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_signatures.rs` | 249 | C14 |
| `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/field_cleanup.rs` | 174 | la classification des nettoyages par champ |
| `crates/2-sema/axle_sema/src/hir_builder/ctx/snapshot.rs` | 163 | la restauration RAII de l'état par-fonction |
| `crates/2-sema/axle_sema/src/hir_builder/pipeline/front.rs` | 160 | la boucle multi-crate + le mangling |
| `crates/2-sema/axle_sema/src/hir_builder/ctx/function_ctx.rs` | 145 | (couvert indirectement) |
| `crates/2-sema/axle_sema/src/hir_builder/function/trait_methods.rs` | 137 | la troisième définition de « méthode d'instance » (C20) |
| `crates/2-sema/axle_sema/src/hir_builder/passes/field_layouts.rs` | 100 | **C12** |
| `crates/2-sema/axle_sema/src/hir_builder/ctx/callable.rs` | 96 | une cascade de résolution à cinq branches |
| `crates/2-sema/axle_sema/src/hir_builder/declaration_visitor.rs` | 93 | — |
| `crates/2-sema/axle_sema/src/hir_builder/exports.rs` | 88 | une cascade `resolve` à cinq branches |
| `crates/2-sema/axle_sema/src/hir_builder/passes/xcrate.rs` | 68 | — |
| `crates/2-sema/axle_sema/src/hir_builder/function/lower_param.rs` | 60 | le skip sur doublon de nom de paramètre |
| `crates/2-sema/axle_sema/src/hir_builder/function/fp_mode.rs` | 41 | — |
| `crates/2-sema/axle_sema/src/hir_builder/pipeline/support.rs` | 41 | `type_decl_name` et son `_ => None` |

À l'inverse, bien couverts : `bounds/*` (61 tests), `int_eval/*` (21),
`passes/global_const_eval.rs` (19), `scope.rs` (13),
`null_propagate.rs` (11), `util/root_binding.rs` (11), `null_scope.rs` (8),
`type_scope.rs` (6), `type_propagate.rs` (6).

**Trois tests décoratifs identifiés.**

1. **`synth_dtor/mod.rs` — HIR que sema ne produit jamais.** Neuf tests
   (`:456-464`, `:483-487`, `:509-519`, `:546-555`, `:591-595`,
   `:610-619`, `:681-692`, `:717-729`, `:745-752`) construisent
   `p.types.push((TypeId::new(7), …))` — id 7 à l'index 0. L'invariant
   réel est `id.0 == index`, imposé par
   `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs:49-54`
   (`debug_assert_eq!(id.0 as usize, ctx.program.types.len() - 1)`) et
   exploité en production par
   `crates/2-sema/axle_sema/src/hir_builder/stmt/misc.rs:116,150,190`.
   Les neuf tests ne passent que parce que `synth_dtor::run` itère en
   paires sans jamais indexer. Le jour où il indexe — le style dominant
   ailleurs — la production casse sans qu'un seul test rougisse. **C'est
   le précédent `ctor_init`, à l'identique.**
2. **`stmt/block.rs:177-199`** (`block_pops_its_scope_on_exit`) : le test
   pousse et pope la frame **lui-même**, sans jamais passer par
   `block::convert` ni `ctx.with_scope`. Il teste `ScopeEnv::push`/`pop`,
   déjà couvert par `scope.rs:224-234`.
3. **`pipeline/checks_schedule.rs:162-181`** : `EXPECTED_ORDER` est une
   re-frappe des dix-huit mêmes littéraux, dans le même fichier. Il
   détecte un réordonnancement mais pas un renommage cohérent des deux.
   Et `test_blocking_checks_requires_are_satisfied_by_order` (`:192-194`)
   se réduit à `assert!(blocking_checks().is_ok())` — c'est déjà
   l'invariant d'entrée de `Schedule::try_new`
   (`crates/2-sema/axle_sema_kernel/src/pass.rs:12`) : **assertion
   tautologique**.

**Correction proposée.** La liste complète de tests à écrire est en
annexe du plan algorithmique ci-dessous. Les six à écrire en premier,
parce qu'ils gardent un constat P0 :

```
test_preregister_field_layouts_missing_base_layout_emits_diagnostic       // C12
test_preregister_field_layouts_own_field_index_follows_base_length        // C12
test_record_method_overloads_each_get_their_own_placeholder_signature     // C14
test_for_of_induction_local_appears_in_function_locals                    // C17
test_build_method_template_without_receiver_emits_internal_error          // C20
test_run_dtor_synthesis_on_id_equals_index_program                        // décoratif 1
```

**Garde.** Les tests eux-mêmes. Chacun doit être vu échouer sur l'arbre
actuel avant d'être considéré comme une garde (`CLAUDE.md` : « A test must
be shown to fail without the fix »).

---

### C20 — Trois définitions de « méthode d'instance », et un `debug_assert!` qui s'évapore — P1

**Symptôme.** Le test « cette déclaration porte-t-elle un receveur
`self` ? » est réécrit six fois, avec **trois conditions différentes**.
Et le site qui découvre l'incohérence la signale par un `debug_assert!`,
donc jamais en release.

**Preuve.** Les six réimplémentations :

| Site | Condition |
|---|---|
| `crates/2-sema/axle_sema/src/hir_builder/function/mod.rs:158-170` | délègue à `decl.is_instance_method()` |
| `crates/2-sema/axle_sema/src/hir_builder/function/mod.rs:220-242` | idem, mot pour mot |
| `crates/2-sema/axle_sema/src/hir_builder/function/mod.rs:275-291` | idem, mot pour mot |
| `crates/2-sema/axle_sema/src/hir_builder/function/trait_methods.rs:26-37` | réimplémente le sentinelle à la main, **ignore `is_static`** |
| `crates/2-sema/axle_sema/src/hir_builder/function/trait_methods.rs:43-53` | deuxième réimplémentation du même test dans le même fichier |
| `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_signatures.rs:179-188` | `p.name == SELF_PARAM_NAME && matches!(Inferred)` **et** `&& !meth.is_static` |

Et le garde qui ne garde rien :
`crates/2-sema/axle_sema/src/hir_builder/function/builder.rs:387-399` —

```rust
debug_assert!(false, "Method/Constructor/Destructor template built without an injected self param");
HirFunctionKind::Free
```

En release, la méthode devient `Free` silencieusement : `self` ne résout
plus, et codegen émet un appel sans receveur.

**Pourquoi c'est un risque.** Trois conditions, dont l'une ignore
`is_static`. Une méthode `static` d'un trait est donc classée
« instance » par `trait_methods.rs:29` et « statique » par
`preregister_signatures.rs:182` — deux passes du même pipeline en
désaccord sur la même déclaration. La conséquence du désaccord est
exactement le `debug_assert!` de `builder.rs:387`, qui n'existe pas en
release. C'est la structure que le ledger racine a supprimée pour
`drop_enum::field_drop` (« tenue en phase par un `debug_assert!` — donc
rien en release »).

**Correction proposée.** Une définition, un site, et un diagnostic à la
place de l'assertion.

Dans `crates/2-sema/axle_sema/src/hir_builder/function/mod.rs` :

```rust
/// Le découpage du receveur d'une déclaration : `(porte un self,
/// paramètres utilisateur, ownership du self)`. La définition unique de
/// « déclare un receveur `self` » — classe, struct, enum, méthode de
/// trait et pré-passe la lisent toutes ici.
pub(crate) fn split_receiver<'a>(
    params: &'a [axle_ast::declaration::Parameter],
    is_static: bool,
) -> (bool, &'a [axle_ast::declaration::Parameter], axle_ast::OwnershipKind);
```

Et `builder.rs:387` :

```rust
// Un template de méthode / constructeur / destructeur sans receveur
// injecté est une incohérence interne : `split_receiver` a dit « porte un
// self » et l'injection ne l'a pas produit. Le signaler comme diagnostic
// typé, pas comme une assertion qui disparaît en release — la retombée
// silencieuse (`Free`) émet un appel sans receveur.
ctx.err(SemanticError::method_template_without_receiver(&name, span));
```

**Garde.** `test_build_method_template_without_receiver_emits_internal_error`
— construire le template incohérent et assert le diagnostic (aujourd'hui :
rien en release). Plus
`test_split_receiver_static_trait_method_declares_no_receiver`, qui
verrouille l'accord des trois anciens sites sur le cas où ils divergent.

---

### C21 — `for-of`, `for` C-style et `try(resources)` ne diagnostiquent jamais le code mort — P2

**Symptôme.** Le contrôle E0021 (code inatteignable) vit dans un seul des
trois walkers de statements. Les deux autres l'ont réécrit sans lui.

**Preuve.** Trois copies de « parcourir les statements d'un bloc sans
pousser de frame » :

| Site | Contient le contrôle E0021 |
|---|---|
| `crates/2-sema/axle_sema/src/hir_builder/stmt/block.rs:61-77` (`lower_stmts_with_dead_code_check`) | **oui** |
| `crates/2-sema/axle_sema/src/hir_builder/stmt/loops.rs:278-285` (`lower_body_same_scope`) | non |
| `crates/2-sema/axle_sema/src/hir_builder/stmt/exceptions.rs:128-133` (inline) | non |

**Pourquoi c'est un risque.** `{ return; foo(); }` est diagnostiqué ;
`for (i of 0..n) { return; foo(); }` ne l'est pas, ni
`try (r = open()) { return; foo(); }`. Un diagnostic qui existe pour une
forme et pas pour sa voisine apprend à l'utilisateur à ne pas lui faire
confiance.

**Correction proposée.** Un seul walker, dans
`crates/2-sema/axle_sema/src/hir_builder/stmt/block.rs` :

```rust
/// Abaisse `body` dans la frame de scope **courante** (aucun push), avec
/// le même verdict E0021 que `block::convert` applique. Le walk unique
/// des corps qui possèdent déjà leur frame englobante : `for`, `for-of`,
/// `try(resources)`.
pub(super) fn lower_into_current_scope(
    ctx: &mut LowerCtx,
    body: &axle_ast::statement::Block,
) -> HirBlock;
```

Une fois C16 appliqué, ce walker est aussi le seul endroit qui stampe
`HirBlock::exit` — donc les trois formes de corps le portent
uniformément.

**Garde.** Deux samples `compile_fail` :
`unreachable_after_return_in_for_of.axle` et
`unreachable_after_return_in_try_resources.axle`. Les deux compilent en
vert aujourd'hui.

---

### C22 — La moitié « appel mutant » de E0283 est du code mort — P0

**Symptôme.** Le check qui interdit à un `self` en lecture seule d'être
muté couvre deux formes : l'écriture directe (`self.f = x`) et l'appel
transitif (`self.bump()` où `bump` prend `mut self`). La seconde branche
teste `HirCallTarget::Function`, alors que **tout** appel de méthode
utilisateur est lowerré en `HirCallTarget::Method`. La branche ne
s'exécute jamais.

**Preuve.**

- La garde morte :
  `crates/2-sema/axle_sema/src/hir_checks/ownership/receiver_mut.rs:87`
  ```rust
  if let HirCallTarget::Function(fid) = call.target {
  ```
- Le lowering qui produit l'autre variante :
  `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:400-406`
  (`finish_method_call` → `HirCallTarget::Method { class, method }`).
- Confirmé par la couverture : le seul test de E0283 dans l'arbre est le
  sample `tests/samples/compile_fail/oop/self_readonly_write.axle`, qui
  exerce la branche *écriture*. Le fichier
  `crates/2-sema/axle_sema/src/hir_checks/ownership/receiver_mut.rs` n'a
  **aucun** module de test (145 lignes de production, voir C19).

**Le programme qui échappe :**

```axle
class C {
    n : i32;
    fn bump(mut self) : void { self.n = self.n + 1; }
    fn peek(self) : i32 { self.bump(); return self.n; }
}
```

`peek` déclare un `self` en lecture seule et le mute transitivement.
Aucun diagnostic. Le contrat « `self` sans `mut` n'est pas modifié » est
une **promesse non tenue** — et c'est la promesse sur laquelle repose la
mémoire `borrowed_not_readonly_landmine` (« ne jamais stamper
`readonly`/`nocapture` depuis `OwnershipKind::Borrowed` naïvement =
miscompile »). Tant que ce check ne fire pas, l'écart entre le contrat
énoncé et la réalité reste ouvert.

**Deux défauts secondaires au même endroit.**

- `receiver_mut.rs:91` `self.program.function(fid)` — `HirProgram::function`
  fait un `.expect(...)` (`crates/0-base/axle_hir/src/program/queries.rs`).
  Un check ne doit pas paniquer sur un id hors bornes ; il doit rendre son
  verdict conservateur.
- `receiver_mut.rs:134-143` (`expr_roots_at_receiver`) : `_ => false`.
  `SafeField` (`self?.f`), `TupleAccess`, `Cast` ne remontent pas au
  receveur, donc `(self as Base).f = x` et `self?.f = x` échappent **déjà**
  à la branche écriture.

**Correction proposée.**

```rust
// La forme d'un appel de méthode utilisateur est `HirCallTarget::Method`;
// `Function` ne couvre que les fonctions libres, qui n'ont pas de
// receveur. Interroger la cible résolue, pas la variante de routage.
HirExprKind::Call(call) => {
    let Some(fid) = self.program.resolve_call_fid(&call.target) else {
        return;
    };
    let Some(callee) = self.program.functions.get(fid.0 as usize) else {
        return;
    };
    …
}
```

et `expr_roots_at_receiver` devient un `match` **total** sur
`HirExprKind`, avec un bras nommé par forme d'accès plutôt qu'un `_`.

**Garde.** Le programme ci-dessus en `compile_fail` :
`tests/samples/compile_fail/oop/self_readonly_transitive_call.axle`,
attendant E0283 — il compile en vert aujourd'hui. Plus deux tests
unitaires :
`test_receiver_mut_call_mut_self_method_via_method_target_emits_e0283` et
`test_receiver_mut_safe_field_write_emits_e0283`.

---

### C23 — E0740 : le visiteur ne descend pas, et sa doc décrit une couverture qu'il n'a pas — P0

**Symptôme.** Deux défauts indépendants dans le même check, qui se
compensent partiellement : le visiteur d'expressions ne descend pas (donc
il rate des affectations, → **faux positifs**), et le prédicat qui
sélectionne les champs à couvrir exclut deux des cinq formes que la doc du
module annonce (donc il rate des champs, → **faux négatifs, avec
SEGFAULT**).

**Preuve — défaut A (pas de descente).**
`crates/2-sema/axle_sema/src/hir_checks/ctor_field_init.rs:341-345` :

```rust
fn visit_expr(&mut self, expr: &HirExpr) {
    if let HirExprKind::Assign(a) = &expr.kind {
        self.mark_self_field_write(&a.target);
    }
}
```

Aucun `walk_hir_expr(self, expr)`. Toute affectation imbriquée est
invisible. Constructeurs qui reçoivent un E0740 **faux** :

```axle
class A { p : Node*; constructor() { helper(this.p = alloc()); } }
class B { p : Node*; constructor() { let t = c ? (this.p = a) : (this.p = b); } }
class C { p : Node*; q : Node*; constructor() { this.p = this.q = alloc(); } }
```

Le troisième ne marque que `p`. Le check jumeau
`crates/2-sema/axle_sema/src/hir_checks/flow/definite_assignment/mod.rs:319-361`
traite, lui, `Ternary` / `Match` / `LogicBinary` / `NullCoalesce` comme
des jonctions — les deux checks font la même analyse et l'un des deux est
en retard.

Deux trous de même nature dans le walk de statements :
`ctor_field_init.rs:195` (`Return(_) => self.report_missing(stmt.span)`)
ne visite pas l'expression retournée, donc `return (this.p = x);` rapporte
`p` manquant ; `:198` (`Throw(_) => {}`) ne visite pas la valeur levée.

**Preuve — défaut B (la doc ment sur le prédicat).**
`crates/2-sema/axle_sema/src/hir_checks/ctor_field_init.rs:4-7` :

> « A bare `Shared<T>` / `Weak<T>` / owned-object / **array** / **string**
> field is `is_nonnull_pointer` »

`crates/0-base/axle_hir/src/ty/classify.rs:347-377` :
`HirType::String` (ligne 361 de la liste `false`) et
`HirType::Array { .. }` (ligne 363) renvoient **`false`**. Le prédicat
couvre exactement cinq formes : `HeapOwned`, `HeapShared`, `HeapWeak`,
`Borrow`, `ArenaRef`. Donc `required_fields`
(`ctor_field_init.rs:97`) ne collecte **jamais** un champ `string` ni
`T[]`.

Le programme qui échappe, avec le SEGFAULT que le module dit garder :

```axle
class Buf { data : i8[]; constructor() { } }
fn main() : i32 { let b = new Buf(); return 0; }
```

Aucun E0740. `ctor_inits_all = false` ⇒ zéro-initialisation ⇒ `data` est
un pointeur nul ⇒ le destructeur synthétisé émet un `DropArray` sur nul.
C'est exactement la chaîne que le doc du module décrit (`:8-11`) — et
qu'il ne couvre pas.

**Pourquoi c'est un risque.** Défaut A produit des refus sur du code
correct ; défaut B laisse passer un déréférencement de nul. Les deux
viennent du même endroit : **le check décide par lui-même au lieu de lire
un fait**. Le fait « ce champ doit être initialisé » n'a pas de nom ; il
est reconstruit à partir d'un prédicat conçu pour un autre usage
(l'attribut LLVM `nonnull`).

**Correction proposée.** Deux mouvements, indépendants.

*(A)* Ajouter la descente et couvrir les jonctions — ou, mieux, faire
descendre `ctor_field_init` et `definite_assignment` sur **le même**
moteur (voir C30).

```rust
fn visit_expr(&mut self, expr: &HirExpr) {
    if let HirExprKind::Assign(a) = &expr.kind {
        self.mark_self_field_write(&a.target);
    }
    // La descente est ce qui rend visible un `this.f = …` imbriqué dans
    // un argument d'appel, une branche de ternaire ou une affectation
    // chaînée — trois formes qui, sans elle, produisent un E0740 sur un
    // constructeur correct.
    walk_hir_expr(self, expr);
}
```

*(B)* Nommer le fait au lieu de le déduire de `is_nonnull_pointer`. Dans
`crates/0-base/axle_hir/src/ty/classify.rs` :

```rust
/// `true` quand laisser ce champ à zéro produit une valeur que le reste
/// du compilateur traite comme un pointeur vivant : le destructeur
/// synthétisé le libère, l'accès le déréférence. La question de E0740 —
/// distincte de `is_nonnull_pointer`, qui répond « l'attribut LLVM
/// `nonnull` est-il posable ? » et exclut délibérément `String` et
/// `Array` (dont la représentation porte un en-tête, pas une garantie de
/// non-nullité de l'ABI).
pub fn zero_init_is_a_dangling_owner(&self) -> bool {
    match self {
        HirType::HeapOwned(_) | HirType::HeapShared(_) | HirType::HeapWeak(_)
        | HirType::ArenaRef(..) | HirType::String | HirType::Array { .. } => true,
        HirType::Borrow(_) => false, // un emprunt n'est pas libéré au teardown
        … // reste énuméré, aucun `_`
    }
}
```

et `required_fields` lit ce prédicat.

**Garde.** Pour (A) : les trois constructeurs ci-dessus en
`compile_pass` — les trois échouent aujourd'hui. Pour (B) : le programme
`Buf` en `compile_fail` attendant E0740 — il compile aujourd'hui **et
segfaulte à l'exécution**, donc le sample doit être ajouté au corpus
`cargo test -p axle_cli --test integration` (le tripwire anti-double-free)
et non seulement à `compile_fail`, pour que la régression se voie par le
code de sortie.

---

### C24 — Deux greffes de trait construisent un appel sans vérifier arité ni types — P0

**Symptôme.** Les deux chemins de repli qui résolvent une méthode par un
corps `impl Self` ou par un défaut de trait construisent directement le
nœud d'appel, sans passer par la vérification de signature que tous les
autres chemins d'appel traversent.

**Preuve.**

- `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/trait_fallback.rs:65-69`
  (`try_impl_self_method`) et `:123-125` (`try_trait_default_method`) —
  `ctx.make_call(...)` direct, sans `check_call_signature`, sans
  `coerce_call_args`.
- Le chemin canonique, pour comparaison :
  `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/signature.rs:128-140`
  (`coerce_call_args` : box → assignabilité → élargissement → nullable).
- Une troisième copie **divergente** :
  `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/trait_dispatch.rs:150-167`
  (`check_contract_args`) omet `try_box_coercion`. Une quatrième,
  partielle :
  `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/unchecked_index.rs:140-146`.

**Le programme qui produit de l'IR invalide :**

```axle
trait Hash { fn hashCode(self) : i32; impl Self { i32 -> { return self; } } }
fn main() : i32 { let k : i32 = 7; return k.hashCode(1, 2, 3); }
```

L'appel est accepté par sema. Codegen émet un `call` à quatre arguments
contre une fonction à un paramètre. Le contrat
`.claude/docs/sema/lowering/ast-to-hir-contract.md:49-51` (« codegen n'a
pas à re-vérifier : tous les types sont corrects ») est violé au sens
strict — et le résultat est soit un échec de `module.verify()`, soit une
ABI corrompue.

**Correction proposée.** Une seule porte pour les arguments d'appel.
`coerce_call_args` devient l'unique passage ; `check_contract_args`
devient un appel à `coerce_call_args(ctx, &params, user_args)` après le
contrôle d'arité, et les deux greffes de `trait_fallback.rs` l'appellent
avant `make_call`.

Et pour que l'oubli redevienne impossible, la construction du nœud passe
par un constructeur qui exige la signature :

```rust
/// Construit un appel dont les arguments ont été vérifiés et coercés
/// contre la signature du callee. Le seul chemin de production d'un
/// `HirExprKind::Call` vers une `FunctionId` résolue — la vérification
/// n'est pas une étape que le site d'appel peut oublier, c'est un
/// argument que le constructeur exige.
pub(crate) fn make_checked_call(
    ctx: &mut LowerCtx,
    callee: FunctionId,
    target: HirCallTarget,
    args: Vec<HirExpr>,
    span: Span,
    callee_span: Span,
) -> HirExpr;
```

**Garde.** Deux samples `compile_fail` :
`trait_impl_self_wrong_arity.axle` (le programme ci-dessus, attendant
E0006) et `trait_default_wrong_arg_type.axle` (attendant E0001). Les deux
compilent aujourd'hui. Et un test unitaire
`test_impl_self_method_wrong_arity_reports_e0006` dans
`calls_tests.rs`.

---

### C25 — Un `struct` littéral peut omettre un champ pointeur, sans diagnostic — P0

**Symptôme.** Le lowering d'un littéral de struct rejette les noms de
champ **inconnus**, mais ne compare jamais la couverture des champs
écrits à la layout déclarée.

**Preuve.**
`crates/2-sema/axle_sema/src/hir_builder/expr/mem/allocation.rs:297-317`
— la boucle itère sur les champs écrits par l'utilisateur. Le commentaire
`:277-280` explique précisément ce risque… et l'écarte pour les structs.

Le programme :

```axle
struct Point { x : i32, y : Node* }
fn main() : i32 { let p = Point { x: 1 }; return p.y.value; }
```

`y` reste à zéro. Le premier `p.y.value` déréférence nul. Aucun
diagnostic, à aucun étage.

**Défaut jumeau, même site.** `struct_init` n'appelle jamais
`coerce_call_args` / `wrap_implicit_widening` : `Point { x: 1 }` où
`x : i64` reçoit un `i32` nu, sans élargissement.

**Pourquoi c'est un risque.** Même famille que C23-B : un champ pointeur
non écrit est un pointeur nul typé non-nullable. La différence est qu'ici
il n'y a même pas de check en aval — E0740 ne couvre que les
constructeurs de classe, pas les littéraux de struct.

**Correction proposée.**

```rust
// La layout déclarée est la liste close des champs ; un littéral qui en
// omet un laisse ce slot à zéro, et un slot pointeur à zéro est un
// pointeur nul typé non-nullable. Comparer les deux ensembles, et nommer
// les manquants.
let written: HashSet<&str> = fields.iter().map(|f| f.name.as_str()).collect();
let missing: Vec<&str> = layout
    .iter()
    .filter(|e| !written.contains(e.name.as_str()))
    .filter(|e| e.ty.zero_init_is_a_dangling_owner())   // le prédicat de C23-B
    .map(|e| e.name.as_str())
    .collect();
if !missing.is_empty() {
    ctx.err(SemanticError::struct_init_missing_fields(&type_name, &missing, span));
}
```

Le filtre sur `zero_init_is_a_dangling_owner` est un choix : refuser
*tout* champ omis serait plus strict et casserait du code existant ;
refuser les champs dont l'omission produit un pointeur nul ferme la faille
mémoire sans changer la sémantique des champs scalaires. **Le sens du
défaut est nommé** : conservateur contre le déréférencement de nul,
permissif sur les champs scalaires non initialisés (que E0010 ne couvre
pas non plus).

**Garde.** `tests/samples/compile_fail/struct_init_missing_pointer_field.axle`
— compile aujourd'hui, et segfaulte. Comme pour C23, à ajouter au corpus
d'intégration pour que le code de sortie soit le témoin.

---

### C26 — Deux résolveurs de constructeur, dont un par nom, qui rate les ctors stdlib manglés — P0

**Symptôme.** Résoudre « quelle `FunctionId` est le constructeur de cette
classe » a deux implémentations. L'une consulte l'index construit sur
`HirFunctionKind::Constructor` ; l'autre cherche par nom
(`ctor_of(name)`). Le build stdlib mangle le nom en supprimant le suffixe
sur lequel la seconde repose.

**Preuve.**

| Résolveur | Site | Stratégie |
|---|---|---|
| index typé | `crates/2-sema/axle_sema/src/hir_checks/exception_check.rs:328` | `self.indices.constructors.get(class)` |
| par nom | `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/diagnostics.rs:155` | `t.program.resolve_ctor_fid(*class)` |
| tables pré-calculées | `crates/2-sema/axle_sema/src/hir_shared/ownership_facts.rs:119-129` | `method_fids` |

Le doc de l'index le dit :
`crates/0-base/axle_hir/src/query/indices.rs:71-79` — « le build stdlib
mangle `Class<i64,f64>::__ctor` vers le symbole FFI canonique, en
supprimant le suffixe `::__ctor` sur lequel repose la recherche par nom ».
`crates/0-base/axle_hir/src/program/call_resolve.rs:48-59`
(`resolve_ctor_fid`) est **exclusivement** une recherche par nom.

**Pourquoi c'est un risque.** Pour un `new Box<i64>(x)` d'une classe
générique stdlib instanciée, `apply_call_consume`
(`crates/2-sema/axle_sema/src/hir_checks/ownership/flow/diagnostics.rs:56-58`)
sort en `None` et **n'applique aucune transition `Consumed`**. Donc
E0501 / E0504 (use-after-move) sont **muets sur tous les arguments `own`
de ces constructeurs**. C'est un check de sûreté mémoire désactivé par un
détail de mangling, en silence.

Trois résolveurs pour un fait : c'est le motif que
`.claude/roadmap/responsibility-audit.md` §P4 nomme (« Un seul prouveur
de non-négativité. Trois aujourd'hui »), transposé aux constructeurs.

**Correction proposée.** Un résolveur, et il est déjà là :
`hir_shared/ownership_facts.rs` existe précisément parce que « deux
passes qui tournent trop loin l'une de l'autre pour partager un champ
stampé doivent répondre à la même question identiquement »
(`.claude/docs/sema/README.md:66`).

- `diagnostics.rs:155` lit `facts.resolve(&target)` au lieu de
  `resolve_ctor_fid`.
- `exception_check.rs:328` fait de même — son `indices.constructors` est
  alors redondant.
- `axle_hir::program::call_resolve::resolve_ctor_fid` est **supprimé** :
  une API dont l'implémentation est « chercher par nom » est un piège pour
  quiconque la trouvera ensuite.

**Garde.** Un sample `compile_fail` qui passe un `own` déjà déplacé au
constructeur d'une collection générique stdlib
(`ArrayList<Box>` ou équivalent), attendant E0501 — il compile
aujourd'hui. Et un test
`test_flow_constructor_target_resolves_ctor_ownership` sur un programme
réel, pas du HIR à la main.

---

### C27 — `HirCallExpr` perd la forme du receveur et l'origine du callee — P1

**Symptôme.** Le lowering d'un appel calcule, sur des chemins distincts et
avec beaucoup de contexte, quatre faits : d'où vient le nom, s'il y a un
receveur, si ce receveur est écrit par l'utilisateur ou synthétisé, et si
la fonction est une monomorphisation. Le nœud produit n'en porte aucun.
Sept consommateurs les redérivent.

**Preuve — les faits jetés.**

| Fait | Calculé à | Jeté |
|---|---|---|
| staticité du callee | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:359-364` (`f.kind.is_static_method()`) | `HirCallExpr` (`crates/0-base/axle_hir/src/expr/payloads.rs:321-336`) ne porte que `target / args / callee_span / effect` |
| origine du nom (builtin / local / alias de module / cross-crate / désucrage primitif / greffe de trait) | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/free_function.rs:166-234` + `:239-291` | idem |
| arguments de type inférés d'une monomorphisation | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/free_function.rs:80-105` | idem — seule la nouvelle `FunctionId` survit |
| forme du receveur (string / numérique / `Task` / `Future` / vecteur / `TypeParam` / trait / classe) | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs:75-198` | idem |

**Preuve — les redérivations.**
`crates/2-sema/axle_sema/src/hir_checks/trait_conformance.rs:344`,
`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/resolution.rs:106`,
`crates/6-tools/axle_lsp/src/completion/members.rs:198`,
`crates/6-tools/axle_lsp/src/completion/scoped.rs:53`,
`crates/6-tools/axle_lsp/src/signature_help/lexical.rs:278` et `:322`
appellent tous `is_static_method()` — sept sites pour un fait décidé une
fois.

**Pourquoi c'est un risque.** Un `"abc".equals(x)` et un
`__stringEquals(a, b)` écrit à la main produisent des nœuds
**structurellement identiques**. Le LSP ne peut pas les distinguer ; un
futur *inlay hint*, un « go to definition » sur un appel qualifié, une
règle de lint sur les appels cross-crate doivent tous re-classifier le
premier argument. Et la cascade de neuf gardes de `method.rs:41-260` —
qui *est* la classification — est jetée à la sortie.

**Correction proposée.** Deux champs sur `HirCallExpr`
(`crates/0-base/axle_hir/src/expr/payloads.rs:321`).

```rust
/// Ce que `args[0]` est, pour ce site d'appel. Décidé par le lowering qui
/// injecte (ou n'injecte pas) le receveur ; lu au lieu d'être redérivé de
/// `HirFunctionKind::is_static_method()` aux sept sites qui le font.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum CallReceiver {
    /// Aucun receveur — fonction libre, builtin, appel indirect.
    #[default]
    None,
    /// `args[0]` est le receveur écrit par l'utilisateur (`obj.m()`).
    ValueSelf,
    /// `args[0]` est un receveur que sema a synthétisé : désucrage
    /// `ClassName::m()`, `&receiver` d'un struct, greffe de défaut de
    /// trait, corps `impl Self`.
    SynthSelf,
    /// Méthode statique résolue : `args` sont exactement les arguments
    /// utilisateur.
    StaticMethod,
    /// Dispatch RTTI : `args[0]` est le pointeur objet dont le
    /// `__type_id` sélectionne la ligne de vtable.
    TraitObject,
}

/// D'où le nom du callee a été résolu. Chaque variante correspond à un
/// chemin de résolution distinct du lowering ; la variante est ce qui
/// permet à un consommateur de retrouver la forme source sans re-parser
/// un nom.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum CalleeOrigin {
    #[default]
    Local,
    Builtin,
    ModuleAlias { segments: Vec<String> },
    CrossCrate { dep: CrateId, item: String },
    PrimitiveMethodDesugar { receiver: HirType, method: String },
    TraitDefaultGraft { trait_id: TypeId },
    ImplSelfGraft { trait_id: TypeId },
    Monomorphised { template: FunctionId, type_args: Vec<HirType> },
    OpaqueImport,
}
```

Sites d'écriture : `method.rs:365-383`, `static_call.rs:150`,
`struct_receiver.rs:33`, `trait_dispatch.rs:78`, `trait_fallback.rs:69`
et `:125` pour `CallReceiver` ; `free_function.rs:210,211,217,308,325,100`,
`primitives.rs:122-128`, `trait_fallback.rs:69,125` pour `CalleeOrigin`.

Et, dans le même mouvement, la cascade de neuf gardes de `method.rs`
devient un `match` total sur une classification nommée :

```rust
/// Classification totale et exclusive d'un receveur d'appel de méthode
/// abaissé. Chaque bras de `method_call` devient un bras d'un `match` sur
/// ce type, donc une nouvelle forme de receveur casse la compilation au
/// lieu de tomber dans `method_not_found`.
pub(super) enum ReceiverKind {
    StaticTypeName { name: String },
    VectorType(VectorShape),
    VectorValue(VectorShape),
    Array { elem: HirType },
    Task(HirType),
    Future(HirType),
    Primitive { peeled: HirType, was_nullable: bool },
    TypeParam(u32),
    TraitObject(TypeId),
    Class(TypeId),
    Unresolvable(HirType),
}
```

**Garde.** `test_hoisted_call_receiver_matches_callee_staticity` — sur un
programme réel exerçant les cinq formes, comparer `call.receiver` au
verdict de `is_static_method()` pour chaque `Call` du programme. Le jour
où ils divergent, le champ est faux. Puis les sept sites basculent, et le
test devient l'unique gardien.

---

### C28 — La synthèse de classe stdlib n'est bornée par rien — P0

**Symptôme.** L'instanciation générique a une garde de profondeur RAII
correcte. La **synthèse** de classe, elle, se ré-entre par quatre chemins
et n'a aucune borne. Le court-circuit qui devrait la rendre idempotente
n'est armé qu'après l'appel récursif.

**Preuve.**

- Les quatre ré-entrées, toutes dans
  `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs` :
  `:68` (le parent), `:100` (les traits implémentés), `:48`
  (`lower_fields` → `lower_type_ref` →
  `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/type_ref.rs:107`
  → `synthesize`), et `synthesize_trait` qui se ré-entre par `:116`.
- Le court-circuit : `synthesize` sort tôt sur `lookup_type(name)`. Mais
  `push_type` / `insert_type` arrive à `synthesize.rs:152` — **après**
  `lower_fields` (`:48`) et après la synthèse du parent (`:68`).
- La doc affirme le contraire :
  `.claude/docs/sema/lowering/stdlib-class-synthesis.md:50` — « `synthesize`
  short-circuits on `lookup_type`, so the parent walk is idempotent ».
  C'est faux tant que `insert_type` n'a pas eu lieu.
- Le frère qui fait bien : `synthesize_trait.rs:46-52` insère l'id **avant**
  de descendre.

**Pourquoi c'est un risque.** Une métadonnée où `A extends B` et
`B extends A` (produite par un blob corrompu, un rebuild partiel, ou une
future extension du format) fait `A → B → A` : au deuxième passage sur
`A`, `lookup_type("A")` est encore vide ⇒ **récursion infinie ⇒ stack
overflow**. Pas de diagnostic, pas de message : le processus meurt. Et
`stdlib_metadata()` panique déjà sur un blob invalide (tripwire nommée
dans `CLAUDE.md`) — donc ce chemin-ci est le seul où une métadonnée
malformée produit un crash *sans* message.

**Correction proposée.** Aligner `synthesize` sur `synthesize_trait` :
réserver et insérer l'id **avant** toute descente.

```rust
// L'id est réservé avant de descendre dans le parent, les traits et les
// champs : c'est ce qui rend `synthesize` idempotent, donc ce qui borne
// un cycle `A extends B extends A` dans la métadonnée. La forme
// `push_type` puis `set_type` (le couple write-once d'`HirProgram`) laisse
// un placeholder adressable pendant la descente.
let class_id = ctx.program.push_type(HirTypeDef::placeholder(name, span));
ctx.naming.ids.insert_type(name.to_string(), class_id);
// … descente, puis :
ctx.program.set_type(class_id, HirTypeDef::Class { … });
```

Et, en défense en profondeur, une garde de profondeur explicite sur la
même mécanique RAII que `instantiate::DepthGuard`
(`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/mod.rs:191-206`),
émettant `SemanticError::stdlib_synthesis_too_deep(name, span)`.

**Garde.** Un test unitaire qui injecte une `StdlibMetadata` avec un cycle
`A extends B extends A` et vérifie que `synthesize` **termine** avec un
diagnostic : `test_synthesize_mutually_extending_classes_terminate_with_diagnostic`.
Aujourd'hui il fait exploser la pile — donc il doit être écrit avec la
borne, pas avant.

---

### C29 — Un échec de synthèse de méthode décale silencieusement tous les `MethodId` suivants — P0

**Symptôme.** Le même risque — « perdre une méthode décale tous les slots
suivants » — reçoit deux traitements opposés dans la même crate : un site
le refuse avec un diagnostic, trois autres l'acceptent avec un `continue`.

**Preuve.**

| Site | Politique |
|---|---|
| `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/mod.rs:387-401` | **refuse** — le doc explique longuement pourquoi (« A `filter_map` would silently drop a method … shifting every later `MethodId` slot — mis-dispatch/ABI corruption ») et émet `generic_method_clone_failed` |
| `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/register_methods.rs:75-79` | `None => continue` — **ne pousse rien** dans `method_ids`, donc compacte |
| `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/generic_template.rs:208-211` | `_ => return` — abandonne tout le remap de slots de la classe |
| `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/when_materialise.rs:35` et `:38` | `else { continue }` ×2, sans diagnostic |

**Le scénario.** Une dérive d'id sur le corps porté de `ArrayList.get`
(méthode 2 sur 12) lève bien un diagnostic — puis `continue` compacte
`method_ids` et **décale les dix suivantes**. Comme les erreurs sont
accumulées et non fatales, le lowering continue : tout `list.add()`
appelle `list.contains()`. Mis-dispatch silencieux, ABI incohérente.

Pour `when_materialise.rs:35`, il n'y a même pas de diagnostic : une
méthode conditionnelle `when K : Hashable` dont le mangling échoue
disparaît de l'instance, et l'utilisateur reçoit un E0015 « méthode
inconnue » qui ne nomme pas la vraie cause.

**Correction proposée.** Une politique, écrite une fois. Le slot est une
position dans un vecteur ; un échec pousse un **placeholder**, jamais
rien.

```rust
/// Enregistre le `FunctionId` de la k-ième méthode d'une classe. Un
/// échec de synthèse pousse le placeholder d'erreur : la position dans
/// `methods` EST le `MethodId`, donc sauter une entrée renumérote toutes
/// les suivantes et fait dispatcher chaque appel ultérieur sur la
/// mauvaise méthode. Le diagnostic dit ce qui a échoué ; le placeholder
/// garde l'indexation intacte.
fn push_method_slot(
    ctx: &mut LowerCtx,
    method_ids: &mut Vec<FunctionId>,
    synthesised: Option<FunctionId>,
    what: &str,
    span: Span,
) {
    match synthesised {
        Some(fid) => method_ids.push(fid),
        None => {
            ctx.err(SemanticError::method_synthesis_failed(what, span));
            method_ids.push(ctx.push_error_placeholder_fn(what, span));
        }
    }
}
```

Les quatre sites l'appellent.

**Garde.** Un test
`test_register_methods_missing_metadata_reports_and_preserves_slot_indices` :
injecter une métadonnée dont la deuxième méthode d'une classe à cinq est
inexploitable, et assert que `methods.len() == 5` **et** que le
`MethodId` de la cinquième est inchangé. Aujourd'hui `methods.len() == 4`.

---

### C30 — Le dataflow branche/jonction est écrit quatre fois, et les copies ont déjà divergé — P1

**Symptôme.** « Exécuter une branche sur une copie de l'état, puis
intersecter les survivants » est réimplémenté par quatre checks. Deux des
copies sont ligne pour ligne identiques, et la divergence a déjà
commencé.

**Preuve.**

| Fichier | `run_branch` | jonction | bras `If` | bras `TryCatch` | bras boucles |
|---|---|---|---|---|---|
| `crates/2-sema/axle_sema/src/hir_checks/flow/definite_assignment/mod.rs` | `:103-107` | `:124-135` | `:149-180` | `:249-267` | `:181-223` |
| `crates/2-sema/axle_sema/src/hir_checks/ctor_field_init.rs` | `:162-166` | `:170-178` | `:199-219` | `:263-279` | `:222-258` |
| `crates/2-sema/axle_sema/src/hir_checks/double_await.rs` | `:127-135` | `:141-143` | `:151-163` | *absent* | `:172-219` |
| `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/` | `walk/mod.rs:61-68` | `state.rs:80-143` | `walk/stmt.rs:40-51` | `walk/stmt.rs:123-141` | `walk/branches.rs:53-97` |

`definite_assignment/mod.rs:149-180` et `ctor_field_init.rs:199-219` sont
**le même bras `If`**, au type de l'ensemble près
(`HashSet<LocalId>` vs `HashSet<u32>`).

**La divergence déjà présente.** `definite_assignment/mod.rs:319-361`
traite `Ternary`, `Match`, `LogicBinary`, `NullCoalesce` comme des
jonctions de branches ; `ctor_field_init.rs:341-345` n'en traite
**aucune** (voir C23-A). Deux analyses de définitude, deux réponses.

Et `double_await.rs:118-121` :

```rust
fn visit_loop_body(&mut self, body: &HirBlock) { self.visit_block(body); self.visit_block(body); }
```

Un replay à profondeur fixe 2, là où
`crates/2-sema/axle_sema/src/hir_checks/ownership/flow/walk/branches.rs:74-80`
utilise `iterate_to_fixpoint` (cap 8) du kernel. Un `await` consommé à
l'itération 1 dans une branche et lu à l'itération 3 sur l'autre n'est pas
vu — limitation non documentée.

**Pourquoi c'est un risque.** Quatre implémentations d'un treillis, dont
une non convergente et une incomplète. La règle « ce qui survit à un `if`
est l'intersection des deux branches, sauf si l'une quitte le join » est
subtile ; l'avoir écrite quatre fois garantit que la prochaine correction
n'atteindra qu'une copie.

**Correction proposée.** Un moteur générique, dans
`crates/2-sema/axle_sema/src/hir_checks/dataflow/mod.rs` (nouveau),
paramétré par l'ensemble suivi :

```rust
/// L'ensemble d'état qu'un check propage. Trois opérations suffisent aux
/// quatre checks : cloner pour explorer une branche, intersecter deux
/// branches survivantes, tester la convergence.
pub(crate) trait LatticeSet: Clone {
    fn intersect_with(&mut self, other: &Self);
    fn is_same_as(&self, other: &Self) -> bool;
}

/// Le squelette de descente partagé : `if` (deux branches + survivants),
/// `try/catch` (corps + handlers + finally), et les quatre formes de
/// boucle (avec point fixe par `axle_sema_kernel::iterate_to_fixpoint`,
/// pas un replay à profondeur fixe). Le check fournit son treillis et sa
/// réaction par nœud ; il ne réécrit ni la jonction ni la convergence.
pub(crate) fn walk_with_lattice<S: LatticeSet, V: LatticeVisitor<S>>(
    state: &mut S,
    visitor: &mut V,
    block: &HirBlock,
);
```

Les trois checks du dessus (`definite_assignment`, `ctor_field_init`,
`double_await`) le consomment ; `ownership/flow/` reste tel quel (son
treillis n'est pas un ensemble, c'est une carte d'états — il est le
quatrième cas légitime, à documenter comme tel plutôt qu'à forcer).

**Garde.** Un test différentiel :
`test_ctor_field_init_and_definite_assignment_agree_on_branch_junctions`
— sur un corpus de formes de contrôle (if/else, try/catch, ternaire,
`match`, boucle avec break), les deux checks doivent produire le même
verdict de définitude sur la même position. Aujourd'hui ils divergent sur
le ternaire et le `match`, donc le test rougit avant la correction.

---

### C31 — Deux conventions de nœud de récupération coexistent, et chaque consommateur doit tester les deux — P1

**Symptôme.** Le module de dispatch d'expressions documente la règle : un
nœud d'erreur porte `HirType::Error`, le sentinelle de contamination.
Soixante-trois sites la violent en portant `HirType::Unit`. Un
consommateur doit donc tester les deux formes, et le code qui le fait le
dit.

**Preuve.**

- La règle : `crates/2-sema/axle_sema/src/hir_builder/expr/mod.rs:337-349`.
  Respectée à `mod.rs:89,306,316,383`,
  `expr/mem/array_concat.rs:63,66,91`, `expr/ctrl/match_type.rs:91,98`.
- Les violations, sous
  `crates/2-sema/axle_sema/src/hir_builder/expr/` :
  `leaves/identifier.rs:32,83` · `access_grp/access.rs:39,52,62,125,130,191` ·
  `dispatch/calls/free_function.rs:50,73,101,139,181,226,231,290,306,333,342` ·
  `dispatch/calls/method.rs:48,137,258` ·
  `dispatch/calls/static_call.rs:168` ·
  `mem/allocation.rs:99,115,238,274,289` ·
  `dispatch/calls/safe_nav.rs:87` · `dispatch/calls/safe_method.rs:36` ·
  `dispatch/calls/task_methods.rs:80,84,89` ·
  `dispatch/calls/unchecked_index.rs:76,82` ·
  `dispatch/calls/trait_dispatch.rs:60` · `leaves/scoped_path.rs:24` ·
  `dispatch/calls/vector_builtins/*`.
- **L'aveu** :
  `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/type_ops.rs:36-40`
  teste `matches!(kind, Error) || matches!(ty, Error)` — le double test
  existe parce que les deux conventions cohabitent. Et le même double test
  est réécrit à `type_ops.rs:287`.

**Pourquoi c'est un risque.** `HirType::Unit` est **absorbant** en
assignabilité (`crates/2-sema/axle_sema/src/assignability/rules.rs:253-263`,
et dans les deux sens pour `CallArgument` / `MatchArm`). Un nœud
d'erreur typé `Unit` traverse donc silencieusement tous les gates
d'assignabilité en aval, alors qu'un nœud typé `Error` court-circuite
(`rules.rs:28-30`). Les deux conventions ne diffèrent pas par le style :
elles diffèrent par **ce qui se passe ensuite**.

Trois trous concrets qui en découlent (avec leur programme déclencheur) :

- `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/concurrency.rs:17-39`
  — `await 42` émet le diagnostic **puis** construit un `HirAwait` typé
  `Unit`, qui traverse tout l'aval. Le chemin jumeau
  `dispatch/calls/task_methods.rs:80` retourne, lui, un `make_error`.
  Deux comportements pour la même faute.
- `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs:459-463`
  — `let s : string = "hi"; s[0]` : le nœud `Index` est typé `Unit` et
  atteint codegen sans qu'aucun diagnostic n'ait dit que `string` n'est
  pas indexable.
- `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/return_ty.rs:64`
  — **tout** appel `Import` est typé `void`, sans diagnostic.

**Correction proposée.** Nommer les deux, et rendre le choix explicite au
lieu de l'inférer d'un littéral.

```rust
impl LowerCtx {
    /// Nœud de récupération **contaminant** : `HirType::Error` court-circuite
    /// chaque gate d'assignabilité en aval, donc une seule erreur produit un
    /// seul diagnostic. C'est le défaut.
    pub(crate) fn make_error(&mut self, span: Span) -> HirExpr;

    /// Nœud de récupération **typé** : le lowering a échoué mais le type du
    /// résultat est connu et correct (une signature résolue dont seuls les
    /// arguments sont fautifs). Le sous-arbre en aval reste vérifiable.
    /// À n'utiliser que quand ce type est réellement connu — jamais comme
    /// synonyme de « je ne sais pas », qui est `make_error`.
    pub(crate) fn make_error_typed(&mut self, span: Span, ty: HirType) -> HirExpr;
}
```

Les 63 sites choisissent l'un des deux ; le `HirType::Unit` cesse d'être
un « je ne sais pas » déguisé en « void ».

**Garde.** Un watchdog `check_no_unit_typed_error_node.sh` interdisant
`make_error(…, HirType::Unit)` dans `axle_sema`, avec sa fixture rejetée
et sa fixture acceptée, câblé dans `test_watchdogs.sh`. Le gate doit être
écrit contre la forme **formatée** de ce qu'il interdit — le précédent
`check_no_burst_builder.sh` (`CLAUDE.md`) dit pourquoi.

---

### C32 — La conformance de trait exempte silencieusement une classe utilisateur qui déclare un `native fn` — P1

**Symptôme.** Le check qui décide « cette classe vient-elle des
métadonnées stdlib ? » — donc « faut-il la dispenser de conformance ? » —
le décide par une heuristique sur le **nom** de ses méthodes.

**Preuve.**
`crates/2-sema/axle_sema/src/hir_checks/trait_conformance.rs:110-120` :

```rust
methods.iter().any(|&fid| {
    let f = program.function(fid);
    f.is_native && !f.name.contains(LLVM_SEP)
})
```

et la conséquence à `:52-54` : `continue` — la classe est intégralement
sautée.

Le programme porte pourtant les faits : `program.stdlib_handle_classes`
(lu par `hir_checks/unsupported_features.rs:131,148`) et
`HirFunction::carried_body`
(`crates/0-base/axle_hir/src/program/function.rs:494`, lu par
`hir_checks/ownership/mod.rs:36` et `hir_checks/value_trait_use.rs:29`).

**Le programme qui échappe.** Une classe utilisateur déclarant **une
seule** méthode `native` dont le nom ne contient pas le séparateur LLVM
est exemptée de toute vérification de conformance : E0026 (méthode de
contrat manquante) et E0029 (signature divergente) deviennent muets sur
elle. C'est le motif « dériver un fait de l'orthographe » de C2, dans un
check de correction.

**Correction proposée.** Le fait proposé en C7 (`FunctionOrigin`) répond
directement : la question devient « une de ses méthodes porte-t-elle
`FunctionOrigin::StdlibNativeShim` ou `StdlibCarriedBody` ? ». En
attendant, `program.stdlib_classes.contains(&id)` — le side-set existe.

**Défaut jumeau, même fichier.**
`trait_conformance.rs:231` (`class_conforms` → `resolve_class_method`)
ne résout que sur une **classe** ; `:141` (`check_type_against_trait` →
`resolve_type_method`) résout classe **puis** value-type **puis** défaut
greffé. Donc `class_satisfies_trait` / `class_provides_all_trait_methods`
(`:246-269`), utilisés par la vérification de bornes génériques,
retournent **toujours `false` pour un `struct` ou un `enum`**
structurellement conforme : un `<T : Printable>` instancié avec un struct
conforme est rejeté à tort.

**Garde.** Deux samples : `compile_fail` avec une classe utilisateur
déclarant un `native fn` **et** violant un contrat de trait (aujourd'hui
en vert), et `compile_pass` instanciant `<T : Printable>` avec un struct
conforme (aujourd'hui refusé). Plus
`test_trait_conformance_user_class_with_native_method_is_still_checked`.

---

### C33 — `Closeable` : le transfert par argument n'est pas modélisé — P1

**Symptôme.** Le check E0511 n'efface son suivi que sur une forme d'appel
très étroite. Trois autres façons parfaitement légales de disposer d'un
`Closeable` produisent un faux positif.

**Preuve.**
`crates/2-sema/axle_sema/src/hir_checks/closeable_check.rs:157-179` :
`:158-160` exige `HirCallTarget::Method`, `:161-166` exige que `args[0]`
pèle vers le local, `:173-175` exige que `resolve_method` réussisse.
Et `:139-148` (`receiver_local_id`) roule sa propre boucle de peel qui ne
traverse que `Cast` — alors que `HirExpr::as_place()` est le peeler
canonique, utilisé par les trois autres checks qui posent la même question
(`double_await.rs:98-110`, `ownership/borrow_escape.rs:197-203`,
`ownership/flow/diagnostics.rs:131-139`).

**Les programmes refusés à tort :**

```axle
fn closeIt(own f : File) : void { f.close(); }
fn main() : i32 { let f = File.open("x"); closeIt(f); return 0; }   // E0511 faux
```
```axle
fn pick(c : bool) : File { let a = open("a"); let b = open("b"); return c ? a : b; }  // 2 × E0511 faux
```

Le second est particulièrement net : `closeable_check.rs:213-219`
n'utilise **pas** `positions::for_each_value_out`, alors que le check
miroir `ownership/borrow_escape.rs:225-230` le fait pour la position
symétrique.

**Correction proposée.** Trois alignements sur ce que les checks voisins
font déjà : `as_place()` au lieu de la boucle maison ;
`positions::for_each_value_out` pour la position retour ; et une
transition « transféré » quand le local est passé à un paramètre `own` —
fait que `hir_shared::ownership_facts` porte déjà
(`param_ownership`, `ownership_facts.rs:34`).

**Garde.** Les deux programmes ci-dessus en `compile_pass` :
`closeable_transferred_to_own_param.axle` et
`closeable_returned_via_ternary.axle`. Les deux sont refusés aujourd'hui.

---

### C34 — E0709 : zéro test, zéro sample — P2

**Symptôme.** Le check `trait_field_gate` (94 lignes de production) émet
E0709 et n'est exercé par rien : aucun module de test inline, aucun sample
sous `tests/samples/`.

**Preuve.** `crates/2-sema/axle_sema/src/hir_checks/trait_field_gate.rs`
— 94 lignes, 94 de production. Grep sur `tests/samples/` : aucune
occurrence de `E0709`.

**Pourquoi c'est un risque.** Un code d'erreur non testé est une
affirmation sans preuve : rien ne dit qu'il fire quand il doit, ni qu'il
ne fire pas quand il ne doit pas. Et il partage son domaine avec E0605
(`value_trait_use.rs`) — les deux partitionnent « un trait sans
implémenteur » vs « un trait avec un implémenteur classe » ; la frontière
entre les deux n'est vérifiée nulle part.

**Correction proposée.** Cinq tests, dont la frontière avec E0605 :

```
test_trait_field_gate_class_implementer_field_emits_e0709
test_trait_field_gate_box_only_implementer_field_is_clean
test_trait_field_gate_nullable_trait_field_is_gated
test_trait_field_gate_array_of_trait_field_is_not_gated
test_trait_field_gate_zero_implementor_trait_field_is_left_to_e0605
```

**Garde.** Les tests eux-mêmes, plus un sample `compile_fail` avec le
code E0709 explicite (`tests/samples/` est le contrat exécutable du
langage, CONV-034 — un code d'erreur sans sample n'y figure pas).

---

### C35 — Confirmations et non-constats

Points vérifiés qui **ne sont pas** des défauts, notés pour qu'ils ne
soient pas rouverts :

- **`exception_check.rs:307-317` `type_is_throwable`, `None => true`.** Le
  sens du défaut est nommé dans le commentaire (`:310-315`) : conservateur
  contre un double-report sur le chemin `catch`. C'est exactement la
  discipline que `CLAUDE.md` demande. **Modèle à copier**, pas un défaut.
  *(La conséquence en revanche est un trou réel : la même fonction sert de
  seul filtre à `check_catch_targets:254`, donc `catch e : i32` n'émet pas
  E0014. Le défaut est le partage de la fonction, pas sa politique.)*
- **`types/mod.rs:404-410`** — le `_ =>` de `resolve_builtin_generic` émet
  un diagnostic typé au lieu de paniquer. **Modèle à copier** (voir C4
  pour la suppression de la cause).
- **`ctx/snapshot.rs`** — le snapshot par `mem::take` ferme la classe
  « champ oublié à la restauration » structurellement. Sain, à préserver.
- **`assignability/rules.rs:135-139`** — la règle byte-buffer → `i8[]`
  est restreinte à `i8` avec sa justification mémoire écrite, et les deux
  tests de régression (`assignability/mod.rs:349-382`) exercent les deux
  directions dangereuses. **Modèle de test.**
- **`hir_builder/scope.rs`, `null_scope.rs`, `type_scope.rs`,
  `bounds/scope.rs`** — les quatre pilotent `axle_sema_kernel::ScopeStack`,
  et `ctx/function_ctx.rs:67-68` pilote `IdAllocator`. **Aucune scope-stack
  ni aucun allocateur d'id maison dans la tranche.** Acquis, à ne pas
  rouvrir.
- **`hir_builder/pipeline/checks_schedule.rs`** — la table pilote bien le
  `Schedule` du kernel, et les labels littéraux y sont **conformes** (le
  contrat kernel, `crates/2-sema/axle_sema_kernel/src/pass.rs:10-11`, dit
  que le label *est* l'id). Seul `EXPECTED_ORDER` (`:162-181`) est une
  seconde source de vérité (voir C19, test décoratif 3).
- **`type_def/trait_default.rs:551-576`** — le test
  `test_trait_default_grafts_even_when_base_class_provides_method`
  verrouille un comportement que son propre doc (`:525-550`) qualifie de
  bug. **Test-monument honnête**, à conserver ; l'anomalie qu'il décrit
  (`ClassDecl::base_class` toujours `None` pour `class C : Base, Trait`,
  donc la marche de chaîne de `ast_class_provides_method` est du code
  mort) doit être ouverte comme dette à part.

---

## Architecture cible

### Ce que la tranche est aujourd'hui

```
                        AST
                         │
        ┌────────────────┴────────────────┐
        │        hir_builder/             │
        │                                 │
        │  passes/  ──► type_def/  ──► expr/ + stmt/ + function/
        │    │            │              │
        │    │            │              ├── décide par l'ORTHOGRAPHE ────┐
        │    │            │              │   "__" = privé                │
        │    │            │              │   "Shared"/"Weak"/"Async"      │
        │    │            │              │   "__lambda_"                  │
        │    │            │              │                                │
        │    │            │              ├── CALCULE puis JETTE ──────────┤
        │    │            │              │   staticité, origine du nom,   │
        │    │            │              │   args de type inférés,        │
        │    │            │              │   forme du receveur,           │
        │    │            │              │   terminaison de bloc,         │
        │    │            │              │   provenance d'un local,       │
        │    │            │              │   couverture d'un match        │
        │    │            │              │                                │
        │    └── unwrap_or_default() ────┤                                │
        │        sur une LAYOUT ─────────┤ (C12 : offsets GEP faux)       │
        └────────────────┬───────────────┘                                │
                         │                                                │
                       HIR (appauvri)                                     │
                         │                                                │
        ┌────────────────┴────────────────┐                               │
        │        hir_checks/              │                               │
        │                                 │                               │
        │  4 copies du dataflow branche/jonction  ◄─── REDÉRIVENT ────────┤
        │  3 résolveurs de constructeur                                   │
        │  4 réimplémentations de "nom d'un TypeId"                       │
        │  2 walks intégraux du même corps (double_await / async_check)   │
        │  22 walks manuels, 10 non exhaustifs                            │
        └─────────────────────────────────┘                               │
                         │                                                │
                       HIR (stampé partiellement)                         │
                         │                                                │
                  ┌──────┴──────┐                                         │
                  │  hir_passes │                                         │
                  │ hir_analyses│  ◄──────── REDÉRIVENT ──────────────────┘
                  └──────┬──────┘
                         │
                    axle_codegen  ◄─── redérive encore (audit racine)
```

### Ce qu'elle doit devenir

```
                        AST
                         │
        ┌────────────────┴─────────────────────────────────────────────┐
        │                    hir_builder/                              │
        │                                                              │
        │  ┌── ctx/ : les trois PRIMITIVES de construction ─────────┐  │
        │  │                                                        │  │
        │  │  declare_local(name, ty, mut, ORIGIN, span)   ── C17    │  │
        │  │      └─► le binding entre TOUJOURS dans f.locals        │  │
        │  │          et porte TOUJOURS sa provenance                │  │
        │  │                                                        │  │
        │  │  make_checked_call(callee, target, args, …)   ── C24    │  │
        │  │      └─► la vérification n'est pas une étape            │  │
        │  │          oubliable, c'est un argument exigé             │  │
        │  │                                                        │  │
        │  │  make_error(span) | make_error_typed(span,ty) ── C31    │  │
        │  │      └─► le sens du nœud de récupération est nommé      │  │
        │  └────────────────────────────────────────────────────────┘  │
        │                              │                               │
        │  ┌── un seul résolveur par question ──────────────────────┐  │
        │  │  resolve_or_synthesize(name, …)  (6 cascades → 1)      │  │
        │  │  split_receiver(params, is_static)  (6 copies → 1)     │  │
        │  │  hir_base_chain(types, start) -> ChainVerdict (5 → 1)  │  │
        │  │  BuiltinGeneric::from_name / ::wrap  (2 tables → 1)    │  │
        │  └────────────────────────────────────────────────────────┘  │
        └────────────────────────────┬─────────────────────────────────┘
                                     │
                        ┌────────────▼────────────┐
                        │   HIR ENRICHI           │   chaque champ :
                        │                         │   - écrit par UN site
                        │  HirFunction            │   - lu, jamais redérivé
                        │    .origin              │   - match TOTAL
                        │    .visibility          │
                        │  HirParameter           │
                        │    .self_abi            │
                        │  HirLocal               │
                        │    .origin              │
                        │  HirBlock               │
                        │    .exit                │
                        │  HirCallExpr            │
                        │    .receiver .origin    │
                        │  HirLoopMeta            │
                        │    .induction           │
                        │  HirThrowStmt           │
                        │    .form                │
                        │  HirMatch               │
                        │    .coverage            │
                        │  HirTypeDef::Class      │
                        │    .provenance          │
                        │  HirPattern::Unsupported│
                        │    (enum, plus String)  │
                        └────────────┬────────────┘
                                     │
        ┌────────────────────────────▼─────────────────────────────────┐
        │                     hir_checks/                              │
        │                                                              │
        │   dataflow/  ── UN moteur générique de treillis (C30)        │
        │      ▲    ▲    ▲                                             │
        │      │    │    └── double_await                              │
        │      │    └─────── ctor_field_init                           │
        │      └──────────── definite_assignment                       │
        │                                                              │
        │   hir_shared/exception_facts.rs  ── UNE chaîne d'ancêtres     │
        │   hir_shared/ownership_facts.rs  ── UN résolveur de ctor      │
        │                                                              │
        │   chaque check LIT un champ, ne le recalcule pas              │
        └────────────────────────────┬─────────────────────────────────┘
                                     │
                        HIR complet, stampé, vérifié
                                     │
                              hir_passes / hir_analyses
                                     │
                               axle_codegen (transcrit)
```

**Légende.**
`──►` flux de données. `◄───` dépendance de lecture.
Ce qui change de nature entre les deux schémas : dans le premier, les
faits **descendent en s'appauvrissant** — chaque étage redérive ce que
l'étage précédent savait. Dans le second, les faits **descendent en
s'enrichissant** — chaque étage ajoute un champ et aucun n'en recalcule.

Le principe qui rend le second stable : **une décision se matérialise dans
une signature**. `declare_local` exige un `origin` — donc on ne peut pas
créer un binding sans dire pourquoi. `make_checked_call` exige la
`FunctionId` — donc on ne peut pas construire un appel sans avoir résolu
son callee. `ChainVerdict` distingue `Settled(false)` de `Exhausted` —
donc on ne peut pas confondre « non » et « je ne sais pas ». Ce n'est pas
de la discipline, c'est du typage.

---

## Plan algorithmique

Arbre d'appel des fonctions cibles. Chaque nœud est nommé pour ce qu'il
décide ; chaque cas est énuméré. Aucun `_ =>` n'apparaît sans que la
branche soit nommée.

### A. Le chemin de construction d'un binding

```
LowerCtx::declare_local(name, ty, mutability, origin, span) -> LocalId
├── alloc_local_id()                        → LocalId frais, minté par IdAllocator
├── fn_ctx.scope.declare(name, Symbol { kind: Local(id), ty, mutability })
│   └── si le nom existe déjà dans la MÊME frame → SemanticError::duplicate_binding
│       (aujourd'hui : silencieux à var_decl.rs:117-119, non testé)
├── fn_ctx.current_locals.push(HirLocal { id, name, ty, span, origin, ..default() })
└── retourne id
    │
    └── declare_local_with(…, tweak) : idem + tweak(&mut HirLocal) avant le push
        └── unique consommateur légitime : var_decl (static_buf_count)

Sites appelants — 22, chacun posant SON origin :
├── stmt/var_decl.rs:120           → LocalOrigin::UserBinding
├── stmt/exceptions.rs:168         → LocalOrigin::CatchBinding
├── stmt/exceptions.rs:206         → LocalOrigin::ResourceBinding
├── stmt/loops.rs:311              → LocalOrigin::Induction   ← crée enfin un HirLocal
├── function/builder.rs:268,290    → (paramètre, pas un local — voir B)
├── function/lower_param.rs:20     → (idem)
├── expr/ctrl/catch_expr.rs:68     → LocalOrigin::Temp(CatchResult)
├── expr/ctrl/catch_expr.rs:97     → LocalOrigin::CatchBinding
├── expr/ctrl/match_expr/pattern_lower.rs:114 → LocalOrigin::PatternBinding
├── expr/dispatch/calls/safe_nav.rs:60        → LocalOrigin::Temp(SafeNavReceiver)
├── expr/mem/array_concat.rs:229,260          → LocalOrigin::Temp(MaterializedOwnedString)
├── expr/ctrl/lambda.rs:313,460               → LocalOrigin::Temp(LambdaCapture)
└── … (les 8 restants sous expr/access_grp/ et expr/coerce/)
```

### B. Le chemin de construction d'une fonction

```
split_receiver(params, is_static) -> (bool, &[Parameter], OwnershipKind)
├── is_static == true                              → (false, params, Borrowed)
├── params.first() est nommé SELF_PARAM_NAME
│   ET typé AxleType::Inferred                     → (true, &params[1..], params[0].ownership)
└── sinon                                          → (false, params, Borrowed)
    UNE définition. Consommée par les 6 sites de C20.

HirFunctionBuilder::build(ctx) -> FunctionId
├── kind_template ∈ { Free, Method, Constructor, Destructor, TraitDefault }
├── injection du receveur, selon (kind_template, self_class, value_self) :
│   ├── (Method|Constructor|Destructor, Some(class), None)
│   │       → HirParameter { ty: HeapOwned(User(class)), self_abi: StructPtr }
│   ├── (Method, None, Some((pid, ty)))
│   │       → HirParameter { ty, self_abi: ByValue }
│   ├── (Constructor, Some(class), None) ET class ∈ handle stdlib
│   │       → HirParameter { ty: User(class),
│   │                        self_abi: HandleI64 { stripped_from_signature: true } }
│   └── (Method|Constructor|Destructor, None, None)
│           → ctx.err(method_template_without_receiver)   ← C20, plus un debug_assert!
│             puis HirFunctionKind::Free (récupération explicite, plus silencieuse)
├── origin : FunctionOrigin posé par l'appelant (C7), défaut UserDeclared
├── visibility : MethodVisibility posé à la déclaration (C2-a), défaut Public
└── push / set_function
```

### C. Le chemin d'un appel

```
convert_expression(ctx, ast_expr)  [expr/mod.rs, dispatcher exhaustif]
└── ExpressionKind::MethodCall { object, method, args }
    │
    └── classify_receiver(ctx, object, receiver) -> ReceiverKind   ← C27
        │   match TOTAL, 11 variantes, aucun `_`
        ├── StaticTypeName { name }
        │   └── IntrinsicReceiver::from_name(name)                 ← C2-b
        │       ├── Some(Shared) → shared_transition_call
        │       │   ├── "wrap"        → ShareOwned
        │       │   ├── "try_unwrap"  → TryUnwrap
        │       │   ├── "downgrade"   → Downgrade
        │       │   └── autre         → tombe sur la table des types déclarés
        │       ├── Some(Weak)  → "upgrade" → WeakUpgrade | autre → table
        │       ├── Some(Async) → "all" → JoinAll        | autre → table
        │       └── None        → table des types déclarés (classe builtin, user)
        ├── VectorType(shape)  → vector_builtins::static_form
        ├── VectorValue(shape) → vector_builtins::instance_form
        ├── Array { elem }     → "concat" → ArrayConcat | autre → table
        ├── Task(inner)        → task_methods (join / isAlive)
        ├── Future(inner)      → task_methods (timeout / await)
        ├── Primitive { peeled, was_nullable } → primitives::desugar
        │       └── CalleeOrigin::PrimitiveMethodDesugar { receiver, method }
        ├── TypeParam(idx)     → bound_dispatch (résolution par la borne)
        ├── TraitObject(tid)   → trait_dispatch → CallReceiver::TraitObject
        ├── Class(tid)         → resolution::resolve_overload
        │   ├── Some(fid) → finish_method_call
        │   │   ├── visibility check : lit HirFunction::visibility  ← C2-a
        │   │   ├── receiver = si f.kind.is_static_method()
        │   │   │                 { StaticMethod } sinon { ValueSelf }
        │   │   └── make_checked_call(ctx, fid, Method{class,method}, args, …)  ← C24
        │   └── None → fn_field_call → trait_fallback
        │       ├── try_impl_self_method    → make_checked_call  ← C24
        │       ├── try_trait_default_method→ make_checked_call  ← C24
        │       └── aucun → err(method_not_found) + make_error(span)  ← C31
        └── Unresolvable(ty) → err(receiver_not_an_object) + make_error(span)
```

### D. Le chemin d'un type nommé

```
resolve_named(ctx, name, generic_args)
├── BuiltinGeneric::from_name(name)                              ← C4
│   │   match TOTAL sur { Task, Future, Shared, Weak }
│   └── Some(g) ET generic_args == [inner]
│       └── g.wrap(resolve(inner))
│           ├── Task   → HirType::Task(inner)
│           ├── Future → HirType::Future(inner)
│           ├── Shared → HeapShared(peel_class_owner(inner))
│           └── Weak   → HeapWeak(peel_class_owner(inner))
├── generic_args vide
│   ├── type_param_index(scope, name) → Some(i) → TypeParam(i)
│   └── parse_simd_vec_name(name)     → Some(v) → v
├── tables::resolve_user_type_in(name) → Some(ty) → ty
└── resolve_or_synthesize(ctx, name, needs_use, on_miss, span)   ← C-stdlib §1.1
    │   UNE cascade, UN ordre : class → trait → enum
    ├── Some((tid, Class)) → HeapOwned(User(tid))
    ├── Some((tid, Trait)) → User(tid)
    ├── Some((tid, Enum))  → User(tid)
    └── None
        ├── is_stdlib_module ET naming::is_implicit_stdlib_exception(name)
        │       → HirType::Unit   (repli VÉRIFIÉ, liste close)          ← C3
        └── sinon → err(undefined_type) + HirType::Error
```

### E. Le chemin d'un motif

```
convert_pattern(ctx, ast_pattern, scrutinee_ty, span) -> HirPattern
│   match TOTAL sur AstPattern, 6 variantes
├── Wildcard        → HirPattern::Wildcard
├── Binding(name)
│   ├── const_value_ref → Some(v) → ConstEq { value: v }
│   ├── bare_name_is_enum_variant → convert_variant_pattern
│   └── sinon → declare_local(name, scrutinee_ty, Mutable,
│                             LocalOrigin::PatternBinding, span)   ← C17
├── Literal(expr)
│   │   match TOTAL sur AstKind, aucun `_`                          ← C1
│   ├── IntLiteral  → IntLiteral
│   ├── BoolLiteral → BoolLiteral
│   ├── CharLiteral → CharLiteral
│   ├── NullLiteral
│   │   ├── scrutinee est Nullable|Error → NullLiteral
│   │   └── sinon → err(null_pattern_on_non_nullable)
│   │              + Unsupported { reason: NullOnNonNullable, span }
│   ├── FloatLiteral  → Unsupported { reason: FloatLiteral, span }
│   ├── StringLiteral → Unsupported { reason: StringLiteral, span }
│   └── toute autre AstKind, ÉNUMÉRÉE (plus de `_`)
│                      → Unsupported { reason: NonLiteralExpr, span }
├── Variant { .. }  → convert_variant_pattern
├── Or(alts)        → convert_or_pattern
├── Range { .. }    → convert_range_pattern
└── Struct { .. }   → convert_struct_pattern

puis, dans hir_checks/unsupported_features.rs (nouveau bras) :        ← C1
for chaque arm de chaque HirExprKind::Match
└── HirPattern::Unsupported { reason, span }
    ├── reason.diagnosed_upstream() == true  → rien (déjà rapporté)
    └── false → err(match_pattern_unsupported(reason.describe(), span))
```

### F. Le chemin d'une layout de champs

```
preregister_field_layouts(ctx, ast)
└── pour chaque classe déclarée : ensure_layout(ctx, id, decl, classes, done, 0)
    ├── depth > MAX_INHERITANCE_DEPTH
    │       → err(inheritance_depth_exceeded)  + return        ← C13
    ├── !done.insert(id) → return (déjà traitée, ou cycle déjà E0032'é)
    ├── base_id résolu depuis decl.base_class
    ├── si base_id ∈ classes → ensure_layout(base, depth+1) récursif
    ├── own_layout ← les champs déclarés
    ├── base_layout ←
    │   ├── base_id == None                    → Vec::new()  (racine, légitime)
    │   ├── Some(bid), layout présente         → clone
    │   └── Some(bid), layout ABSENTE
    │           → err(base_layout_unavailable) + return       ← C12
    │             (JAMAIS unwrap_or_default : une layout tronquée
    │              est un offset GEP faux, pas un défaut)
    └── field_layouts.insert(id, prepend_base_layout(base, own))

type_def::class::prepend_base_fields(ctx, base_id, own_fields, own_layout, span)
├── field_layouts.get(base_id)
│   ├── Some(l) si l.is_empty() → (own_fields, own_layout)  (base sans champ)
│   ├── Some(l)                 → flatten_inherited_layout(l, …)
│   └── None → err(base_layout_unavailable)                 ← C12
│              + (own_fields, own_layout)  [récupération, mais bruyante]
```

### G. Le moteur de treillis partagé des checks

```
dataflow::walk_with_lattice<S: LatticeSet, V: LatticeVisitor<S>>(state, visitor, block)
└── pour chaque stmt du bloc, match TOTAL sur HirStmtKind
    ├── If { cond, then, else_ }
    │   ├── s_then ← run_branch(state.clone(), then)
    │   ├── s_else ← run_branch(state.clone(), else_)  (ou state si absent)
    │   ├── survivants ←
    │   │   ├── then quitte le join ET else quitte  → état vide (code mort après)
    │   │   ├── then quitte seul                    → s_else
    │   │   ├── else quitte seul                    → s_then
    │   │   └── ni l'un ni l'autre                  → s_then ∩ s_else
    │   └── *state = survivants
    ├── While | DoWhile | ForLoop | ForOf
    │   └── iterate_to_fixpoint(state, |s| run_branch(s, body), CAP)
    │       (kernel, PAS un replay à profondeur fixe)             ← C30
    ├── TryCatch { body, handlers, finally }
    │   ├── s_body ← run_branch(state.clone(), body)
    │   ├── s_h[i] ← run_branch(state.clone(), handler[i])   pour chaque handler
    │   ├── survivants ← s_body ∩ (⋂ s_h[i])
    │   └── puis finally appliqué sur survivants (il court toujours)
    ├── Defer(body)
    │   └── frame séparée : le corps ne contribue pas à l'état du scope
    ├── Return | Throw | Break | Continue
    │   └── marque l'état comme « quitte le join »
    └── … les 24 autres variantes, ÉNUMÉRÉES, chacune appelant visitor
        puis walk_hir_stmt pour la descente

et, sur les expressions, match TOTAL sur HirExprKind :
    ├── Ternary { cond, then, else_ }  → jonction (les deux branches)
    ├── Match { arms }                 → jonction (⋂ des bras)
    ├── LogicBinary { lhs, rhs }       → rhs conditionnel, pas de garantie
    ├── NullCoalesce { lhs, rhs }      → idem
    ├── Assign(a)                      → visitor.on_write(&a.target)
    └── … le reste, énuméré, avec descente
```

---

## Ordre de bataille

Chaque phase est verte indépendamment : `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets`, `cargo test --workspace -j 2`,
les 30 watchdogs, `test_watchdogs.sh`, et le corpus
`cargo test -p axle_cli --test integration`.

> Note environnement (héritée du ledger racine) : ce poste manque de
> fichier de pagination ; `cargo test --workspace` sans `-j 2` échoue en
> `os error 1455`.

### Phase 0 — les gardes avant les corrections

Écrire les tests et samples qui **échouent aujourd'hui**, et les voir
échouer. Rien n'est corrigé dans cette phase ; elle produit un corpus
rouge que les phases suivantes éteignent une par une.

| Garde | Constat | Attendu aujourd'hui |
|---|---|---|
| `compile_fail/struct_init_missing_pointer_field.axle` | C25 | compile (et segfaulte) |
| `compile_fail/ctor_leaves_array_field_null.axle` | C23-B | compile (et segfaulte) |
| `compile_pass/ctor_assign_in_call_arg.axle` | C23-A | refusé E0740 |
| `compile_pass/ctor_assign_in_ternary.axle` | C23-A | refusé E0740 |
| `compile_pass/ctor_chained_assign.axle` | C23-A | refusé E0740 (le 2ᵉ champ) |
| `compile_fail/self_readonly_transitive_call.axle` | C22 | compile |
| `compile_fail/trait_impl_self_wrong_arity.axle` | C24 | compile, IR invalide |
| `compile_fail/match_string_literal_pattern.axle` | C1 | erreur backend sans span |
| `compile_fail/match_float_literal_pattern.axle` | C1 | idem |
| `compile_fail/match_call_in_pattern.axle` | C1 | idem |
| `compile_pass/method_overload_forward_reference.axle` | C14 | refusé |
| `compile_pass/closeable_transferred_to_own_param.axle` | C33 | refusé E0511 |
| `compile_pass/closeable_returned_via_ternary.axle` | C33 | refusé E0511 |
| `compile_fail/unreachable_after_return_in_for_of.axle` | C21 | compile |
| `compile_fail/unreachable_after_return_in_try_resources.axle` | C21 | compile |
| `test_preregister_field_layouts_missing_base_layout_emits_diagnostic` | C12 | zéro erreur |
| `test_for_of_induction_local_appears_in_function_locals` | C17 | absent de `f.locals` |
| `test_resolve_unknown_named_in_stdlib_mode_errors_outside_allowlist` | C3 | rend `Unit`, zéro erreur |
| `test_synthesize_mutually_extending_classes_terminate_with_diagnostic` | C28 | stack overflow |

Les deux premiers vont **aussi** dans le corpus d'intégration
(`cargo test -p axle_cli --test integration`) : leur régression doit se
voir par un code de sortie, pas par un compte de diagnostics.

### Phase 1 — les cinq trous de sûreté

Chacun ferme un chemin par lequel un programme mal formé produit du code
au lieu d'un diagnostic. Ordre choisi par indépendance.

1. **C12** — `field_layouts.rs:95-97` et `class.rs:141-146` : le
   `unwrap_or_default()` et le `let … else` deviennent un diagnostic.
   Nouveau `E0xxx` + factory dans `error/msg/oop.rs`.
2. **C23** — `ctor_field_init.rs:341-345` : ajouter `walk_hir_expr` ;
   `classify.rs` : ajouter `zero_init_is_a_dangling_owner`, et
   `required_fields` le lit. Corriger la doc du module (elle ment
   aujourd'hui, CONV-035).
3. **C25** — `allocation.rs:297-317` : comparer la couverture des champs
   à la layout, filtrée par le nouveau prédicat.
4. **C22** — `receiver_mut.rs:87` : lire `resolve_call_fid` au lieu de
   filtrer sur `HirCallTarget::Function` ; `expr_roots_at_receiver`
   devient total.
5. **C24** — `trait_fallback.rs:65-69,123-125` et
   `trait_dispatch.rs:150-167` : une seule porte `coerce_call_args`,
   derrière `make_checked_call`.

*Vert quand* : les samples de Phase 0 correspondants passent, et aucun
sample existant ne bascule (CONV-034).

### Phase 2 — les faits perdus qui déverrouillent le reste

Trois champs HIR, chacun avec ses sites d'écriture et la suppression des
redérivations. Chacun naît en `Stamped<T>` là où il porte une preuve
(décision du ledger racine), en champ nu là où c'est une propriété
structurelle du nœud.

6. **C17 + C18** — `LowerCtx::declare_local` + `HirLocal::origin`. Les 22
   sites basculent. `stmt/loops.rs:311` crée enfin son `HirLocal` ; le
   contournement de `function/builder.rs:421-423` disparaît, et la
   mémoire `for_of_induction_localid_holes` se ferme.
7. **C16** — `HirBlock::exit` + `HirBlockExit`.
   `axle_hir::control_flow::block_terminates` devient une projection ; les
   14 appelants ne changent pas de code mais cessent de re-marcher.
8. **C7** — `HirFunction::origin` + `FunctionOrigin`, et
   `hir_checks::harness::for_each_authored_function`. Ferme aussi C32
   (l'heuristique de nom de `trait_conformance`).

*Vert quand* : `tests/invariants.rs` gagne
`every_pushed_function_carries_a_non_default_origin_when_synthesised` et
`no_local_id_referenced_by_hir_is_absent_from_locals`, et les deux
passent.

### Phase 3 — un seul résolveur par question

9. **C4** — `BuiltinGeneric` : deux tables → une, et
   `builtin_generic_wrapper_desync` retirée du catalogue.
10. **C20** — `split_receiver` : six copies → une ; le `debug_assert!`
    de `builder.rs:387` devient un diagnostic.
11. **C13** — `ChainVerdict` + `util/base_chain.rs` : cinq marches de
    chaîne → une, et cinq portes silencieuses → un diagnostic.
12. **C26** — un seul résolveur de constructeur (`ownership_facts`) ;
    `axle_hir::program::call_resolve::resolve_ctor_fid` supprimé.
13. **C8** — `hir_shared/exception_facts.rs` : la chaîne d'ancêtres
    construite une fois ; `check_throw` reçoit le `HirThrowStmt` et lit
    `thrown_class`.

*Vert quand* : le nombre de `_ =>` en production dans `hir_builder` a
baissé (mesure : 165 aujourd'hui), et aucun diagnostic existant n'a changé
de code ni de span.

### Phase 4 — les faits d'appel et de motif

14. **C1** — `HirPattern::Unsupported(UnsupportedPattern, Span)` +
    le bras dans `unsupported_features.rs` ; `error/msg/pattern.rs`
    supprimé ; le site codegen `match_expr.rs:194` devient un
    `internal_err` (le compteur de
    `check_unsupported_in_codegen.sh` baisse de un).
15. **C27** — `HirCallExpr::{receiver, origin}` + `ReceiverKind` ; les
    sept redérivations de `is_static_method()` basculent, dont trois dans
    `axle_lsp`.
16. **C2** — `MethodVisibility` + `IntrinsicReceiver` ; les huit
    dérivations par l'orthographe disparaissent.

*Vert quand* : `check_unsupported_in_codegen.sh` accepte le nouveau
plafond, et l'LSP (hover / signature-help / completion) reste identique
sur le corpus `tests/programs/`.

### Phase 5 — la structure

17. **C30** — `hir_checks/dataflow/` : le moteur de treillis générique ;
    `definite_assignment`, `ctor_field_init`, `double_await` le
    consomment. Le test différentiel de C30 passe au vert.
18. **C21** — `lower_into_current_scope` : un seul walk de corps, E0021
    uniforme.
19. **C31** — `make_error` / `make_error_typed` ; les 63 sites choisissent,
    et le watchdog `check_no_unit_typed_error_node.sh` (avec ses deux
    fixtures) verrouille.
20. **C15** — `IntRange` → `axle_sema_kernel::interval::Interval` ; les
    sept `checked_*` disparaissent. Les tests de `bounds/` qui encodaient
    une limitation `i64` sont mis à jour avec leur justification écrite.
21. **C28 + C29** — la synthèse stdlib devient idempotente (id réservé
    avant descente) et bornée ; `push_method_slot` remplace les quatre
    politiques d'échec divergentes.

### Phase 6 — découpages CONV-017 et hygiène

22. `hir_checks/flow/definite_assignment/mod.rs` (450, **au cap**) et
    `hir_builder/types/mod.rs` (450, **au cap**) : découpage par
    taxonomie selon les arborescences de la section précédente. Les deux
    sont à zéro marge — le prochain ajout les fait basculer.
23. `hir_checks/exception_check.rs` (442) et
    `hir_builder/tables.rs` (446) : marge de 4 et 8 lignes.
24. **C5** — `pretty::type_name` lit par index ; le commentaire faux est
    remplacé par la citation de `push_type`. La migration
    `types: Vec<HirTypeDef>` est **portée au ledger `axle_hir`**, hors de
    cette tranche.
25. **C6** — `numeric_rank` déplacé dans
    `axle_hir::ty::classify` ; le `match` remplace les deux `unwrap_or`.
26. **C9** — `is_assignable` devient `#[cfg(test)] pub(crate)`.
27. **C10** — `AssignContext` gagne `CollectionElement` et
    `ComparisonOperand`.

### Phase 7 — la couverture

28. Les tests des dix-sept fichiers non testés (C19), en commençant par
    les quatre les plus décisionnels : `function/builder.rs`,
    `pipeline/orchestrate.rs`, `passes/preregister_ids.rs`,
    `passes/preregister_signatures.rs`.
29. Les trois tests décoratifs remplacés (C19) : les neuf tests
    `synth_dtor` reconstruits sur un HIR `id == index`,
    `stmt/block.rs:177-199` réécrit contre `block::convert`,
    `EXPECTED_ORDER` exporté depuis la table au lieu d'être re-frappé.
30. **C34** — les cinq tests de E0709 + son sample.

---

## Hors périmètre / décidé

**Hors de cette tranche, à porter ailleurs.**

- **`HirProgram::types: Vec<(TypeId, HirTypeDef)>` → `Vec<HirTypeDef>`.**
  L'identité est déjà l'index (C5) ; la stocker à côté est une seconde
  source de vérité. La migration est mécanique mais touche `axle_hir`,
  `axle_codegen`, `axle_lsp` — elle appartient au ledger racine, pas ici.
- **`TypeProvenance` sur `HirTypeDef::Class`/`Exception`** (le fait qui
  ferme l'incohérence ABI de la « classe native sans champ », où quatre
  points de décision donnent quatre réponses). Le champ vit dans
  `axle_hir` et ses lecteurs sont majoritairement dans `axle_codegen` :
  à coordonner avec le §P2 du ledger racine, qui liste déjà
  `self_abi: SelfAbiKind` sur `HirFunction`. **Les deux propositions
  décrivent le même fait** — ne pas les implémenter séparément.
- **`SelfAbi` sur `HirParameter`** — même remarque : c'est la ligne
  « ABI du `self` natif » du §P2 du ledger racine, vue depuis le site
  d'écriture (`stdlib_class/register.rs:31-35`,
  `stdlib_class/native_fn.rs:37-42`) plutôt que depuis le site de
  redérivation (`functions/declare.rs:132`). **Une seule implémentation.**
- **`HirNodeId` comme clé de table** — le §P1 du ledger racine
  (`div_guard_safe`, `discharged_faults`, `call_site_unwind_cleanups`).
  Rien à ajouter depuis cette tranche.
- **Les annotations partagées parser↔sema** (`link_name`, `fast`,
  `strict`, `noalias`, `vectorize`) — quatre orthographes sans source
  unique, dont deux vivent dans `axle_parser`. Le fichier hôte proposé
  (`axle_common::abi::annotation`) est correct, mais la migration touche
  la tranche parser.

**Décidé, ne pas rouvrir.**

- **Les labels littéraux de `checks_schedule.rs`** ne sont pas une
  violation de CONV-005. Le contrat du kernel
  (`crates/2-sema/axle_sema_kernel/src/pass.rs:10-11`) dit explicitement
  que le label *est* l'id, précisément pour qu'il n'y ait pas d'énum
  parallèle à tenir en phase. Seul `EXPECTED_ORDER` (`:162-181`) est en
  cause, comme seconde frappe.
- **`type_is_throwable`'s `None => true`**
  (`hir_checks/exception_check.rs:315`) : la politique est nommée dans le
  commentaire, avec le sens du défaut. Ce n'est pas le défaut qui pose
  problème mais le partage de la fonction entre deux appelants aux besoins
  opposés (voir C35). Ne pas « corriger » le `None => true`.
- **`ownership/flow/` reste un quatrième cas de dataflow** (C30) : son
  treillis est une carte d'états par binding, pas un ensemble. Le forcer
  dans le moteur générique le déformerait. À documenter comme exception
  légitime, pas à unifier.
- **`test_trait_default_grafts_even_when_base_class_provides_method`**
  (`type_def/trait_default.rs:551-576`) : test-monument qui verrouille un
  comportement que son doc qualifie de bug. À conserver tel quel ;
  l'anomalie sous-jacente (`ClassDecl::base_class` toujours `None` pour
  `class C : Base, Trait`) est une dette à ouvrir séparément, pas à
  corriger en passant.
- **`instantiate::DepthGuard`** (RAII, décrément sur tous les chemins de
  sortie y compris panic) est correct. C'est `synthesize` qui manque de
  garde (C28), pas lui.

**Confirmations du ledger racine, depuis cette tranche.**

- `HirFunction::is_program_entry()` a bien remplacé toutes les
  comparaisons `f.name == "main"` **dans cette tranche** (le seul résidu
  y est un test, `function/mod.rs:422,424`). Deux résidus subsistent hors
  tranche : `hir_checks/main_present.rs:22` (dans la tranche, à corriger —
  il compare `f.name != "main"` alors qu'`async_check.rs:31` importe déjà
  `fn_name::MAIN`) et
  `hir_analyses/relational/interproc_fault/mod.rs:190`.
- Le §P4 (« un seul prouveur de non-négativité, trois aujourd'hui ») est
  en réalité **à quatre** : le domaine d'intervalles de
  `hir_builder/bounds/` (C15) est le quatrième, et le seul qui tourne
  avant les checks.

