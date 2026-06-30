# Contrat sema↔codegen — Layout des types

**Date:** 2026-06-29
**Lens:** CONTRACT for TYPE → LLVM LAYOUT. sema résout les types HIR (classes, enums, arrays, tuples, nullable, vec) ; codegen mappe chaque type à un type LLVM et calcule les offsets de champ / élément. On vérifie que le layout que **codegen calcule** correspond à ce que **sema a supposé** (tailles, alignement, ordre des champs, discriminant+payload d'enum, géométrie de header), qu'il y a **UNE seule source** de taille/layout (pas de recalcul sema-vs-codegen), et que **chaque variant `HirType` a un mapping total**. Matrice de couverture : variant `HirType` → type LLVM → règle d'offset.

---

## Résumé

Le contrat type→layout est, dans l'ensemble, **sain et bien gouverné**. Les invariants structurants tiennent :

1. **Séparation logique/physique des offsets de champ.** Sema ne raisonne **jamais** en offsets d'octets : `FieldLayoutEntry` (sema) ne porte que `name / ty / visibility / is_readonly` (aucun offset), et `HirFieldExpr.index` est un index **logique** 0-based en ordre de déclaration aplati base→dérivée. La traduction logique→physique (shift du header RTTI) est **propriétaire unique** de `rtti_tag.rs::phys_field_index`. Pas de drift d'offset.
2. **Layout d'enum à source unique.** Le payload d'enum (union inline) tire son layout des **types de champs déclarés** (`HirTypeDef::Enum.variants[i].fields`) côté écriture (`enum_ctor`) **et** côté lecture (`match_enum`), via le même `variant_index` stampé par sema. La taille de l'union est calculée **une seule fois**, dans codegen, via `TargetData` — sema ne la suppose jamais (enum = type valeur, jamais routé en alloc).
3. **Une seule passe de taille pour le routing.** `HirType::storage_size_bytes()` (L1) ne renvoie `Some` que pour les scalaires (1/2/4/8 octets), valeurs qui **coïncident prouvablement** avec le mapping LLVM (`Char`→4=i32, `Bool`→1=i8-en-array). Pour tout composite, elle renvoie `None` et le routing alloc défère — pas de double calcul de taille divergent.
4. **Prédicats de layout partagés en L1.** `is_tagged_nullable_inner` (le choix `{i1,T}` vs pointeur pour `Nullable`) vit dans `axle_hir::ty::classify` (L1), donc sema et codegen lisent le **même** prédicat. `class_is_throwable` est un fait stampé sur `HirProgram` (sema), lu par codegen.
5. **Mapping total.** `HirTypeMapper::map` couvre tous les variants `HirType` (match exhaustif, arm `Error` → `internal_err`, `TypeParam` → i8 placeholder). Aucun variant non mappé.

Aucun **S1 confirmé** (mismatch de layout / GEP / corruption). Les findings sont des **trous de contrat à confirmer** (alias non transparents, `HeapWeak` de handle-class hors de l'arm i64, edge de re-déclaration de `message`) et une **dérive documentaire** (référence rustdoc cassée vers un mapper AST supprimé). Le canal de drift le plus structurel — deux mappers de types (AST + HIR) — **n'existe plus** : `crate::types::TypeMapper` a été supprimé et seul `HirTypeMapper` subsiste, ce qui est exactement la cible R-06 (« codegen lit le HIR »).

---

## Matrice de couverture

`HirType` variant → type LLVM (`HirTypeMapper::map`, `types.rs`) → règle d'offset / layout. Source de vérité layout en **gras**.

| `HirType` | Type LLVM | Offset / layout | Source unique | Note |
|---|---|---|---|---|
| `I8/I16/I32/I64` | `iN` | scalaire | `map` | size = `storage_size_bytes` (1/2/4/8) ✓ |
| `F32/F64` | `float/double` | scalaire | `map` | ✓ |
| `Bool` | `i1` (SSA) / `i8` (slot array) | scalaire | `map` + `array_elem_storage_type` | widen i1↔i8 au bord array (`array_storage.rs`) ✓ |
| `Char` | `i32` | scalaire | `map` | `storage_size_bytes`=4 ✓ |
| `String` | opaque `ptr` | header `i64 len` à `ptr - STRING_HEADER_SIZE` | `map` + `limits::STRING_HEADER_SIZE` | header géré runtime ; valeur = 1 ptr (pas `{ptr,len}`) ✓ |
| `Unit` | `i8` (valeur) / `void` (retour fn) | size-1 | `map` + `function_type` | distinct du `void` sentinel ✓ |
| `HeapOwned/HeapShared/Borrow/Nullable<T>` | opaque `ptr` | pointeur | `map` (arm 185-190) | sauf inner = stdlib-handle → `i64` (166-171) |
| `HeapWeak<T>` | opaque `ptr` | pointeur | `map` (arm 185-190) | **F2 : absent de l'arm i64 handle** |
| `ArenaRef<T,_>` | opaque `ptr` (ou `i64` si handle) | pointeur | `map` (169-171, 185-190) | ✓ |
| `Ptr(_)` | opaque `ptr` | pointeur | `map` (195) | `ptr` et `ptr<T>` collapsent ✓ |
| `Nullable<scalar>` | `{ i1 present, T value }` | struct 2-champs | `map` (179-184) + `is_tagged_nullable_inner` (L1) | prédicat partagé sema/codegen ✓ |
| `Array{elem, Static(N)}` | `[N x storage(elem)]` | `[i,j]` GEP, elem-type au site | `map` (218-222) + `array_elem_storage_type` | `Bool`→`[N x i8]` ✓ |
| `Array{elem, Dynamic}` | opaque `ptr` | ptr vers header+data | `map` (234) | éviter `[0 x T]` (corromprait le slot suivant) ✓ |
| `Tuple([T..])` | `{ T1, T2, … }` anon | `extractvalue`/`struct_gep` index direct | `map` (236-245) | pas de widen Bool (≠ array) ✓ |
| `User(id)` = **Struct** | named struct, body = champs en ordre | logique = physique (1:1) | `decl_types::map_field_types` | ordre préservé ✓ |
| `User(id)` = **Class (normale)** | named struct, **`__type_id:i32` en tête (idx 0)** | physique = logique + `CLASS_HEADER_SLOTS(1)` | `decl_types` + **`rtti_tag::phys_field_index`** | shift propriétaire unique ✓ |
| `User(id)` = **Class (throwable)** | named struct, tag **trailing** | logique = physique ; `message` doit rester idx 0 | `decl_types` + `rtti_tag` | ABI `message@0` ; **F3 edge** |
| `User(id)` = **Trait** | opaque `ptr` (struct sans body) | pointeur vers objet concret | `map` (210-211) + `trait_type_ids` | pas de fat-pointer ✓ |
| `User(id)` = **Enum** payload-free | `{ iN }` | tag bare iN | `decl_types::enum_body` | backing stampé sema ✓ |
| `User(id)` = **Enum** payload-bearing | `{ iN tag, [K x iA] storage }` | payload via GEP du struct-variant ; union sizée `TargetData` | **`decl_types::enum_body` + `enum_ctor`/`match_enum` (types déclarés)** | une source layout ✓ |
| `User(id)` = **Alias** | named struct `{ map(target) }` | wrapper 1-champ | `decl_types` (85) | **F1 : `map` ne résout PAS l'alias → opaque newtype, pas transparent** |
| `User(id)` stdlib handle | `i64` | raw ptr registre | `map` (203-204) + `stdlib_handle_classes` | short-circuit du cache struct ✓ |
| `Range<T>` | `{ T start, T end, i1 inclusive }` | struct 3-champs | `map` (270-276) | ✓ |
| `Task<T>/Future<T>` | `i64` | handle | `map` (266) | thread/coro handle ✓ |
| `Function(sig)` | opaque `ptr` | fn-pointer carrier | `map` (277) | ✓ |
| `Vec{elem,lanes}` | `<lanes x elem>` | SIMD | `map` (252-261) | rejette elem non-scalaire ✓ |
| `TypeParam(_)` | `i8` placeholder | template body | `map` (293) | monomorphisé au call-site ✓ |
| `Error` | — | `internal_err` | `map` (281-283) | sema doit l'avoir éliminé ✓ |

**Param ABI** (`param_abi_type`, 310-336) : `Array{Static}` et `User(class/trait)` non-handle → opaque `ptr` (jamais by-value). Décision lue depuis la variante `HirTypeDef` stampée — pas une re-dérivation de forme.

---

## Findings

### F1 — Type alias : `User(alias_id)` n'est PAS résolu vers sa cible (non transparent) — la doc affirme le contraire — S3 (à confirmer)
`tables.rs:442-448` (`resolve_user_type_in`) résout tout nom non-classe vers `HirType::User(id)`. Un `type Word = i32;` utilisé comme `Word` devient donc `User(alias_id)`, **pas** `HirType::I32`. Côté codegen, `HirTypeMapper::map` (`types.rs:197-217`) sur `User(alias_id)` fait un simple lookup `user_types.get` → le named struct dont le body a été posé par `decl_types.rs:85` à `vec![map(target)]`, soit `{ i32 }`. **L'alias est donc un newtype opaque à 1 champ, pas un alias transparent.**

- Le commentaire de `decl_types.rs:60-62` affirme : *« `Alias` wraps its resolved target … even though `types::map` resolves the alias directly »*. C'est **faux** : `map` ne déplie jamais l'alias (aucun arm `Alias` dans `map`). Doc-mensonge (CONV-031 / CONV-035).
- **Pas de corruption mémoire** : un struct LLVM mono-champ `{T}` est layout-équivalent (même size/align) au `T` nu, donc un `store`/`load` reste sain en largeur.
- **Mais** : (a) la transparence sémantique est cassée — `w + 1` verrait un type `User`, vraisemblablement rejeté par les checks sema (newtype, pas alias) ; (b) à un bord ABI où la métadonnée round-trip distingue `{T}` de `T`, divergence possible. Aucun sample `tests/samples/**` n'exerce un type alias — feature **non testée end-to-end**.
- À confirmer : si les alias sont rejetés/inutilisés ailleurs (auquel cas le body `{target}` de `decl_types` et l'arm `Alias` sont du code défensif mort, et le commentaire reste à corriger), ou s'ils sont réellement atteignables (auquel cas la non-transparence est un trou de contrat).

### F2 — `HeapWeak<User(handle_class)>` tombe dans l'arm pointeur, pas dans l'arm `i64` handle — width mismatch potentiel — S2 (à confirmer)
`types.rs:166` :
```
HeapOwned(inner) | HeapShared(inner) | Borrow(inner) | Nullable(inner)
    if matches!(inner.as_ref(), User(id) if stdlib_handle_classes.contains(&id.0)) => i64
```
L'arm liste `HeapOwned/HeapShared/Borrow/Nullable` mais **omet `HeapWeak`**. `ArenaRef` est rattrapé séparément (169-171). Du coup `HeapWeak(User(handle))` retombe sur l'arm générique (185-190) → opaque `ptr`, alors que le `User(handle)` nu côté user (via `stdlib_class::synthesize` qui skippe `class_type_ids`) lowering en `i64` (203-204). C'est **exactement** le scénario que le long commentaire 152-165 décrit comme corrupteur de pile (« metadata-side `HeapOwned(User(Path))` → ptr vs user-side bare `User(Path)` → i64 — return/alloca width mismatch »), mais pour la variante `Weak`.

- À confirmer : reachabilité. Existe-t-il un `Weak<HandleClass>` dans la métadonnée stdlib (`stdlib_meta.bin`) ? Si une classe-handle peut figurer dans un `Weak<…>` de signature stdlib, le mismatch i64/ptr est un S1 latent. Si `Weak` n'enveloppe jamais une classe-handle, c'est un trou défensif (ajouter `HeapWeak` à l'arm par cohérence, coût nul).
- Remède proposé (à valider par @dev) : ajouter `HeapWeak(inner)` à la liste de l'arm 166, alignant les 4→5 wrappers sur l'arm générique 185-190 qui, lui, **inclut** `HeapWeak`.

### F3 — Re-déclaration de `message` dans une sous-classe throwable peut déplacer `message` hors de l'index physique 0 — la doc surévalue la garantie — S3 (à confirmer)
ABI : `throw.rs:21` `const _: () = assert!(EXCEPTION_MESSAGE_FIELD_INDEX == 0)` et `throw.rs:146-150` chargent `message` par un **load nu** (offset 0, pas de GEP). Une classe throwable a donc besoin que `message` soit le **champ physique 0** (tag trailing, pas de header — `rtti_tag.rs:42-44`).

`layout.rs:47-68` (`flatten_inherited_layout`) aplatit base→dérivée : il **filtre** les champs de base re-déclarés puis **append** tous les champs *own* après les champs de base non-shadowés. Conséquence : si une sous-classe **re-déclare** `message`, l'entrée de base est supprimée et le `message` *own* se place dans la région *own* — à la position qu'il occupe dans l'ordre de déclaration de la sous-classe. S'il n'est pas déclaré en premier (`exception E { line:i32; message:string }`), `message` se retrouve en index ≥1 → le load nu de `throw.rs:150` lirait `line`, pas `message`.

- Le commentaire `layout.rs:13-15` / `class.rs:42-44` affirme : *« keeping an inherited `message` at the single stable offset … even when a subclass re-declares it »*. La garantie ne tient que si `message` n'est **pas** re-déclaré (il reste alors en tête, position de base), **ou** s'il est re-déclaré en première position. Le commentaire est plus fort que le code.
- À confirmer : sema autorise-t-il une sous-classe d'exception à re-déclarer `message` et à le faire précéder d'un autre champ own ? `synthesize.rs:53-77` montre que pour les classes synthétisées, `message` est maintenu en tête par construction. Pour une `exception` **utilisateur** dérivant `Exception`, la base prépend `message` en index 0 et les champs own suivent — sain tant qu'il n'y a pas re-déclaration. Edge étroit, vraisemblablement non atteignable, mais le commentaire devrait être corrigé (CONV-035) ou un check sema devrait interdire la re-déclaration de `message` sur une throwable.

### F4 — Référence rustdoc cassée vers un mapper AST supprimé + narration historique — S3 (CONV-036 / CONV-031)
`types.rs:3` : `//! Distinct from [\`crate::types::TypeMapper\`], which consumes [\`axle_ast::AxleType\`]`. Le module `crate::types` **n'existe plus** dans `axle_codegen` (cf. `lib.rs` mod-decls : `abi_resolver, binary, bitcode_link, compiler, config, error, hir_codegen, labels, post_link, target, tests` — aucun `types`). `git grep "struct TypeMapper"` ne trouve rien. L'unique mapper est `HirTypeMapper`.

- Lien intra-doc cassé → casse `cargo doc` et envoie un lecteur (humain/LLM) nulle part (CONV-036 : « file references point to existing targets »).
- La phrase `//! LLVM types emitted here follow the same layout conventions so the two paths are binary-compatible where they overlap` est une narration d'un état révolu (deux chemins de mapping) — CONV-031 (description timeless de l'état courant). Or l'**absence** de second mapper est précisément la bonne propriété (R-06). Le `//!` devrait être réécrit pour décrire l'unique mapper HIR sans référence au mapper AST disparu.
- C'est aussi une **bonne nouvelle structurelle** : le canal de drift « deux autorités de layout (AST + HIR) » est fermé.

### F5 — `enum_body` reconstruit un `TargetData` à partir de la chaîne data-layout à chaque appel — S4 (debt)
`decl_types.rs:104-105` :
```
let dl = cg.mcg.module.get_data_layout();
let td = inkwell::targets::TargetData::create(dl.as_str().to_string_lossy().as_ref());
```
Parse + crée un `TargetData` neuf **par enum payload-bearing** (et l'objet n'est pas explicitement `dispose`). C'est **la seule** source de taille d'union (bon pour le SSOT), mais re-parser la chaîne DL à chaque enum est inutile. Suggestion : mémoïser le `TargetData` sur `ModuleCg` (un par module). Aucun impact correction layout — purement debt/perf.

---

## Canaux de drift

| Canal | Statut | Détail |
|---|---|---|
| **Deux mappers de types (AST `AxleType` + HIR)** | **Fermé** | `crate::types::TypeMapper` supprimé ; seul `HirTypeMapper` subsiste (`types.rs`). Reste une **référence doc fantôme** (F4). |
| **Offset de champ logique (sema) vs physique (codegen)** | **Sain** | Sema = index logique (aucun offset d'octet dans `FieldLayoutEntry`) ; codegen = `phys_field_index` (shift header), **propriétaire unique** (`rtti_tag.rs:72`). Lu par `field.rs:34`, `safe_field` (126), `assignment`. |
| **Layout payload d'enum (écriture vs lecture)** | **Sain** | `enum_ctor`/`build_enum_value` et `match_enum::variant_field_llvm_types` dérivent le même `variant_st` des **types déclarés** par `variant_index` stampé. Test `test_enum_ctor_selects_layout_by_index_not_discriminant` verrouille la symétrie. |
| **Taille élément array : sema routing vs LLVM** | **Sain** | `storage_size_bytes` (L1) ne route que les scalaires, dont la taille **coïncide** avec le mapping LLVM. Composites → `None` → défère. Pas de double calcul divergent. |
| **Présence du header RTTI (class normale vs throwable)** | **Sain** | `class_has_rtti_header` (= class ∧ ¬throwable) lu **et** par `decl_types` (insertion du tag) **et** par `phys_field_index`/`tag_slot_index` (shift + read/write tag) — un seul prédicat, `class_is_throwable` stampé sema. |
| **Représentation `Nullable` tagué vs pointeur** | **Sain** | `is_tagged_nullable_inner` en L1 (`classify.rs:289`), partagé sema/codegen. |
| **Identité de type d'exception cross-module** | **Géré** | `throw.rs:99-101` route les exceptions stdlib via `axle_native_throw(name, …)` (registre name→id runtime) ; `type_id` n'est jamais lu de l'objet pour le throw → le tag trailing physique n'a pas à être à offset 8, seul `message@0` compte. |
| **Taille union enum (sema suppose ?)** | **Sain** | Calculée **une seule fois** dans codegen via `TargetData` (enum = valeur, jamais routé alloc) ; sema ne suppose aucune taille d'enum. F5 = re-parse inutile, pas un drift. |
| **Alias transparent (sema résout-il ? codegen résout-il ?)** | **Incohérent (F1)** | Sema → `User(alias_id)` ; codegen → struct `{target}`. Aucun ne déplie vers `target`. Doc affirme que `map` déplie. Layout-équivalent (mono-champ) mais non transparent. |
| **`HeapWeak<handle>` width** | **Trou potentiel (F2)** | Arm i64 omet `HeapWeak` ; arm générique le rattrape en `ptr` → divergence i64/ptr possible vs `User(handle)` nu. |

---

## Synthèse priorisée

| # | Sévérité | Finding | Action proposée (hors-périmètre : aucune édition ici) |
|---|---|---|---|
| F2 | **S2** (à confirmer reachability) | `HeapWeak<User(handle)>` → `ptr` au lieu de `i64` ; mismatch de largeur vs `User(handle)` nu (le scénario décrit corrupteur de pile par le commentaire 152-165) | Confirmer si `Weak<HandleClass>` apparaît en métadonnée stdlib ; si oui ajouter `HeapWeak` à l'arm `types.rs:166`. Coût nul, cohérence avec l'arm 185-190. |
| F1 | **S3** (à confirmer) | Type alias = newtype opaque `{target}`, pas alias transparent ; doc `decl_types.rs:60-62` affirme faussement que `map` déplie l'alias | Décider : feature réelle (résoudre `User(alias)`→`target` dans sema ou dans `map`) vs code mort (corriger la doc + retirer l'arm `Alias`). Ajouter un sample. Pas de risque mémoire (mono-champ layout-équiv). |
| F3 | **S3** (à confirmer) | Re-déclaration de `message` sur une sous-classe throwable peut le sortir de l'index physique 0 → load nu `throw.rs:150` lit le mauvais champ | Confirmer reachability ; soit interdire la re-déclaration de `message` sur throwable (check sema), soit corriger le commentaire `layout.rs:13-15`/`class.rs:42-44` qui surévalue la garantie. |
| F4 | **S3** | Lien rustdoc cassé `[crate::types::TypeMapper]` (module supprimé) + narration historique dans `types.rs:3` | Réécrire le `//!` de `types.rs` : décrire l'unique `HirTypeMapper` au présent, sans référence au mapper AST disparu (CONV-031/036). |
| F5 | **S4** | `enum_body` re-crée un `TargetData` par enum (`decl_types.rs:104-105`) | Mémoïser un `TargetData` par module sur `ModuleCg`. Debt/perf, zéro impact layout. |

**Verdict global.** Le contrat type→layout respecte « sema decides, codegen transcribes » : sema stampe les faits structurels (backing/discriminants d'enum, ordre de champ aplati, `class_is_throwable`, types de champ déclarés) et codegen détient l'unique calcul de layout physique (offsets, header shift, taille d'union, mapping LLVM). Aucun recalcul sema-vs-codegen de taille/offset divergent n'a été trouvé sur les chemins atteignables. Les trois trous (F1-F3) sont des **edges peu ou pas testés** dont deux dépendent d'une reachability à confirmer ; F4 ferme proprement, côté doc, l'ancien canal « deux mappers ».
