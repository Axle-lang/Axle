# Codegen bugs — Aggregats struct/tuple

**Date:** 2026-06-29
**Lens:** Deep bug hunt + responsabilités mal placées dans le codegen des agrégats objet (struct/tuple/enum). Cible : erreurs d'offset GEP de champ, initialisation partielle (un champ jamais stocké → lecture de garbage/null), mauvais alignement, re-dérivation de layout (devrait lire le layout sema), gestion de `this`/self à l'init membre, init du pointeur RTTI/vtable, tout champ non initialisé sur un slot de type pointeur.

**Scope audité :**
- `crates/axle_codegen/src/hir_codegen/aggregates/mod.rs`
- `crates/axle_codegen/src/hir_codegen/aggregates/tuple.rs`
- `crates/axle_codegen/src/hir_codegen/mem/field.rs`

**Fichiers de contexte lus (corroboration, hors scope strict) :**
- `aggregates/enum_ctor.rs`, `aggregates/array/init.rs`, `mem/struct_init.rs`, `mem/index/field_gep.rs`, `rtti_tag.rs`, `decl_types.rs`, `alloc/stack.rs`, `expr/match_enum.rs`, `expr/dispatcher.rs`
- `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs`, `hir_builder/passes/field_layouts.rs`
- docs : `codegen/lowering/memory.md`, `codegen/types/type-mapping.md`

---

## Résumé

Les trois fichiers du scope sont **sains sur leur cœur de métier** : pas de `.unwrap()` / `panic!` / `Span::dummy()` en production, l'`unsafe` de `array/init.rs` porte un `// SAFETY:` concret (CONV-030), les offsets de champ passent tous par le point unique `phys_field_index` (header RTTI géré une seule fois, `rtti_tag.rs`), et les GEP de champ transitent par le cache CSE `cached_struct_field_gep`. Le chemin `tuple_init` / `tuple_access` est correct (alloca + store par slot + load ; lecture par `extractvalue`).

Le danger n'est **pas** dans le code de ces fichiers pris isolément — il est aux **frontières de responsabilité** qu'ils touchent :

1. **F1 (S2, à confirmer) — `StructInit` ne stampe jamais le tag `__type_id`.** Le codegen `mem/struct_init.rs` anticipe explicitement une cible *classe* (il appelle `phys_field_index`, qui ne décale que pour une header-class) et zéro-remplit le slot de tag via `emit_memset_zero`, **mais n'appelle jamais `stamp_tag`**. Côté sema, `allocation::struct_init` résout la cible du littéral `Name { … }` sans garde struct-vs-classe. Si une classe atteint ce chemin, son `__type_id` reste à **0** (le sentinelle TypeId(0) « unresolved/Object », CONV-025) → `x is T` et le dispatch de trait lisent le mauvais tag → mauvaise dispatch / corruption RTTI **silencieuse**.

2. **F2 (S3) — initialisation partielle : un champ pointeur omis devient null.** `allocation::struct_init` (sema) n'exige pas tous les champs ; un champ absent disparaît simplement du HIR. Le codegen memset à zéro → un champ pointeur omis (`string`, `own T`, `Shared<T>`) lit **null**, que Axle traite comme invalide (memory.md). Sema n'a jamais prouvé non-null : il a juste zéro-rempli. Déref ultérieur → segfault.

3. **F3 (S3) — re-dérivation du layout des variantes d'enum à TROIS endroits** (drift CONV-001 en germe).

4. **F4 (S3) — conversions inkwell non vérifiées** (`into_struct_value` / `into_struct_type` / `into_array_type`) = panics latents du compilateur sans diagnostic (esprit CONV-023).

Aucune des findings n'est une corruption d'offset GEP *actuelle* sur le chemin nominal ; ce sont des **canaux de drift / d'init incomplète** qui miscompilent dès qu'une condition amont (cible classe, champ omis, divergence de layout) se présente.

---

## Findings

### F1 — `struct_init` ne stampe pas le `__type_id` ; une classe en `StructInit` reçoit tag 0  — **S2 (à confirmer la reachability)**

**Sites :**
- `crates/axle_codegen/src/hir_codegen/mem/struct_init.rs:22` — `cg.emit_memset_zero(alloca, st)?;` zéro-remplit **toute** la struct, tag inclus.
- `crates/axle_codegen/src/hir_codegen/mem/struct_init.rs:27` — `let idx = cg.phys_field_index(ty, f.index);` — décale au-delà du header `__type_id` **uniquement pour une header-class** (`rtti_tag.rs:72`). Appeler `phys_field_index` ici n'a de sens que si `ty` peut être une classe.
- **Manque** : aucun `cg.stamp_tag(st, alloca, ty)` (cf. `rtti_tag.rs:100`) — contrairement au chemin d'allocation (`alloc::heap::stamp_type_id`).
- `crates/axle_codegen/src/hir_codegen/alloc/stack.rs:122` — `emit_memset_zero` fait `build_store(ptr, st.const_zero())`, donc le slot de tag part bien à 0.
- `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs:347-396` — `struct_init` sema : `lookup_type_or_err(name)` rend **n'importe quel** TypeId ; le layout est lu dans `field_layouts` (`:365`) **sans** vérifier struct vs classe.
- `crates/axle_sema/src/hir_builder/passes/field_layouts.rs:39-99` — `field_layouts` est peuplé pour les **classes** (`DeclarationKind::Class`). Donc `MyClass { … }` trouve son layout et produit un `StructInit(class_id)`.

**Conséquence :** une classe à header RTTI construite par littéral en accolades a `__type_id = 0`. `TypeId(0)` est le slot pré-seedé « unresolved/Object » (CONV-025). Tout `x is T`, downcast, ou appel de trait dispatché par tag lit 0 → mauvais type → GEP/vtable sur la mauvaise classe → corruption mémoire ou mauvaise méthode, **sans diagnostic**.

**Pourquoi « à confirmer » :** je n'ai trouvé **aucune** garde sema rejetant le littéral en accolades sur une classe (pas de E00xx « use `new C(...)` »). Le parser produit `ExpressionKind::StructInit { name, … }` pour toute syntaxe `Name { … }`. Si le parser ou une passe amont restreint cette syntaxe aux `struct`/record, F1 est défensif ; sinon, c'est une miscompilation atteignable.

**FIX :**
- (préféré, sema) Dans `allocation::struct_init`, si `ty_id` est une `HirTypeDef::Class`, émettre un diagnostic (« construire une classe via `new C(...)`, pas un littéral ») et ne pas produire de `StructInit` sur une classe.
- (défensif, codegen) Dans `mem/struct_init.rs`, après le memset : `if cg.class_has_rtti_header(ty) { cg.stamp_tag(st, alloca, ty)?; }` — réutilise le point unique de `rtti_tag.rs`, aucune re-dérivation.

---

### F2 — Champs omis dans un littéral struct → slot pointeur non-nullable laissé null  — **S3 (à confirmer absence de check de complétude)**

**Sites :**
- `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs:366-386` — la closure `filter_map` ne conserve que les champs **écrits** ; les noms inconnus émettent `field_not_found` (E0016) et sont droppés, mais **aucun** champ manquant n'est diagnostiqué. Un `Foo { a: 1 }` où `Foo` a aussi `b` produit un `StructInit` sans `b`.
- `crates/axle_codegen/src/hir_codegen/mem/struct_init.rs:22` — le memset rend `b` déterministe à **zéro/null** (donc pas du *garbage*), mais…
- `.claude/docs/codegen/lowering/memory.md` §"Null-pointer treatment" — Axle traite l'adresse 0 comme **invalide** ; le codegen ne pose jamais `null-pointer-is-valid` et s'appuie sur la discipline null de sema. Or ici sema n'a rien prouvé : il a laissé null.

**Conséquence :** un champ de type pointeur non-nullable (`string`, `own T`, `Shared<T>`, classe) omis dans le littéral lit null. Un accès eager ultérieur (`obj.b.method()`, ou un free de `b` au scope-exit via l'ownership) déréférence null → **segfault** du binaire généré, sans qu'aucune passe n'ait prouvé la non-nullité.

**Note de nuance :** le commentaire de `struct_init.rs:19-21` présente le memset comme une protection contre le garbage — il l'est, mais il **convertit un champ manquant en null silencieux** plutôt qu'en erreur. Pour un champ scalaire (`i32 = 0`) c'est bénin ; pour un slot pointeur c'est un déref invalide différé.

**Pourquoi « à confirmer » :** une passe de complétude de littéral struct peut exister ailleurs (hir_checks) que je n'ai pas localisée ; mon grep `missing_field|incomplete|all fields` n'a rien rendu côté littéral struct (seulement `ctor_init.rs`, qui couvre les **constructeurs**, pas les littéraux en accolades).

**FIX :** sema doit diagnostiquer les champs requis manquants d'un littéral en accolades (au minimum les champs de type pointeur non-nullable), avant que le codegen ne les zéro-remplisse. Si l'init zéro partielle est intentionnelle (sémantique « defaults »), elle doit être documentée et restreinte aux champs dont zéro est une valeur valide.

---

### F3 — Layout des variantes d'enum re-dérivé indépendamment à trois sites  — **S3 (drift CONV-001 en germe)**

**Sites (le même `cg.context.struct_type(&field_tys, false)` reconstruit depuis `HirTypeDef::Enum.variants[i].fields`) :**
- `crates/axle_codegen/src/hir_codegen/decl_types.rs:117` — `enum_body` : dimensionne/aligne l'union (`get_abi_size` / `get_abi_alignment`).
- `crates/axle_codegen/src/hir_codegen/aggregates/enum_ctor.rs:98` — `build_enum_value` : chemin **écriture** (GEP + store du payload) ; `declared_variant_field_types` (`:125-137`) relit `cg.hir.type_def(enum_ty)`.
- `crates/axle_codegen/src/hir_codegen/expr/match_enum.rs:72` — chemin **lecture** (GEP + load) ; `variant_field_llvm_types` (`:99-116`) relit `cg.hir.type_def(enum_ty)`.

**Conséquence :** les trois dérivent de la même source HIR, donc elles s'accordent **aujourd'hui**. Mais le layout LLVM de la variante (packing `false`, types de champs, ordre) est reconstruit **trois fois** au lieu d'être enregistré une fois. Toute divergence future (un site passe en `packed`, un site applique une widening de type de champ — cf. la widening Bool→i8 des tableaux qui n'existe **pas** pour ces champs) décale les offsets du payload **entre construction et match** → corruption silencieuse du payload. C'est exactement le canal de drift que CONV-001 verrouille (un fait de layout dérivé en codegen au lieu d'être stampé/lu une fois).

**Nuance CONV-001 :** ce n'est pas une violation *dure* — `declared_variant_field_types` / `variant_field_llvm_types` prennent un `TypeId` (pas un `&HirExpr`) et lisent une **structure déclarée**, pas un fait booléen re-dérivé. Le watchdog ne le voit pas. Mais l'esprit (un seul propriétaire du layout) est enfreint : le `HirTypeMapper` (seul lieu `HirType → BasicTypeEnum`, cf. type-mapping.md) devrait posséder le type struct de variante.

**FIX :** enregistrer le type struct de chaque variante une fois dans `HirTypeMapper` (ou exposer un `variant_struct_type(enum_ty, variant_index)` unique) et faire lire `decl_types` / `enum_ctor` / `match_enum` ce point unique — supprime les trois `struct_type(&field_tys, false)`.

---

### F4 — Conversions inkwell non vérifiées = panics latents du compilateur  — **S3 (esprit CONV-023)**

**Sites :**
- `crates/axle_codegen/src/hir_codegen/aggregates/tuple.rs:44` — `cg.lower_expr(base)?.into_struct_value()` : assertion inkwell qui **panique** si `base` ne lower pas en struct value.
- `crates/axle_codegen/src/hir_codegen/aggregates/tuple.rs:17` — `llvm_ty.into_struct_type()` : panique si `map(tuple_ty)` n'est pas une struct.
- `crates/axle_codegen/src/hir_codegen/aggregates/array/init.rs:22` — `llvm_ty.into_array_type()` : panique si `expr.ty` est un `Array { size: Dynamic }` (qui mappe vers un **pointeur**, cf. type-mapping.md) au lieu de `Static(N)`.

**Conséquence :** ces conversions sont des `unwrap` déguisés. Sema garantit aujourd'hui les formes (`TupleInit`/`TupleAccess` ⇒ tuple, `ArrayInit` ⇒ `Static(N)`), donc inatteignables sur le chemin nominal — mais un bug amont (ou un nouveau variant) ferait **paniquer le compilateur sans diagnostic**, et un unwind de panic peut traverser la frontière FFI inkwell. C'est l'esprit de CONV-023 (« no panic family in production »).

**FIX :** remplacer par un `match` qui retourne `internal_err(msg::…)` sur l'arm non-agrégat — p. ex. `let BasicTypeEnum::StructType(st) = llvm_ty else { return Err(internal_err(msg::…)); };`.

---

## Responsabilités mal placées

1. **`struct_init` (codegen) porte la moitié de la responsabilité « construire une classe ».** Il gère le décalage de header (`phys_field_index`) — donc il *sait* qu'une classe peut arriver — mais délègue implicitement le stamp du tag à `alloc::heap`, qui n'est jamais invoqué sur ce chemin. La construction d'objet est éclatée sur deux chemins (`new_expr` stampe ; `struct_init` ne stampe pas) **sans garde** garantissant que `struct_init` ne voit que des non-classes. Soit sema doit verrouiller la frontière (struct_init ⇒ struct only), soit codegen doit posséder le stamp pour les deux. (F1)

2. **Le layout des variantes d'enum n'a pas de propriétaire unique.** `decl_types` (dimensionnement), `enum_ctor` (écriture) et `match_enum` (lecture) reconstruisent chacun le type struct de variante. Cette responsabilité appartient au `HirTypeMapper`, seul lieu canonique `HirType → LLVM` (type-mapping.md). (F3)

3. **`enum_ctor::declared_variant_field_types` (`enum_ctor.rs:125`) reconstruit un layout en lisant `cg.hir.type_def`.** Le codegen reconstruit une structure de layout que le type mapper devrait fournir. Limite de l'esprit CONV-001 (lecture d'une structure déclarée, pas re-dérivation d'un fait booléen — donc pas une violation dure du watchdog), mais le *build* du type LLVM devrait vivre dans `types.rs`. (F3)

4. **`struct_init` (sema) décide de la complétude du littéral par omission.** La responsabilité « tous les champs requis sont présents » n'est portée nulle part sur le chemin littéral (elle l'est pour les ctors via `ctor_init.rs`, pas pour les accolades). Le codegen hérite alors d'un agrégat partiel et le zéro-remplit, masquant l'absence. (F2)

---

## Doublons

1. **`cg.context.struct_type(&field_tys, false)` depuis les champs de variante** : `decl_types.rs:117`, `enum_ctor.rs:98`, `match_enum.rs:72` — trois copies (F3).
2. **Lecture `cg.hir.type_def(enum_ty)` → `HirTypeDef::Enum { variants, .. }` + erreur `scoped_path_not_enum`** : `enum_ctor.rs:130` (`declared_variant_field_types`) et `match_enum.rs:104` (`variant_field_llvm_types`) — même walk, même erreur, dupliqué.
3. **`type_mapper.user_type(enum_ty.0).ok_or_else(scoped_path_not_enum)`** : `aggregates/mod.rs:77-81` (`wrap_enum_tag`) et `enum_ctor.rs:54-58` (`build_enum_value`) et `match_enum.rs:61-65` — résolution de la struct LLVM d'enum répétée trois fois (mineur, mais candidate à un helper `enum_struct_type(enum_ty)`).
4. **Pattern « memset zéro avant de populer »** : `struct_init.rs:22` et `enum_ctor.rs:72`, maintenu en parité **à la main** (commentaires croisés `matches struct_init's memset`). Asymétrie notable : `tuple_init` (`tuple.rs:10-32`) ne memset **pas** — il repose sur la couverture totale des champs (l'arité du tuple = nombre d'éléments). C'est correct aujourd'hui, mais c'est une invariant non capturée : si jamais un `TupleInit` partiel apparaissait, les slots non écrits seraient du garbage (pas même null). À documenter comme invariant explicite.

---

## Synthèse priorisée

| # | Sévérité | Fichier:ligne | Bug / risque | Fix |
|---|---|---|---|---|
| **F1** | **S2** (à confirmer) | `mem/struct_init.rs:22,27` (+ `allocation.rs:347` sema) | Une classe en `StructInit` → `__type_id = 0` (TypeId(0) sentinelle) → mauvaise dispatch RTTI/trait, silencieuse | Sema : rejeter le littéral accolades sur une classe ; **ou** codegen : `stamp_tag` après memset si `class_has_rtti_header` |
| **F2** | **S3** (à confirmer) | `allocation.rs:366` (sema) + `mem/struct_init.rs:22` | Champ pointeur omis → null dans un slot non-nullable → segfault différé | Sema : diagnostiquer les champs requis manquants du littéral |
| **F3** | **S3** | `decl_types.rs:117`, `enum_ctor.rs:98`, `match_enum.rs:72` | Layout de variante d'enum re-dérivé 3× → drift d'offset payload si divergence | Enregistrer le type struct de variante une fois dans `HirTypeMapper` |
| **F4** | **S3** | `tuple.rs:17,44`, `array/init.rs:22` | `into_struct_value/type` / `into_array_type` = panics latents du compilateur (esprit CONV-023) | `match` + `internal_err(msg::…)` sur l'arm non-agrégat |

**Verdict de couverture :** cœur du scope (tuple/field/struct GEP + offsets + header RTTI) **sain** sur le chemin nominal. Les quatre findings sont des **frontières de responsabilité** : init RTTI manquante (F1), complétude d'init non portée (F2), propriété de layout dispersée (F3), conversions non défensives (F4). F1 est la seule à risque S2 (miscompilation atteignable selon la garde parser/sema — à confirmer). Aucun `.unwrap()`/`panic!`/`Span::dummy()` de production dans les fichiers du scope ; l'`unsafe` est documenté.
