# Audit — `axle_codegen_kernel` : sûreté du moteur, moteurs manquants, et métadonnées LLVM

> Périmètre exclusif de cet agent. **Aucun** fichier sous `crates/`, `tools/`,
> `tests/` n'a été modifié — audit en lecture seule.
> Branche `enrichssment`, HEAD `c9e72ab85`, 2026-08-08.

---

## Périmètre & méthode

### Ce qui est audité ligne à ligne

| Zone | Fichiers | Lignes |
|---|---|---|
| `crates/3-codegen/axle_codegen_kernel/src/**` | 37 `.rs` | 7 755 (dont ~2 460 de tests) |
| `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/**` | 32 `.rs` | 6 391 |
| `axle_codegen` : `slot.rs` (180), `spill.rs` (33), `types.rs` (512), `array_storage.rs` (107), `nullable.rs` (124), `rtti_tag.rs` (137), `termination.rs` (57), `decl_types.rs` (182), `exit.rs` (240) | 9 `.rs` | 1 572 |
| Reste de `axle_codegen` | **uniquement** comme *call-sites* d'adoption du kernel | — |

### Méthode

1. Lecture intégrale des 21 modules de production du kernel.
2. Pour chaque API publique : quels invariants d'entrée sont *écrits*, lesquels
   sont *vérifiés*, lesquels sont seulement *espérés*. Sept cas dégénérés testés
   systématiquement : bloc déjà terminé, φ à zéro incoming, mismatch de type
   d'incoming, GEP hors borne statique, downcast impossible, largeur inattendue,
   module figé / alignement zéro.
3. Comptage exact des call-sites d'adoption par `grep` sur la forme **formatée
   par rustfmt** (une chaîne coupée sur 3 lignes ne se grep pas en une ligne —
   c'est exactement le bug historique de `check_no_burst_builder.sh`).
4. Revue de la surface métadonnées/attributs LLVM effectivement émise, croisée
   avec l'inventaire des faits déjà stampés par sema
   (`HirProgram` / `HirFunction` / `HirLocal` / `ParamAbiAttrs` / `LoadAbiAttrs`).

### Rappel du contrat R-09 (`check_l0_purity.sh`) — tenu

Le kernel ne dépend que de `inkwell` **+ `axle_common`**. Les deux seules
références `axle_common` sont :

- `builder/gep.rs:25` → `limits::{SHARED_SIZE_OFFSET, SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET}`
- `strength_reduce.rs:9` → re-export de `axle_common::strength_reduce::signed_magic_64`

Ce sont des **constantes de layout ABI** et une fonction de théorie des nombres,
pas des types de domaine. Aucun `HirProgram` / `HirExpr` / `AxleType` n'apparaît
dans le crate. **Verdict R-09 : conforme.**

### Grille de verdict utilisée

- **traité** — l'invariant est vérifié et une erreur typée est retournée.
- **testé** — un test l'exerce *et échouerait* si la garde sautait.
- **silencieusement faux** — l'entrée dégénérée produit de l'IR invalide ou une
  valeur fausse sans erreur ni test.

---

## Cartographie du kernel (API par API, cas dégénérés, verdict)

### 1. `builder/mod.rs` — `FnBuilder`, le cœur

| API | Invariant d'entrée | Cas dégénéré | Verdict |
|---|---|---|---|
| `FnBuilder::new(ctx, builder)` | aucun | — | traité (infaillible par construction) |
| `current_function()` | un bloc positionné | pas de bloc → `Shape("no enclosing function is positioned")` | traité + testé (`tests/builder_core.rs`) |
| `insert_block()` | — | `Option` | traité |
| `is_terminated()` | — | **pas de bloc positionné ⇒ `false`** | traité, documenté (`mod.rs:93-96`), **piège assumé** — voir §P1-4 |
| `require_open_block(inv)` (privé) | — | bloc terminé → `Shape(inv)` | traité + testé (`tests/terminators.rs`, une refusal par terminateur) |
| `append(label)` | fonction positionnée | → `Shape` | traité + testé |
| `append_in(f, label)` | — | infaillible | traité |
| `position(bb)` | — | infaillible | traité |
| `br` / `cond_br` / `unreachable` | bloc ouvert | 2ᵉ terminateur → `Shape` | traité + testé |
| `phi(ty, incomings, label)` | `incomings` non vide ; types homogènes | vide → `Shape` ; type divergent → `Shape` | traité + testé (`tests/phi.rs`) |

**Point notable — `phi()` ne vérifie pas l'unicité des blocs prédécesseurs.**
Deux incomings `(v1, bbA)` et `(v2, bbA)` avec `v1 != v2` produisent un φ invalide
que seul `module.verify()` rejette (« PHI node has multiple entries for the same
basic block with different incoming values »). C'est **exactement la classe
d'erreur** que `phi()` prétend fermer en refusant le φ vide et le mismatch de
type. **P1-1**, voir §Audit de sûreté.

### 2. `builder/ops.rs` — mémoire / compare / appel / cast

| API | Invariant | Cas dégénéré | Verdict |
|---|---|---|---|
| `store` | — | propage `BuilderError` | traité |
| `ret` | bloc ouvert | `Shape` | traité + testé |
| `int_compare` / `ptr_compare` / `float_compare` | opérandes de même type | inkwell `NotSameType` | traité (propagé) |
| `alloca` (`pub(crate)`) | — | — | traité — **invisible aux consommateurs**, bonne encapsulation |
| `alloca_in_entry` | bloc positionné, fonction avec bloc d'entrée | 3 `Shape` distincts | traité + testé + gaté (`check_alloca_in_entry.sh`) |
| `load` | — | propage | traité |
| `struct_gep` | pointee = struct ; index < nb champs | `GEPIndex` → `Shape("field index out of range")` ; `GEPPointee` → `Shape("pointee is not a struct")` ; **match exhaustif sur `BuilderError`** | traité + testé (`gep.rs:391-431`) — **exemplaire** |
| `atomicrmw` | largeur ⩾ 8 et puissance de 2 ; ordering légal | propage `BuilderError` | traité, testé partiellement |
| `fence` | `name` doit être `""` | **un `name` non vide produit de l'IR invalide** — documenté mais **non vérifié** | **silencieusement faux** → P2-1 |
| `call` / `call_indirect` | arité/type conformes | propage | traité ; `call_indirect` **non testé** |
| `memset` / `memcpy` / `memmove` | `align` puissance de 2 non nul | **`align = 0` accepté** par le wrapper (inkwell peut le rejeter, pas garanti) | **P2-2** ; `memmove` **non testé** |
| `position_before` | — | infaillible | traité |
| `int_s/z_extend_or_bit_cast` | — | propage | traité |
| `switch` | bloc ouvert ; **cases distincts** | doublon de valeur de case → IR invalide non détectée | **P2-3** |
| `xor` / `or` / `not` | — | propage | traité + testé |
| `float_trunc` / `float_ext` | direction correcte | inversion silencieuse ⇒ `BuilderError` inkwell | traité |
| `bit_cast` | largeurs égales | propage | traité |
| `global_string_ptr` | — | propage | traité |
| `insert_value` | index dans l'agrégat | propage | traité — **non testé** |
| `phi_seal(ty, name)` | — | voir `PhiSeal` | traité |
| `opaque_ptr_type` / `const_bool` / `const_i8..i64` / `const_u64` / `const_null` / `const_all_ones` / `const_int_of` | — | `const_i8(300)` **tronque silencieusement** (documenté : « low 8 bits ») | traité par contrat écrit + testé (`consts_and_types.rs`) |
| `zero_of(ty)` | — | **match exhaustif** sur les 7 `BasicTypeEnum` | traité — un nouveau variant casse la compilation (CONV-003) |
| `is_null` / `is_not_null` | — | propage | traité |

### 3. `builder/arith.rs` — arithmétique / casts

Toutes les ops sont des wrappers 1-pour-1 génériques sur `IntMathValue` /
`FloatMathValue` (scalaire **et** SIMD par le même wrapper — bonne économie).

| API | Invariant | Verdict |
|---|---|---|
| `int_add/sub/mul/neg`, `int_signed_div/rem`, `int_unsigned_div/rem` | les UB (`/0`, `INT_MIN/-1`) **restent au caller**, documenté | traité par contrat |
| `int_nsw_add` | pas de débordement signé prouvé par le caller | traité par contrat — **il manque `int_nuw_add`**, voir P1-2 |
| `float_*` | — | traité |
| `and` / `left_shift` / `right_shift(sign_extend)` | décalage < largeur (UB sinon) — **non gardé, non documenté** | **P2-4** |
| `mulhi_signed(l, m)` | **les deux opérandes en `i64`** → `Shape("mulhi_signed requires i64 operands")` | traité, **zéro test** → P1-3 |
| `select(cond, then, els)` | `cond` en `i1` (ou `<N x i1>`) ; `then`/`els` de même type | propage | traité |
| `ptr_to_int` / `int_to_ptr` | — | traité ; `int_to_ptr` **non testé** |
| `int_z_extend` / `int_s_extend` / `int_truncate` | direction correcte (chacune assume un sens) | propage | traité |
| `int_cast_sign_flag` | — | traité + **6 tests** (`tests/casts.rs`), la meilleure couverture du crate |
| `signed_int_to_float` | — | traité, **non testé** |

### 4. `builder/gep.rs` — la famille `unsafe`

Le seul module portant `#![allow(unsafe_code)]`. Le raisonnement est écrit une
fois, correctement, et le `deny`-plutôt-que-`forbid` au niveau crate est
justifié en commentaire (`lib.rs:51-59`).

| API | `unsafe` ? | Invariant | Verdict |
|---|---|---|---|
| `gep_in_bounds<T>` | oui | chaque index reste dans l'allocation (obligation propagée) | traité ; garde de position présente ; testé (bloc terminé) |
| `gep<T>` | oui | adresse formable | traité + testé (absence du mot-clé `inbounds`) |
| `byte_gep` | oui | offset dans l'allocation | traité + testé (offsets header −16/−12/−8, offset 0) |
| `shared_strong_field` / `shared_weak_field` / `shared_size_field` | **non** (`safe`) | déchargé par l'invariant d'alloc partagée | traité + **4 tests** liant l'accesseur au `const` SSOT `axle_common::limits` — exemplaire |
| `element_gep(shape, …)` | oui | `ElemGep` lie forme d'index ↔ type de pointee : le mismatch est **inexprimable** | traité + testé (les deux formes) |
| `ElemGep::pointee()` / `is_inline()` | — | — | traité + testé |

`ElemGep` est le meilleur design du crate : il rend une classe entière de bugs
d'adressage non représentable. Il est **utilisé à un seul endroit** (voir
§Moteurs sous-pilotés).

### 5. `builder/phi_seal.rs` — `PhiSeal`

| API | Invariant | Cas dégénéré | Verdict |
|---|---|---|---|
| `PhiSeal::new` (privé) | φ fraîchement construit | — | traité |
| `add_incoming(v, bb)` | type(v) == type(φ) | mismatch **enregistré** (`type_mismatch = true`), pas rejeté ici — chaînable | traité |
| `value()` | ≥1 incoming **plus tard** | lecture avant scellage légitime (induction de boucle) | traité par contrat |
| `seal()` | ≥1 incoming ; pas de mismatch | 2 `Shape` distincts | traité + testé |

**La garde `#[must_use]` est-elle contournable ?** Trois trous, par ordre de
gravité :

1. **`let _ = cg.ir().phi_seal(ty, n)?;`** — le binding `_` consomme le
   `#[must_use]` sans avertissement. Le φ vide est émis. *Non gaté.*
2. **`std::mem::forget(seal)`** — idem.
3. **`drop(seal)`** — idem, et se lit comme une intention délibérée.

Le `#[must_use]` ne couvre que la forme *statement* (`expr;`). Il n'existe
aucun watchdog interdisant `let _ = …phi_seal`. **P1-4**, correctif proposé
en §Moteurs à créer (le `PhiSeal` doit devenir non-`Drop`-safe : voir la
proposition `PhiSeal` + `#[cfg(debug_assertions)] impl Drop` panickant, ou
mieux : un watchdog `check_no_dropped_phi_seal.sh`).

Note : `add_incoming` **n'enregistre pas** les blocs déjà vus. Le doublon de
prédécesseur passe (même trou que `phi()` en §1). **P1-1**.

### 6. `builder/overflow.rs` — intrinsèques `{iN, i1}`

| API | Invariant | Verdict |
|---|---|---|
| `overflow_intrinsic_type(int_ty)` | — | traité |
| `overflow_result_type(int_ty)` | — | traité |
| `call_overflow_intrinsic(...)` | `intrinsic` déclaré avec `overflow_intrinsic_type` | 3 `Shape` distincts (pas de valeur retournée / pas un struct / champs mal typés) | traité + testé (`tests/overflow.rs`, 209 lignes) |

**Excellent** : c'est le module où le contrat « la signature doit venir de
`overflow_intrinsic_type` » est réellement vérifié en aval, pas seulement écrit.

### 7. `builder/downcast.rs` — les `expect_*`

12 fonctions libres, chacune un `match` **exhaustif** (aucun `_`), retournant
`Shape(invariant)` sur mismatch. Testées une par une contre chaque autre kind
(`tests/downcasts.rs`, `tests/consts_and_types.rs`).

`call_site_basic(site)` : réduit un `CallSiteValue` à `Option<BasicValueEnum>`.
Match exhaustif sur `ValueKind`. Traité + testé.

**Verdict : le meilleur module du crate.** Aucune faille. Gaté par
`check_no_into_value_panic.sh` avec fixtures.

### 8. `builder/fat_ptr.rs`

| API | Invariant | Verdict |
|---|---|---|
| `fat_pointer_type(ctx)` | — | traité (LLVM internise le struct anonyme, donc identité partagée) |
| `build_fat_pointer(code, data, name)` | — | traité + testé |
| `split_fat_pointer(fat, …)` | `fat` est bien un `{ptr, ptr}` | **un struct à 1 champ** → `extract_value(fat, 1)` retourne `BuilderError`, propagé | traité + testé |

Détail : `build_fat_pointer` passe le **même `name`** aux deux `insert_value`
(`fat_ptr.rs:42,44`). LLVM désambiguïse (`%x`, `%x1`) — cosmétique, pas un bug.

### 9. `builder/vector.rs` — SIMD

5 ops (`vector_int_compare`, `vector_float_compare`, `insert_element`,
`extract_element`, `shuffle_vector`), toutes des wrappers 1-pour-1.

**Zéro test.** Le module entier n'est exercé par aucun test du kernel
(vérifié : `grep -rl` sur `tests/` → 0 fichier). Voir §Tests à écrire.
`shuffle_vector` a un invariant non écrit : le masque doit être un vecteur de
constantes `i32` (LLVM le rejette sinon).

### 10. `diamond.rs` — `Diamond::seal`

| Forme | Traitement | Verdict |
|---|---|---|
| `(Some, Some)` avec `tv != ev` | φ à 2 incomings | traité + testé |
| `(Some, Some)` avec `tv == ev` | **retourne la valeur nue**, pas de φ | voir ci-dessous |
| `(Some, None)` / `(None, Some)` | φ à 1 incoming | traité + testé |
| `(None, None)` | `unreachable()` + `zero_of(ty)` | traité + testé |
| valeur sans bloc de sortie | `Shape("diamond branch produced a value without a live exit block")` | traité + testé |

**Le raccourci `tv == ev` (`diamond.rs:54-56`) repose sur une hypothèse non
écrite dans le code** : que la valeur *domine* le bloc de merge. Le commentaire
l'affirme (« the value dominates the merge »), mais rien ne le vérifie. En
pratique, deux branches ne peuvent produire le même `LLVMValueRef` que si la
valeur est définie dans un bloc dominant les deux sorties (une constante, ou un
calcul du pré-en-tête) — le lowering légal ne peut pas produire autre chose.
**Verdict : sain, mais la justification est un raisonnement, pas une garde.**
À rendre robuste : la garde exacte est « la valeur est une constante, ou son
bloc de définition domine `merge` ». `PointerValue::as_instruction().is_none()`
distingue déjà les constantes. **P2-5.**

`tests/diamond.rs` (320 lignes) couvre les 4 formes + le refus. Bon.

### 11. `attributes.rs` — attributs LLVM (857 lignes, plus gros fichier du kernel)

`AttrKind` est un **enum fermé** de 17 variantes, chacune mappée à une
orthographe garantie par LLVM 21. Le raisonnement (`attributes.rs:14-26`) est
le meilleur du dépôt : il documente le bug qu'il ferme (un `&str` inconnu →
kind id 0 → `create_enum_attribute(0, …)` qui n'attache **rien** en release).

Un test par famille lit l'attribut **depuis l'IR imprimée** (`test_every_function_position_attr_kind_round_trips_in_ir`,
`test_every_param_position_attr_kind_round_trips_in_ir`) — c'est la preuve
permanente que l'orthographe résout encore. **Exemplaire.**

| API | Invariant | Verdict |
|---|---|---|
| `apply_fn_attr` / `apply_param_attr` / `apply_return_attr` / `apply_call_param_attr` | `AttrKind` fermé | traité + testé |
| `apply_fn_allocsize(elt, num)` | packing `(elt << 32) \| num` | traité + **3 tests** (malloc, calloc, indices arbitraires) |
| `apply_fn_memory_effect(spec)` | packing 4 locations × 2 bits | traité + **2 tests de grille** dont la non-collision `other`↔`errno` |
| `apply_fn_string(key, value)` | pas de table de kind id | traité + testé |
| `apply_param_dereferenceable(n)` | `n` **borne inférieure vraie** — obligation caller | traité par contrat + testé |
| `apply_param_align(n)` / `apply_call_param_align(n)` | `n` **puissance de 2** et alignement réel | **`n = 0` ou `n = 3` accepté** ⇒ LLVM rejette au verify, ou pire | **P1-5** |
| `set_call_conv` / `set_call_site_conv` | symétrie decl↔site (UB sinon) | traité par contrat, **non vérifiable ici** — la garde est côté codegen (`call_conv::is_fastcc_eligible`) |

**Les 4 `SPELL_*` (`allocsize`, `memory`, `dereferenceable`, `align`) échappent
à l'enum fermé** et repassent par `valued_attr` → `get_named_enum_kind_id`. Le
raisonnement du module (« kind 0 est structurellement inatteignable ») ne
s'applique **pas** à eux. Ils sont tous les 4 couverts par un test lisant l'IR,
donc le trou est fermé *par les tests*, pas *par le type*. Acceptable, à
documenter comme tel. **P2-6.**

### 12. `metadata.rs` — construction / attachement

`MdNode` est un newtype qui rend l'erreur classique (attacher un `md_string`
là où un nœud est attendu) **impossible à compiler**. `set_metadata` remonte
le refus LLVM en `Shape` au lieu du `.ok()` qui le jetait.

| API | Invariant | Verdict |
|---|---|---|
| `md_string(ctx, text)` | — | traité |
| `md_node(ctx, operands)` | `&[]` → `!{}` (marqueur de présence) | traité + testé |
| `kind_id(ctx, name)` | stable par nom | traité + testé (stabilité **et** distinction) |
| `set_metadata(inst, kind, node)` | — | `Shape` sur refus | traité + testé |
| `branch_weights_node(taken, not_taken)` | forme LLVM figée | traité + testé (forme exacte + `verify()`) |
| `MdNode::into_raw()` | **échappatoire assumée** vers llvm-sys | voir P1-6 |

`into_raw()` existe uniquement pour que `axle_codegen` puisse faire la
réécriture d'opérande `distinct !{…}` en `unsafe` llvm-sys — ce que le kernel
`deny(unsafe_code)` ne peut pas porter. **C'est un moteur manquant, pas une
exception légitime** : le code `unsafe` a migré du kernel vers le pilote, ce qui
est l'inverse du principe d'encapsulation qui justifie `gep.rs`. Voir
§Moteurs à créer.

### 13. `intrinsics.rs` — get-or-declare

| API | Invariant | Verdict |
|---|---|---|
| `get_or_declare_fn(module, name, ty)` | signature identique si déjà déclaré → sinon `Shape` (« drift ») | traité + **2 tests** (idempotence + drift) |
| `get_or_create_internal_global(module, name, ty)` | type identique sinon `Shape` | traité + **2 tests** |

**Excellent.** C'est le modèle que `globals.rs` devrait suivre (voir ci-dessous).

### 14. `globals.rs` — 35 lignes, 1 fonction

`define_tls_global(module, name, ty)` : `add_global` + `Internal` + `thread_local`.

**Aucune garde d'idempotence.** Deux appels avec le même `name` créent **deux
globaux**, LLVM renommant le second en `name.1`. Le code lisant le premier et
celui écrivant le second travailleraient alors sur des slots distincts — un bug
de TLS silencieux. Le module frère `get_or_create_internal_global` a exactement
cette garde. **P1-7.**

Testé via `tests/globals.rs` (86 lignes) — mais le test d'idempotence **n'existe
pas** (il ne peut pas exister : le comportement n'est pas idempotent).

### 15. `layout.rs` — 52 lignes

| API | Invariant | Verdict |
|---|---|---|
| `AbiLayout::from_data_layout(str)` | chaîne de datalayout valide | **une chaîne invalide est acceptée silencieusement** par `TargetData::create` (LLVM tombe sur des defaults) | **P2-7** |
| `abi_alignment(ty)` | — | traité (borne inférieure sûre, documentée) |
| `abi_size(ty)` | — | traité |
| `offset_of_element(st, idx)` | `idx` valide → `Option` | traité + testé |

### 16. `dense_map.rs` — 101 lignes

`DenseMap<T: Copy>` sur `Vec<Option<T>>`. `insert` gère le débordement par
`saturating_add(1)` avec un commentaire qui explique pourquoi la saturation ne
change jamais un `insert` légal.

**Risque non nommé : la croissance est non bornée en mémoire.** `insert(u32::MAX, v)`
alloue 4 milliards de slots (`Vec::resize`). La justification écrite est
« les ids réels sont bien en-dessous » — vrai pour `LocalId`/`ParamId`, mais
`DenseMap` est **aussi** le backing store de `BuiltinDispatcher` (clé = id de
builtin) et de tout futur consommateur. Un id de builtin issu d'un HIR corrompu
(fuzz) fait exploser la RAM. **P2-8** : `insert` devrait retourner une erreur
au-delà d'un `MAX_DENSE_KEY`, ou le doc devrait nommer la contrainte comme
obligation de l'appelant.

4 tests, dont les trous et la re-suppression. Bon.

### 17. `builtins.rs` — `BuiltinDispatcher<C, A, V, E>`

Générique sur carrier / arg / valeur / erreur → R-09 tenu par construction.

| API | Invariant | Verdict |
|---|---|---|
| `Arity::accepts(n)` | — | traité + testé (3 formes × limites) |
| `register(id, arity, lower)` | dernier écrit gagne | traité + testé |
| `from_entries(iter)` | idem | traité — **non testé directement** |
| `dispatch(id, ctx, args, on_arity_err, on_unknown)` | — | traité + **4 tests** (routing, arité, arité basse, id inconnu) |
| `lookup(id)` | — | traité — **non testé** |

Détail : `Arity::Exact(k)` / `AtLeast(k)` prennent un `u8`. Un builtin à >255
arguments est inexprimable — contrainte réelle, non documentée. Cosmétique.

### 18. `link.rs` — 185 lignes, **zéro test**

| API | Invariant | Verdict |
|---|---|---|
| `import_ir_as_available_externally` | `ir_text` **NUL-terminé** (assertion inkwell) | un blob non NUL-terminé **panique dans inkwell** (`create_from_memory_range_copy` assert) | **P0-1** |
| `link_bitcode_module` | bitcode issu de `write_bitcode_to_memory` (NUL trailing) | idem, sur `create_from_memory_range` | **P0-1** |
| `import_ir_as_linkonce_odr` | idem | idem | **P0-1** |
| `relabel_defs_as_available_externally` (privé) | — | ignore les déclarations (0 blocs) | traité, **non testé** |
| `relabel_defs_as_linkonce_odr` (privé) | — | idem | traité, **totalement non testé** |

Le seul test indirect est `native_ir.rs::test_fold_into_registered_leaf_becomes_available_externally`,
qui n'exerce que la voie `available_externally`. **`link_bitcode_module` et la
voie `linkonce_odr` — c'est-à-dire le chemin par lequel *tout* le stdlib entre
dans le module — ne sont couverts par aucun test du kernel.**

### 19. `native_ir.rs` — `NativeIrRegistry`

| API | Invariant | Verdict |
|---|---|---|
| `NativeIrLeaf::new(name, ir)` | `ir` peut être vide (no-op documenté) | traité |
| `register(leaf)` | leaf vide ignorée | traité + testé |
| `is_empty()` | — | traité |
| `fold_into(dest, ctx)` | ordre d'enregistrement ; première erreur remonte nommée | traité + testé (bon IR + IR cassée) |
| `fold_into_linkonce(dest, ctx)` | idem | traité, **non testé** |

### 20. `target.rs` — `build_machine` / `MachineCache`

| API | Invariant | Verdict |
|---|---|---|
| `build_machine(triple, cpu, features, opt, reloc, model)` | cible LLVM initialisée par le caller | 2 erreurs typées (`UnknownTriple` / `MachineUnavailable`) | traité + testé |
| `MachineCache::new()` (`const`) | — | traité |
| `get_or_try_build(key, build)` | scan linéaire ; `Rc` (donc `!Send`, aligné sur `TargetMachine`) | traité + testé |

Le raisonnement « pourquoi un `Vec` et pas un `HashMap` » est écrit
(`target.rs:80-93`) : aucun de `OptimizationLevel` / `RelocMode` / `CodeModel`
ne dérive `Hash`. Correct et non-évident.

**Le cache ne borne pas sa taille.** Un pilote long (LSP) qui compile avec des
`cpu`/`features` variables (`MachineKey` ne contient **pas** `cpu`/`features` !)
… — attention : `MachineKey = (String, OptimizationLevel, RelocMode, CodeModel)`.
**Les chaînes `cpu` et `features` ne font pas partie de la clé.** Deux builds
avec le même triple mais `-C target-cpu` différents partagent la même machine
mémoïsée → **le second reçoit la machine du premier**, donc le mauvais jeu de
features. Le premier élément de `MachineKey` est documenté « the target triple ».
**P0-2** — c'est une correction silencieuse d'options de compilation.

### 21. `strength_reduce.rs` — 9 lignes de re-export

Rien à auditer ; l'implémentation vit dans `axle_common::strength_reduce`,
partagée avec le runtime (`axle_sdiv_magic`). SSOT correct.

---

## Audit de sûreté du kernel (P0)

### Décompte des primitives interdites

| Motif | Occurrences en production kernel | Verdict |
|---|---|---|
| `.unwrap()` | **0** | conforme CONV-021 |
| `panic!` / `unreachable!` / `todo!` / `unimplemented!` | **0** | conforme CONV-023 |
| `.expect(…)` | **0** (uniquement dans les `#[cfg(test)]`) | conforme CONV-022 |
| `unsafe` | **1 module** (`builder/gep.rs`), 5 blocs, chacun avec `// SAFETY:` concret | conforme CONV-030 |
| `into_*_value()` / `into_*_type()` paniquants | **0** en production (les 12 `expect_*` les remplacent) | conforme |
| `as` tronquant | 3 (`const_i8/i16/i32` : `v as u64`, **intentionnel et documenté**) | conforme |
| Arithmétique non checkée | `dense_map.rs:48` `saturating_add` (justifié) ; `attributes.rs:230` `(elt as u64) << 32` (indices u32, jamais > 2³²) | conforme |

**Le kernel est propre sur le plan des primitives interdites.** Les problèmes
sont ailleurs : des invariants *écrits mais non vérifiés*.

---

### P0-1 — Trois entrées du kernel paniquent sur une entrée non NUL-terminée

`link.rs:77`, `link.rs:108`, `link.rs:140`

```rust
let buf = MemoryBuffer::create_from_memory_range_copy(ir_text, name);
```

inkwell **assert** que le slice se termine par un NUL. Un `NativeIrLeaf` dont
le `build.rs` producteur oublie le `\0` (ou un blob tronqué) fait **paniquer le
compilateur**, sans diagnostic, depuis un crate `deny(unsafe_code)` qui promet
des erreurs typées. Le doc-comment le mentionne (`link.rs:60-63`) — c'est un
invariant *écrit*, pas *vérifié*.

**Correctif** : une garde en tête de chacune des trois fonctions.

```rust
// dans link.rs
fn require_nul_terminated(bytes: &[u8]) -> Result<(), ModuleLinkError> {
    match bytes.last() {
        Some(0) => Ok(()),
        _ => Err(ModuleLinkError::Parse(
            "the IR buffer must be NUL-terminated for LLVM's parser".into(),
        )),
    }
}
```

Coût : un `.last()`. Bénéfice : le panic devient une erreur `Parse` que
`axle_codegen` rend déjà en diagnostic typé.

**Test qui échoue sans le fix** :
`test_link_bitcode_module_unterminated_buffer_is_parse_error` — passer
`b"BC\xc0\xde"` (pas de NUL final) et vérifier `Err(ModuleLinkError::Parse(_))`.
Sans la garde, le test **panique** au lieu de retourner.

---

### P0-2 — `MachineKey` omet `cpu` et `features` : deux builds différents partagent une machine

`target.rs:78`

```rust
pub type MachineKey = (String, OptimizationLevel, RelocMode, CodeModel);
```

`build_machine` prend six paramètres, dont `cpu: &str` et `features: &str`.
`MachineCache::get_or_try_build` mémoïse sur quatre d'entre eux. Le closure
`build: impl FnOnce(&MachineKey) -> …` ne reçoit que la clé — donc le caller
capture `cpu`/`features` dans sa closure, et **le second appel avec un
`cpu` différent mais la même clé retourne la machine du premier**.

Conséquence : un `TargetMachine` construit pour `-C target-cpu=skylake` est
réutilisé pour un build `generic`, ou l'inverse. Les instructions émises et le
datalayout scrapé viennent alors de la mauvaise sous-cible. **Sur le chemin LSP
et sur le harness de tests — les deux propriétaires nommés dans la doc du cache
— c'est un miscompile ou un `!llvm.loop` vectorisé pour un CPU absent.**

**Correctif** : étendre la clé.

```rust
pub type MachineKey = (
    String,               // triple
    String,               // cpu
    String,               // features
    OptimizationLevel,
    RelocMode,
    CodeModel,
);
```

et faire de `build` un `FnOnce(&MachineKey)` qui lit `cpu`/`features` *depuis la
clé*, pas depuis son environnement capturé — ce qui rend l'omission
inexprimable.

**Test qui échoue sans le fix** :
`test_machine_cache_distinct_cpu_builds_distinct_machine` — deux
`get_or_try_build` avec le même triple et `cpu = "generic"` puis `"skylake"`,
compteur d'invocations du closure. Aujourd'hui : 1. Attendu : 2.

---

### P1-1 — `phi()` et `PhiSeal::add_incoming` acceptent un bloc prédécesseur en double

`builder/mod.rs:196-219`, `builder/phi_seal.rs:63-74`

`phi()` refuse le φ vide et le mismatch de type — les deux formes d'IR invalide
que seul `verify()` attraperait. **La troisième forme, le doublon de
prédécesseur avec des valeurs différentes, passe.** C'est exactement le même
niveau de gravité (LLVM : « PHI node has multiple entries for the same basic
block with different incoming values ») et le module se présente comme fermant
cette classe.

Correctif dans `phi()` (le cas où toutes les incomings sont connues d'un coup) :

```rust
for (i, (_, bb)) in incomings.iter().enumerate() {
    if incomings[..i].iter().any(|(v2, bb2)| bb2 == bb && v2 != &incomings[i].0) {
        return Err(IrError::Shape(
            "phi(): two incoming edges from the same block carry different values",
        ));
    }
}
```

Pour `PhiSeal`, la même détection incrémentale (un `Vec<(BasicBlock, BasicValueEnum)>`
de 2 entrées typiques — coût négligeable) surfacée à `seal()` comme le
`type_mismatch` l'est déjà.

---

### P1-2 — Le kernel n'expose pas `int_nuw_add` ; le pilote patche via `llvm-sys` brut

`crates/3-codegen/axle_codegen/src/hir_codegen/loops/range/latch.rs:58-69`

```rust
let next = cg.ir().int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
if let InductionNuw::Allowed = nuw {
    unsafe {
        use inkwell::llvm_sys::core::LLVMSetNUW;
        use inkwell::values::AsValueRef;
        LLVMSetNUW(next.as_value_ref(), 1);
    }
}
```

Le kernel a `int_nsw_add` mais **pas** `int_nuw_add` ni `int_nsw_nuw_add`.
Résultat : le pilote — qui n'a *aucune* raison de porter du `llvm-sys` — ouvre
un bloc `unsafe` pour poser un flag. C'est le contraire de l'argument
d'encapsulation qui justifie `gep.rs`.

Aggravant : le commentaire (`latch.rs:48-49`) dit « inkwell exposes `nsw_add`
and `nuw_add` separately » — **inkwell expose bien `build_int_nuw_add`**. Le
patch llvm-sys existe pour poser les **deux** flags sur une seule instruction,
ce que ni `build_int_nsw_add` ni `build_int_nuw_add` ne font seuls. C'est donc
un vrai manque de primitive, pas une paresse.

API manquante (voir §Moteurs à créer) : `FnBuilder::int_add_flags(lhs, rhs, IntWrapFlags, name)`.

---

### P1-3 — `mulhi_signed` : zéro test sur la primitive de la division magique

`builder/arith.rs:202-220`

C'est la brique de **toute** la strength-reduction de division (chemin
diviseur-constant et chemin diviseur-invariant de boucle). Elle contient
une garde de largeur (`Shape("mulhi_signed requires i64 operands")`) et une
séquence de 5 instructions (`sext` ×2, `mul`, `ashr 64`, `trunc`). Aucun test
du kernel ne l'exerce.

Un `ashr` de 64 sur un `i128` est légal ; un `lshr` le serait aussi et donnerait
un résultat **faux pour les opérandes négatifs** — une inversion silencieuse que
rien ne détecte. Voir §Tests à écrire, `test_mulhi_signed_negative_operands_matches_i128_reference`.

---

### P1-4 — Le `#[must_use]` de `PhiSeal` est contournable par `let _ =`

`builder/phi_seal.rs:35`

Le doc du module affirme qu'« un caller **ne peut pas** extraire la valeur
jointe sans sceller ». C'est faux pour trois formes :

```rust
let _ = cg.ir().phi_seal(ty, name)?;   // pas d'avertissement
drop(cg.ir().phi_seal(ty, name)?);     // pas d'avertissement
std::mem::forget(seal);                // pas d'avertissement
```

Chacune laisse un φ à zéro incoming dans l'IR émise, exactement ce que le type
existe pour refuser. **Aucun watchdog ne le couvre.** Correctif : un gate grep
(§Moteurs sous-pilotés, `check_no_dropped_phi_seal.sh`) + un
`impl Drop for PhiSeal` sous `#[cfg(debug_assertions)]` qui `debug_assert!(self.sealed)`.

---

### P1-5 — `apply_param_align` / `apply_call_param_align` acceptent un alignement invalide

`attributes.rs:297-307`, `attributes.rs:336-346`

LLVM exige que l'opérande de `align` soit une **puissance de deux non nulle**
et ⩽ 2³². `align 0` et `align 3` sont acceptés par ces wrappers et produisent
un module que `verify()` rejette — ou, pire, un `align` sur-déclaré qui est de
l'UB au premier accès désaligné.

Le module `align_md.rs` côté codegen a **exactement cette garde**
(`align_md.rs:36-38`) ; le kernel, qui est censé être le moteur infaillible,
ne l'a pas. Asymétrie.

Correctif : les deux fonctions retournent `IrResult<()>` et refusent
`n == 0 || !n.is_power_of_two()` avec
`Shape("align(n): n must be a non-zero power of two")`.

---

### P1-6 — `MdNode::into_raw()` exporte le `unsafe` du kernel vers le pilote

`metadata.rs:51-53` + `optimization/metadata/distinct_md.rs:70-77`

Le kernel s'interdit `unsafe` hors `gep.rs`, et **exporte donc l'opération
`unsafe`** (la réécriture d'opérande pour former `distinct !{…}`) vers
`axle_codegen`, qui la porte dans `distinct_md.rs`. Le pilote, qui devrait se
réduire à des appels chaînés, contient un appel llvm-sys brut
(`LLVMReplaceMDNodeOperandWith`) avec sa propre note `// SAFETY:` et sa propre
garde de bornes.

C'est le seul endroit du dépôt où le raisonnement d'encapsulation `unsafe` est
appliqué **à l'envers**. Le correctif est un moteur (§Moteurs à créer,
`MdNode::distinct_self_referential`) qui met ce `unsafe` dans une seconde
exemption `#[allow(unsafe_code)]` du kernel — au même titre que `gep.rs`.

Note : `distinct_md.rs:68` mentionne « LLVM 18 » alors que le backend est LLVM 21
(mémoire `llvm21_migration`) — commentaire périmé, symptôme du même problème.

---

### P1-7 — `define_tls_global` n'est pas idempotent

`globals.rs:26-35`

Deux appels avec le même `name` créent deux globaux (`name`, `name.1`). Le
module frère `intrinsics::get_or_create_internal_global` porte exactement la
garde manquante, avec son test de dérive de type. Aligner les deux :

```rust
pub fn get_or_define_tls_global<'ctx>(
    module: &Module<'ctx>, name: &str, ty: BasicTypeEnum<'ctx>,
) -> IrResult<GlobalValue<'ctx>>
```

avec le même `Shape("… already created with a different type (drift)")`.

---

### P2 — récapitulatif (ordonné)

| Id | Fichier:ligne | Problème | Impact |
|---|---|---|---|
| P2-1 | `builder/ops.rs:246-253` | `fence(name)` non vide ⇒ IR invalide, invariant écrit non vérifié | verify() |
| P2-2 | `builder/ops.rs:292-337` | `memset`/`memcpy`/`memmove` acceptent `align = 0` | verify() / UB |
| P2-3 | `builder/ops.rs:382-390` | `switch` accepte deux cases de même valeur | verify() |
| P2-4 | `builder/arith.rs:170-189` | `left_shift`/`right_shift` : décalage ⩾ largeur = poison, non documenté | miscompile silencieux |
| P2-5 | `diamond.rs:54-56` | raccourci `tv == ev` justifié par raisonnement, non gardé | IR invalide si le raisonnement casse |
| P2-6 | `attributes.rs:38-44` | les 4 `SPELL_*` échappent à l'enum fermé (couverts par tests seulement) | attribut silencieusement absent |
| P2-7 | `layout.rs:25-29` | datalayout invalide accepté silencieusement | tailles/alignements faux |
| P2-8 | `dense_map.rs:40-51` | croissance non bornée sur clé arbitraire | OOM sur HIR fuzzé |
| P2-9 | `optimization/metadata/range_md.rs:65-70` | `hi_exclusive == 2^bit_width` **passe** la garde et tronque en `!{iN 0, iN 0}` = ensemble vide = poison | **miscompile** si un futur caller l'atteint |

**Détail P2-9** (dans mon périmètre, côté `optimization/`) :

```rust
if bit_width < 64 {
    let representable = 1u64 << bit_width;
    if lo >= representable || hi_exclusive > representable {   // ← `>` au lieu de `>=`
        return Ok(());
    }
}
```

`attach_tag_range` a sa propre garde correcte (`n_variants >= representable`,
`range_md.rs:195`), et les deux callers de `attach_fixed_range` passent des
constantes sûres. Donc **aucun caller ne l'atteint aujourd'hui** — mais
`attach_int_range` est documentée comme le constructeur générique et son
doc-comment promet la garde. La corriger en `>=` et ajouter
`lo < hi_exclusive` (LLVM rejette l'ensemble vide).

---

## Moteurs sous-pilotés

Pour chaque moteur : les sites exacts, le plan d'adoption, le watchdog qui
empêche la rechute, et ses **deux** fixtures.

### M1 — `ElemGep` / `byte_gep` : 10 GEP bruts, dont 4 mal formés

**Adoption actuelle : 1 site** (`mem/index/gep.rs:285`).

#### Sites en `gep_in_bounds` brut (10)

| Fichier:ligne | Forme émise | Devrait être |
|---|---|---|
| `aggregates/array/concat.rs:251` | `(elem_storage_ty, buffer_ptr, &[idx])` | `element_gep(ElemGep::Flat(elem_storage_ty), …)` |
| `aggregates/array/concat.rs:300` | `(elem_storage_ty, src_ptr, &[jv])` | `ElemGep::Flat` |
| `aggregates/array/fill.rs:172` | `(elem_ty, buffer, &[cur])` | `ElemGep::Flat` |
| `aggregates/array/init.rs:72` | `(arr_ty, alloca, &[idx0, idx_i])` | `ElemGep::Inline(arr_ty)` |
| `alloc/arena_alloc.rs:180` | `(i8_ty, base, &[sites.aligned])` | **`byte_gep`** |
| `builtins/strings.rs:51` | `(i8_ty, s_ptr, &[i_val])` | **`byte_gep`** |
| `concurrency/join_resume.rs:242` | `(i64_ty, raw_ptr, &[jv])` | `ElemGep::Flat` |
| `concurrency/join_resume.rs:254` | `(elem_storage_ty, result_ptr, &[jv])` | `ElemGep::Flat` |
| `expr/strings.rs:79` | `(arr_ty, arr_alloca, &[idx0, idx_i])` | `ElemGep::Inline(arr_ty)` |
| `loops/idiom.rs:280` | `(i8_ty, buffer, &[start_offset_bytes])` | **`byte_gep`** |

Trois sites (`arena_alloc`, `builtins/strings`, `loops/idiom`) émettent un GEP
`i8` à un index — c'est *littéralement* `byte_gep`, qui existe et est testé.
Le quatrième (`mem/malloc_array.rs:282`) l'utilise déjà à la ligne 318 mais
pas à la 282.

#### Sites en `gep` **non-`inbounds`** alors que `inbounds` est prouvable (3)

| Fichier:ligne | Contexte | Perte |
|---|---|---|
| `aggregates/array/heap_init.rs:51` | écriture de l'élément `i < N` dans un buffer fraîchement `malloc`é | folding d'adresse, SCEV |
| `alloc/array_free.rs:300` | parcours des slots d'un tableau connu | idem |
| `mem/malloc_array.rs:283` | `base + header` — pas depuis la base d'allocation vers le pointeur user | idem |

Les trois sont in-bounds par construction (le commentaire `// SAFETY:` de chacun
l'argumente déjà). Utiliser la forme non-`inbounds` **coûte** le folding que
`gep_in_bounds` autorise, sans rien acheter. À moins d'une raison écrite, c'est
une régression de perf silencieuse.

#### Plan d'adoption

1. Les 4 sites byte-granulaires → `cg.ir().byte_gep(ptr, off, label)`.
2. Les 6 sites élément → `ElemGep::{Flat, Inline}` + `element_gep`.
3. Les 3 sites `gep` → `gep_in_bounds`, ou un commentaire `// SAFETY:` disant
   explicitement pourquoi la preuve in-bounds n'existe pas.
4. Après (1)+(2), `gep_in_bounds` n'a plus **aucun** caller hors du kernel ⇒
   le rendre `pub(crate)` dans le kernel et n'exporter que
   `element_gep` / `byte_gep` / `gep`. **La rechute devient impossible par le
   type système, pas par un grep.** C'est la meilleure garde disponible ici.

#### Watchdog (si (4) est jugé trop invasif) — `check_gep_through_shape.sh`

Le gate actuel `check_no_burst_builder.sh` cherche `cg.mcg.builder` ; les 10
sites passent par `cg.ir()` et sont donc invisibles. Le motif doit être écrit
contre la forme **formatée** :

```
cg.ir()
    .gep_in_bounds(
```

soit une chaîne qui peut se casser en 2 ou 3 lignes. Le gate réutilise la
machinerie « chaîne pendante » de `check_no_burst_builder.sh` :

```bash
# awk : une ligne dont la forme trimée finit par `.ir()` ouvre une chaîne
# pendante ; la ligne `.gep_in_bounds(` ou `.gep(` qui suit est un hit.
# Forme inline : `cg.ir().gep_in_bounds(` sur une ligne.
# Exemption : crates/3-codegen/axle_codegen_kernel/ (le moteur lui-même).
```

**Fixture rejetée** — `tools/watchdogs/fixtures/gep_through_shape/reject.rs` :

```rust
fn bad(cg: &mut Cg, buf: PointerValue, idx: IntValue) -> IrResult<PointerValue> {
    unsafe {
        cg.ir()
            .gep_in_bounds(cg.context.i8_type(), buf, &[idx], "x")
    }
}
```

**Fixture acceptée** — `tools/watchdogs/fixtures/gep_through_shape/accept.rs` :

```rust
fn good(cg: &mut Cg, buf: PointerValue, idx: IntValue) -> IrResult<PointerValue> {
    unsafe { cg.ir().byte_gep(buf, idx, "x") }
}

fn good_elem(cg: &mut Cg, buf: PointerValue, i: IntValue) -> IrResult<PointerValue> {
    let shape = ElemGep::Flat(cg.context.i32_type().into());
    unsafe { cg.ir().element_gep(shape, buf, i, "e") }
}
```

Sans les deux, on ne distingue pas « ce gate n'a rien trouvé » de « ce gate ne
cherche rien » — la leçon `check_no_burst_builder.sh`.

---

### M2 — `Diamond::seal` : 1 site adopté, 8 joins φ écrits à la main

**Adoption actuelle : 1 site** (`expr/diamond.rs:49`).

Les 8 sites `phi_seal` manuels :

| Fichier:ligne (phi_seal → seal) | Forme | `Diamond` applicable ? |
|---|---|---|
| `alloc/arena_alloc.rs:247 → 251` | 2 branches (fast/slow path arène) | **oui** |
| `alloc/transitions.rs:182 → 185` | 2 branches (`try_unwrap` ok/ko) | **oui** |
| `concurrency/await_op.rs:205 → 212` | 2 branches (timeout / résolu) | **oui** |
| `concurrency/thunk.rs:212 → 216` | 2 branches (composite / scalaire) | **oui** |
| `expr/control.rs:135 → 148` | `if`-expression | **oui** (c'est le cas canonique) |
| `expr/logic.rs:71 → 84` | `&&` / `\|\|` court-circuit | **oui** |
| `loops/range/mod.rs:183 → 251` | φ d'en-tête de boucle, **incoming du back-edge ajouté 68 lignes plus loin** | **non** — c'est le cas deux-phases que `PhiSeal` sert |
| `ops/cmp/strings.rs:135 → 138` | 2 branches (comparaison nullable) | **oui** |

Plus 2 `phi()` directs :

- `alloc/refcount/mod.rs:351` — φ multi-incoming, pas un diamant
- `ops/magic_div.rs:133` — φ de sélection de chemin, à vérifier

**7 des 8 sites sont des diamants 2-voies** et pourraient passer par
`Diamond::seal`, qui gère en plus les formes *une-branche-morte* et
*deux-branches-mortes* — que chaque site rejoue à la main aujourd'hui (ou
n'implémente pas, laissant un φ à 1 incoming quand il devrait y avoir un
`unreachable`).

#### Plan d'adoption

`Diamond::seal` prend `(Option<value>, Option<exit_block>)` par branche. Les 7
sites tiennent déjà ces deux informations dans des variables locales ; la
migration est mécanique. Le gain n'est pas le nombre de lignes — c'est que
**la forme « les deux branches sont mortes »** est traitée uniformément au lieu
d'être oubliée site par site.

#### Watchdog — `check_phi_seal_only_two_phase.sh`

Motif : un `phi_seal` dont l'`add_incoming` **et** le `seal` sont dans le même
bloc de fonction, sans instruction `br`/`cond_br` intercalée émise entre le
`phi_seal` et le premier `add_incoming`, est un diamant, pas un φ deux-phases.
C'est trop fin pour un grep. **Le gate réaliste est un plafond de sites** :

```bash
# Le nombre de `phi_seal(` en production doit rester ⩽ N (aujourd'hui : 1,
# après migration — le φ d'en-tête de `loops/range/mod.rs`). Un nouveau
# `phi_seal` est un diamant écrit à la main jusqu'à preuve du contraire :
# ajouter l'entrée à l'allowlist avec sa justification d'une ligne.
```

C'est le modèle de `check_unsupported_in_codegen.sh` (plafonnement de sites),
déjà éprouvé dans ce dépôt. Fixtures : un fichier avec `N+1` `phi_seal`
(rejeté), un avec `N` (accepté).

---

### M3 — `DenseMap` : 4 `HashMap<u32, _>` restants

**Adoption actuelle : 2 sites** (`ctx/emit_state.rs:176,179`), plus
`builtins::BuiltinDispatcher` en interne.

| Site | Clé | Valeur `Copy` ? | Migrable ? |
|---|---|---|---|
| `ctx/emit_state.rs:325` `local_load_cache` | `u32` (`LocalId.0`) | `BasicValueEnum` = `Copy` | **oui** |
| `ctx/emit_state.rs:374` `pending_local_stores` | `u32` (`LocalId.0`) | `InstructionValue` = `Copy` | **oui** |
| `types.rs:19` `user_types` | `u32` (`TypeId.0`) | `StructType` = `Copy` | **oui** |
| `optimization/metadata/tbaa/tree.rs:60` `struct_nodes` | `u32` (`TypeId.0`) | `MdNode` = `Copy` | **oui** |

Les 4 sont keyés par un id monotone minté par la table write-once de sema — le
cas exact pour lequel `DenseMap` existe. Le mécanisme est prouvé (`slot.rs`).

⚠️ **Contrainte à vérifier avant migration** : la mémoire
`for_of_induction_localid_holes` note que `f.locals` a des trous. `DenseMap`
les gère (`None` padding), donc c'est sans risque — mais `local_load_cache`
est vidé à chaque rotation de bloc, et `DenseMap::clear()` **n'existe pas**.
Il faut l'ajouter au kernel (voir §Moteurs à créer, `DenseMap::clear`).

`tbaa/tree.rs` a aussi `field_tags: HashMap<(u32, u64), MdNode>` — clé
composite, **non migrable** vers `DenseMap` en l'état.

#### Watchdog — `check_no_u32_hashmap_in_codegen.sh`

Motif, écrit contre la forme formatée (rustfmt garde `HashMap<u32, X>` sur une
ligne tant qu'elle tient dans 100 colonnes, mais casse `HashMap<
u32,` au-delà) :

```
HashMap<[[:space:]]*u32[[:space:]]*,
```
avec le mode multiline de `rg` (`-U`) pour attraper la forme cassée.
Allowlist : les clés composites.

Fixture rejetée : `struct S { m: HashMap<u32, i32> }`.
Fixture acceptée : `struct S { m: DenseMap<i32>, c: HashMap<(u32, u64), i32> }`.

---

### M4 — `BlockScopedCache` : 9 caches montés à la main, **et deux tests vides**

`ctx/block_caches.rs`, `ctx/emit_state.rs:320-400`, `ctx/cache_api.rs`,
`ctx/cache_api_array_spill.rs`, `ctx/cache_keys.rs`.

`rotate_for_new_block` (`block_caches.rs:52-63`) énumère les 9 champs à la main.
Le doc du module dit qu'« un cache oublié se voit comme un miscompile
silencieux en code branchy », et que les deux tests l'attrapent.

**Les deux tests ne l'attrapent pas.** `block_caches.rs:111` :

```rust
state.caches.local_load_cache.reserve(1);   // réserve de la CAPACITÉ
BlockCacheRegistry::new(&mut state).rotate_for_new_block();
assert!(state.caches.local_load_cache.is_empty());   // vrai avant ET après
```

`reserve(1)` n'insère **rien**. La map est vide avant l'appel ; l'assertion
tient même si `rotate_for_new_block` a un corps vide. Idem pour
`clear_all_fn_scope_caches_empties_every_fn_scope_cache` (`block_caches.rs:139-141`).
Le commentaire l'avoue à demi-mot (« Seeding needs an inkwell context … we
pre-populate by reservation only ») sans en tirer la conséquence : **ces deux
tests certifient du code cassé.**

C'est la doctrine CLAUDE.md littéralement : *« A test must be shown to fail
without the fix. »* → **P0-3** dans ce périmètre.

#### Correctif immédiat (sans le moteur)

Le blocage invoqué — « on ne peut pas seeder un `BasicValueEnum` sans contexte
inkwell » — est faux : un `Context::create()` local dans le test suffit, comme
tous les autres tests du fichier le font ailleurs dans le crate. Ou plus simple :
seeder avec des clés dont la valeur est construite depuis un contexte de test,
et asserter `len() > 0` **avant** la rotation.

#### Le moteur — `BlockScopedCache`

L'énumération manuelle des 9 champs est la vraie dette. Un moteur kernel :

```rust
// axle_codegen_kernel::scoped_cache

/// Portée de validité d'un cache de valeurs SSA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheScope {
    /// Valide dans un seul bloc de base ; invalidé au changement de bloc.
    Block,
    /// Valide sur toute la fonction (l'entrée domine chaque usage) ;
    /// invalidé seulement par un appel qui peut faire fuir un alias.
    Function,
}

/// Un cache clé→valeur portant sa propre portée, enregistré dans un
/// [`ScopedCacheSet`] qui l'invalide sans que personne ne l'énumère.
pub trait ScopedCache {
    fn scope(&self) -> CacheScope;
    fn clear(&mut self);
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool { self.len() == 0 }
}

/// Registre hétérogène de caches. `rotate_for_new_block` vide tout ce qui
/// est `Block` ; `clear_alias_leaking` vide tout, sans liste à tenir.
pub struct ScopedCacheSet<'a> {
    caches: Vec<&'a mut dyn ScopedCache>,
}

impl<'a> ScopedCacheSet<'a> {
    pub fn new() -> Self { Self { caches: Vec::new() } }
    pub fn add(&mut self, c: &'a mut dyn ScopedCache) -> &mut Self { self.caches.push(c); self }
    pub fn rotate_for_new_block(&mut self) {
        for c in &mut self.caches {
            if c.scope() == CacheScope::Block { c.clear(); }
        }
    }
    pub fn clear_alias_leaking(&mut self) {
        for c in &mut self.caches { c.clear(); }
    }
    /// Nombre total d'entrées vivantes — la mesure qu'un test doit lire pour
    /// prouver qu'une rotation a *réellement* vidé quelque chose.
    pub fn live_entries(&self) -> usize { self.caches.iter().map(|c| c.len()).sum() }
}
```

`live_entries()` est la pièce qui rend le test honnête : `assert!(set.live_entries() > 0)`
avant la rotation, `assert_eq!(set.live_entries(), 0)` après. Un cache oublié
dans l'`add(…)` fait échouer le premier assert.

**Toujours une liste à tenir** — celle des `add(…)`. La différence : elle est
au même endroit que la déclaration des champs, et le compteur la rend testable.

#### Watchdog — `check_block_cache_registered.sh`

Motif : tout champ de `BlockCaches` doit apparaître dans exactement un `add(`
du constructeur du `ScopedCacheSet`. Un diff de deux listes extraites par `awk`
(champs de la struct vs arguments de `add`). Fixture rejetée : ajouter un champ
sans son `add`. Fixture acceptée : les deux listes égales.

---

### M5 — `AttrPlan` : 11 dérivateurs séquentiels + un catalogue déconnecté

`functions/declare.rs:58-113` orchestre à la main :

```
apply_target_attrs → inline_hint::apply_if_trivial → fn_attrs::apply
→ annotated::apply → nullness::apply → dereferenceable::apply → ref_attrs::apply
→ return_attrs::apply → apply_nounwind_if_pure → apply_purity_attrs
→ apply_native_readonly_query → apply_cold_attr → call_conv::apply_to_decl
```

Treize appels, dont l'**ordre n'est pas neutre** : `apply_nounwind_if_pure`
stampe `nounwind` sur les natives *avant* que `apply_native_readonly_query`
consulte le catalogue ; `return_attrs::apply` est conditionné par `!f.is_native`
tandis que `apply_cold_attr` teste `f.is_native` à l'intérieur. Trois politiques
« natif ou pas » écrites à trois endroits différents.

Et `runtime_attrs::CATALOG` (2 288 lignes, `attrs/runtime_attrs.rs`) est une
**seconde table**, keyée par nom de symbole, décrivant le même concept
(« quels attributs mérite cette fonction »).

> Note : la §« Hors périmètre » de `responsibility-audit.md` a déjà tranché que
> `CATALOG` n'est **pas** un landmine (il décrit la bibliothèque runtime figée,
> pas un fait par programme). Cette section ne rouvre pas ce point ; elle note
> seulement que l'orchestration côté `declare.rs` gagnerait à consommer les deux
> sources par une seule structure.

#### Le moteur — `AttrPlan`

Voir §Moteurs à créer pour l'API complète. Principe : `declare.rs` **calcule**
un plan (données pures, testable sans LLVM), puis l'**applique** en un appel.

---

### M6 — `type_size_i64` : 16 `.size_of()` bruts, deux normalisations différentes

`alloc/heap.rs:349-360` définit `struct_size_i64` qui normalise en `i64` :

```rust
let size = st.size_of().ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))?;
Ok(cg.ir().int_z_extend_or_bit_cast(size, i64_ty, labels::LL_ALLOC_SIZE)?)
```

`alloc/transitions.rs:68` et `:121` appellent `st.size_of()` **cru** pour le
**même** argument de `axle_shared_alloc`. Sur cible 64 bits `size_of()` rend
déjà un `i64` — donc ça marche aujourd'hui. Sur une cible 32 bits, l'un
normalise et l'autre passe un `i32` à une signature `i64` : `verify()` rejette.

Les 16 sites (comptés, hors tests) :
`aggregates/array/alloc.rs:300,356` · `aggregates/array/fill.rs:66` ·
`alloc/heap.rs:354` · `alloc/transitions.rs:68,121` ·
`concurrency/await_op.rs:312` · `concurrency/coro_create.rs:59` ·
`concurrency/join_create.rs:66` · `concurrency/spawn.rs:277` ·
`concurrency/thunk.rs:378` · `loops/idiom.rs:91,196,222` ·
`mem/array_size.rs:80` (+1)

#### Le moteur

`FnBuilder::type_size_i64(ty) -> IrResult<IntValue>` dans le kernel — voir
§Moteurs à créer. Une seule normalisation, un seul `Shape` pour le type non
dimensionnable.

#### Watchdog — `check_no_raw_size_of.sh`

Motif contre la forme formatée (rustfmt casse systématiquement `.size_of()` sur
sa propre ligne quand la chaîne dépasse) :

```
^\s*\.size_of\(\)$        # forme cassée
|\.size_of\(\)            # forme inline
```
Exemption : le kernel. Fixture rejetée : `let n = st.size_of()...;`.
Fixture acceptée : `let n = cg.ir().type_size_i64(st)?;`.

---

### M7 — `Abi64Encoding` : deux `match` symétriques tenus par commentaire

`concurrency/thunk.rs:295` `widen_value_to_i64` et
`concurrency/await_op.rs:219` `narrow_i64_to_hir_type`.

Deux `match` d'environ 13 bras chacun, l'un l'inverse de l'autre, dont la
symétrie n'est garantie que par un commentaire. Un type HIR ajouté d'un côté et
oublié de l'autre produit un encodage/décodage asymétrique — donc une valeur
corrompue à travers la frontière `spawn`/`await`, sans diagnostic.

**C'est le pire risque de cette liste**, parce que la corruption traverse un
thread et se manifeste loin de sa cause.

Voir §Moteurs à créer (`Abi64Encoding`) : le correctif est de **dériver la
seconde direction de la première** plutôt que de la réécrire.

---

### M8 — `HeapStructLayout` : `SpawnArgsLayout` généralise déjà, 4 sites le réécrivent

`concurrency/spawn_args_layout.rs` fait pack/unpack d'un frame hétérogène sur le
tas. Le même shape est réécrit à la main :

- `concurrency/join_create.rs:64` (frame de join, type construit ligne 126)
- `concurrency/join_resume.rs:70` (unpack du même frame)
- `concurrency/thunk.rs:370` (boxing de résultat composite)
- `concurrency/await_op.rs:303` (unboxing du même)

Aggravant, noté dans `responsibility-audit.md` §P3 et confirmé :
`join_create.rs:126` `join_frame_type` construit un `{i64, ptr, i64, ptr}`
**à la main**, alors que tout autre frame async est un vrai
`HirTypeDef::Struct` enregistré par sema (`async_lowering/frame.rs:85`). Un
frame non enregistré échappe à la TBAA struct-path, au `dereferenceable`, et à
toute la machinerie de layout — il est opaque à LLVM.

---

### M9 — `unwind_to_loop_edge` : `lower_break` / `lower_continue` verbatim

`stmt/break_continue.rs:21-44` et `:46-69`. Les deux fonctions sont
**identiques** hors la dernière ligne (`target.break_block` vs
`target.continue_block`) :

```
1. emit_finallies_above_depth(target.finally_depth)
2. if current_block_is_terminated() { return }
3. flush_pending_defers_above_depth(target.defer_depth)
4. emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)
5. emit_cleanups_above_depth(target.cleanup_depth)
6. if let Some(mark) = target.arena_mark { emit_arena_reset_to_mark(mark) }
7. br(target.<edge>)
```

**L'ordre est porteur** : un `synchronized(m) { defer X; break; }` doit exécuter
le `defer` puis relâcher le mutex, pas l'inverse. Deux copies ⇒ une divergence
d'ordre future est invisible.

`ctx/cleanup/unwind_chain.rs` existe déjà pour la sortie de fonction : c'est le
même moteur, avec une borne de profondeur différente.

---

### M10 — `end_of_iteration_teardown` : deux copies, **déjà divergentes**

`loops/mod.rs:192-200` et `loops/range/mod.rs:308-317`.

Les deux font : `emit_owned_ffi_string_frees_above_depth` puis
`emit_arena_reset_to_mark`, gardés par `!current_block_is_terminated()`.

**Ni l'un ni l'autre n'appelle `emit_cleanups_above_depth`**, alors que
`lower_break`/`lower_continue` le font (étape 5 ci-dessus). L'asymétrie est
probablement correcte (les cleanups de bloc sont émis par le lowering de bloc
en fin de portée) — mais **rien ne l'écrit**, et les trois séquences sont
maintenues à la main. C'est exactement ce qu'un moteur unique avec un paramètre
`TeardownScope` rendrait explicite.

---

## Moteurs à créer

API Rust complète : signatures, types, invariants, erreurs typées, migration.

### E1 — `FnBuilder::int_add_flags` (ferme P1-2, supprime un `unsafe` du pilote)

```rust
// axle_codegen_kernel/src/builder/arith.rs

/// Les drapeaux de non-débordement portés par une addition entière.
///
/// `nsw` (no signed wrap) et `nuw` (no unsigned wrap) sont indépendants et
/// cumulables : une induction prouvée dans `[0, hi)` avec `hi < TYPE_MAX`
/// porte les deux, ce qui est la forme canonique que SCEV / IndVarSimplify
/// reconnaissent pour l'élargissement en i64.
///
/// Un drapeau faux ne produit pas une valeur fausse : il produit `poison`,
/// et toute utilisation de ce `poison` dans une branche est de l'UB
/// immédiat. Le caller porte la preuve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntWrapFlags {
    /// Le débordement **signé** est impossible.
    pub nsw: bool,
    /// Le débordement **non signé** est impossible.
    pub nuw: bool,
}

impl IntWrapFlags {
    /// Aucun drapeau — sémantique two's-complement enveloppante.
    pub const WRAPPING: Self = Self { nsw: false, nuw: false };
    /// `nsw` seul : bornes de signe inconnu, pas de débordement signé.
    pub const NSW: Self = Self { nsw: true, nuw: false };
    /// Les deux : bornes prouvées non négatives ET sous le maximum du type.
    pub const NSW_NUW: Self = Self { nsw: true, nuw: true };
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `lhs + rhs` portant exactement les drapeaux demandés.
    ///
    /// Remplace la séquence « `build_int_nsw_add` puis patch `LLVMSetNUW`
    /// en `unsafe` » : inkwell n'expose aucun constructeur portant les deux
    /// drapeaux, donc le patch vit ici, dans le crate qui possède déjà
    /// l'exemption `unsafe`, plutôt que dans chaque lowerer.
    ///
    /// # Errors
    /// Propage un [`BuilderError`] inkwell ;
    /// [`IrError::Shape`] si l'instruction produite n'est pas une `add`
    /// (invariant que le patch de drapeau suppose).
    pub fn int_add_flags(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        flags: IntWrapFlags,
        name: &str,
    ) -> IrResult<IntValue<'ctx>>;
}
```

**Migration** : `loops/range/latch.rs:52-71` devient

```rust
let flags = match nuw {
    InductionNuw::Allowed => IntWrapFlags::NSW_NUW,
    InductionNuw::Forbidden => IntWrapFlags::NSW,
};
cg.ir().int_add_flags(i_int, one, flags, labels::LL_LOOP_IND_INC)
```

et le bloc `unsafe` + l'import `llvm_sys` disparaissent du pilote.

**Emplacement du `unsafe`** : `builder/gep.rs` porte déjà l'unique
`#![allow(unsafe_code)]`. Deux options : (a) un second module
`builder/flags.rs` avec sa propre exemption documentée, (b) préférable —
utiliser `build_int_nsw_add` puis `build_int_nuw_add` ne fonctionne pas
(ce sont deux instructions). L'option (a) est la bonne, avec le même
raisonnement écrit que `gep.rs`.

---

### E2 — `MdNode::distinct_self_referential` (ferme P1-6)

```rust
// axle_codegen_kernel/src/metadata.rs

impl<'ctx> MdNode<'ctx> {
    /// Construit le nœud auto-référentiel `distinct !{<self>, ops…}` que les
    /// consommateurs LLVM identifiant par **identité** (`!llvm.loop`,
    /// `!llvm.access.group`, la racine TBAA) exigent.
    ///
    /// LLVM uniquifie les tuples de métadonnées : deux `!{!"x"}` structurellement
    /// identiques deviennent une seule instance, et `!llvm.loop` ne peut plus
    /// distinguer deux boucles. La forme canonique de clang épingle l'identité
    /// par une auto-référence en slot 0 ; inkwell 0.9 n'expose pas
    /// `metadata_node_distinct`, donc le slot 0 est réécrit en place.
    ///
    /// Le caller fournit **uniquement** les opérandes de propriété : le slot 0
    /// est réservé et rempli ici. C'est ce qui rend l'erreur d'un caller
    /// oubliant le placeholder — et donc écrasant sa première propriété —
    /// inexprimable.
    ///
    /// # Errors
    /// [`IrError::Shape`] si LLVM ne rend pas de forme-nœud pour la valeur
    /// construite (impossible sur un `metadata_node`, gardé par ceinture).
    pub fn distinct_self_referential(
        ctx: &'ctx Context,
        properties: &[BasicMetadataValueEnum<'ctx>],
    ) -> IrResult<MdNode<'ctx>>;
}
```

**Migration** :

- `optimization/metadata/distinct_md.rs` **disparaît entièrement** (168 lignes,
  dont un bloc `unsafe` llvm-sys et une garde de bornes rejouée).
- `loops/metadata.rs` construit son nœud par
  `MdNode::distinct_self_referential(ctx, &props)?`, sans placeholder à insérer
  ni à compter.
- `MdNode::into_raw()` **est supprimé** — c'était sa seule raison d'être.
  Le kernel redevient hermétique.

L'implémentation porte le second `#[allow(unsafe_code)]` du crate, avec le même
paragraphe de justification que `gep.rs` : « l'alternative est que chaque site
du back-end re-dérive la réécriture d'opérande ».

---

### E3 — `FnBuilder::type_size_i64` (ferme M6)

```rust
// axle_codegen_kernel/src/builder/ops.rs

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Taille ABI de `ty` en octets, normalisée en `i64` — l'opérande que
    /// toute signature d'allocateur du runtime attend.
    ///
    /// inkwell rend `size_of()` à la largeur de pointeur de la cible (`i32`
    /// sur une cible 32 bits), donc une valeur non normalisée passée à une
    /// signature `i64` est un mismatch que seul `verify()` rejette. Cette
    /// méthode est la **seule** conversion : un site qui appelle
    /// `ty.size_of()` directement rouvre le canal de dérive.
    ///
    /// # Errors
    /// [`IrError::Shape`] quand `ty` n'a pas de taille statique (un type
    /// opaque, une fonction) ; propage un [`BuilderError`] de l'extension.
    pub fn type_size_i64<T: BasicType<'ctx>>(&self, ty: T) -> IrResult<IntValue<'ctx>>;

    /// Alignement ABI de `ty` **en constante `i64`**, pour le même usage.
    /// Distinct de [`AbiLayout::abi_alignment`], qui rend un `u32` Rust :
    /// celui-ci rend une valeur SSA prête à passer en argument.
    pub fn type_align_i64<T: BasicType<'ctx>>(&self, ty: T) -> IrResult<IntValue<'ctx>>;
}
```

**Migration** : les 16 sites `.size_of()` deviennent `cg.ir().type_size_i64(st)?`.
`alloc/heap.rs:349-360` `struct_size_i64` est supprimé (il devient l'API kernel).

---

### E4 — `Abi64Encoding` : dériver la symétrie au lieu de l'écrire deux fois (ferme M7)

Le point clé : **une seule table**, et les deux directions en sont dérivées.

```rust
// axle_codegen/src/hir_codegen/concurrency/abi64.rs  (côté pilote — il nomme HirType)

/// Comment une valeur Axle traverse la frontière `i64` de l'ABI de tâche
/// (`spawn` rend un handle, `await` rend un `i64` brut à renarrower).
///
/// **Une seule** valeur décide des DEUX directions : `widen` et `narrow` lisent
/// ce même encodage, donc un `HirType` ajouté sans son encodage est un échec de
/// compilation (le `match` est exhaustif) et non une asymétrie silencieuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Abi64Encoding {
    /// Entier de `bits` bits, élargi/rétréci en préservant le **signe**.
    SignedInt { bits: u32 },
    /// Entier de `bits` bits, élargi/rétréci en **zéro-extension**
    /// (`Bool` stocké en i8, `Char` en i32, les entiers non signés).
    UnsignedInt { bits: u32 },
    /// Flottant `bits` bits, transporté par `bitcast` vers/depuis `i64`
    /// (aucune conversion de valeur — le motif binaire est préservé).
    FloatBits { bits: u32 },
    /// Pointeur, transporté par `ptrtoint` / `inttoptr`.
    Pointer,
    /// Agrégat : boxé sur le tas, l'`i64` porte l'adresse de la boîte.
    /// `layout` décrit ce que le boxing doit empaqueter.
    Boxed,
    /// `Unit` — la valeur est un zéro conventionnel, rien à transporter.
    Unit,
}

/// L'unique table `HirType` → encodage. Exhaustive par construction : un
/// nouveau variant de `HirType` casse la compilation ici, à un seul endroit.
///
/// # Errors
/// [`CodegenError`] pour un type qui ne peut pas traverser la frontière
/// (un type générique non substitué), avec le diagnostic nommant le type.
pub(super) fn abi64_encoding(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
) -> Result<Abi64Encoding, CodegenError>;

/// Élargit `v` (de type `ty`) vers l'`i64` de l'ABI de tâche.
///
/// # Errors
/// Propage l'encodage ; [`CodegenError`] si `v` n'a pas la forme LLVM que
/// l'encodage annonce (le mismatch sema↔codegen, surfacé, pas subi).
pub(super) fn widen_to_abi64<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
    ty: &HirType,
) -> Result<IntValue<'ctx>, CodegenError>;

/// Rétrécit l'`i64` de l'ABI de tâche vers la forme LLVM de `ty`.
/// **Inverse exact** de [`widen_to_abi64`] : les deux lisent
/// [`abi64_encoding`], donc la réciprocité est structurelle.
///
/// # Errors
/// Comme ci-dessus.
pub(super) fn narrow_from_abi64<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    raw: IntValue<'ctx>,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError>;
```

**Le test de propriété qui verrouille la réciprocité** (§Tests à écrire) :
pour chaque variante d'`Abi64Encoding`, `narrow(widen(v)) == v` sur une valeur
témoin. Aujourd'hui aucun test ne peut l'exprimer, parce que les deux `match`
n'ont pas de vocabulaire commun.

---

### E5 — `HeapStructLayout` (ferme M8)

```rust
// axle_codegen_kernel/src/heap_layout.rs  (L0 : ne nomme que des types inkwell)

/// Un champ d'un frame hétérogène alloué sur le tas : son type LLVM et le nom
/// de son slot (pour les labels d'IR). L'**index** est sa position dans le
/// `HeapStructLayout` — jamais un nombre écrit au site d'appel.
#[derive(Debug, Clone, Copy)]
pub struct HeapField<'ctx> {
    pub ty: BasicTypeEnum<'ctx>,
    pub label: &'static str,
}

/// Layout d'un frame `{ f0, f1, … }` alloué sur le tas, avec ses opérations
/// d'empaquetage / dépaquetage.
///
/// Le moteur derrière `SpawnArgsLayout` généralisé : le frame de join, le
/// boxing de résultat composite, et tout futur frame partagent une seule
/// implémentation de « GEP le champ i, store / load ». Le crux est le même que
/// pour [`ElemGep`] : l'index et le type ne peuvent pas diverger, parce que
/// c'est le layout qui rend les deux.
pub struct HeapStructLayout<'ctx> {
    struct_ty: StructType<'ctx>,
    fields: Vec<HeapField<'ctx>>,
}

impl<'ctx> HeapStructLayout<'ctx> {
    /// Construit le layout et le `StructType` correspondant.
    pub fn new(ctx: &'ctx Context, fields: Vec<HeapField<'ctx>>) -> Self;

    /// Le type LLVM du frame, pour l'allocation.
    pub fn struct_type(&self) -> StructType<'ctx>;

    /// Taille ABI du frame, en `i64` — l'argument de l'allocateur.
    pub fn size_i64(&self, fb: &FnBuilder<'ctx, '_>) -> IrResult<IntValue<'ctx>>;

    /// Écrit `value` dans le champ `index` du frame à `base`.
    ///
    /// # Errors
    /// [`IrError::Shape`] si `index` est hors du layout, ou si le type de
    /// `value` diffère du type déclaré du champ — le mismatch que le
    /// pack/unpack manuel ne détecte pas.
    pub fn store_field<V: BasicValue<'ctx>>(
        &self, fb: &FnBuilder<'ctx, '_>, base: PointerValue<'ctx>, index: u32, value: V,
    ) -> IrResult<()>;

    /// Lit le champ `index` du frame à `base`, à son type déclaré.
    ///
    /// # Errors
    /// [`IrError::Shape`] si `index` est hors du layout.
    pub fn load_field(
        &self, fb: &FnBuilder<'ctx, '_>, base: PointerValue<'ctx>, index: u32,
    ) -> IrResult<BasicValueEnum<'ctx>>;

    /// Empaquette `values` dans l'ordre du layout, en un seul passage.
    ///
    /// # Errors
    /// [`IrError::Shape`] si le nombre de valeurs diffère du nombre de champs
    /// (l'oubli qu'un pack manuel commet en silence), ou si un type diverge.
    pub fn pack(
        &self, fb: &FnBuilder<'ctx, '_>, base: PointerValue<'ctx>, values: &[BasicValueEnum<'ctx>],
    ) -> IrResult<()>;

    /// Dépaquette tous les champs dans l'ordre du layout.
    pub fn unpack(
        &self, fb: &FnBuilder<'ctx, '_>, base: PointerValue<'ctx>,
    ) -> IrResult<Vec<BasicValueEnum<'ctx>>>;
}
```

`pack` refusant un nombre de valeurs différent est le point : c'est l'erreur que
`join_create.rs:64` / `join_resume.rs:70` peuvent commettre aujourd'hui sans que
rien ne le dise.

**Point complémentaire (hors kernel)** : `join_frame_type` (`join_create.rs:126`)
doit devenir un vrai `HirTypeDef::Struct` `__JoinFrame$n` enregistré par sema,
comme `async_lowering/frame.rs:85` le fait déjà. Sinon le frame reste opaque à
la TBAA struct-path et au `dereferenceable`.

---

### E6 — `unwind_to_loop_edge` + `end_of_iteration_teardown` (ferment M9, M10)

Côté pilote (il nomme `ProgramCodegen` et les profondeurs HIR) :

```rust
// axle_codegen/src/hir_codegen/ctx/cleanup/loop_edge.rs

/// Quelle arête de boucle la séquence de démontage précède.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum LoopEdge {
    /// `break` — sortir de la boucle vers son bloc de sortie.
    Break,
    /// `continue` — atteindre la cible de continuation.
    Continue,
    /// Fin d'itération normale (chute vers le latch). Ne branche pas :
    /// l'incrément et le back-edge sont émis par l'appelant après.
    Iteration,
}

/// Démonter les ressources introduites dans le corps de boucle, puis brancher
/// sur l'arête demandée.
///
/// **L'ordre des étapes est le contrat**, pas un détail :
/// 1. `finally` de chaque `try` ouvert dans le corps — un `finally` qui sort
///    abruptement termine le bloc et **supplante** l'arête demandée ;
/// 2. si le bloc est désormais terminé, s'arrêter là ;
/// 3. `defer` enregistrés dans le corps ;
/// 4. libération des `AxleString` possédées non échappantes ;
/// 5. cleanups LLVM (déverrouillage de mutex, …) ;
/// 6. rembobinage de l'arène au repère d'itération ;
/// 7. la branche (sauf pour [`LoopEdge::Iteration`]).
///
/// Un `synchronized(m) { defer X; break; }` exige que 3 précède 5 : le `defer`
/// s'exécute **dans** la section critique. Inverser 3 et 5 déverrouille avant
/// le corps du defer — une course, pas un crash, donc invisible aux tests
/// de code de sortie. C'est pourquoi la séquence vit ici, une fois.
///
/// # Errors
/// Propage toute erreur d'émission d'une des étapes.
pub(in crate::hir_codegen) fn unwind_to_loop_edge(
    cg: &mut ProgramCodegen<'_, '_>,
    edge: LoopEdge,
) -> Result<(), CodegenError>;
```

`lower_break` = `unwind_to_loop_edge(cg, LoopEdge::Break)`.
`lower_continue` = `unwind_to_loop_edge(cg, LoopEdge::Continue)`.
`loops/mod.rs:192` et `loops/range/mod.rs:308` = `unwind_to_loop_edge(cg, LoopEdge::Iteration)`.

**Ce que ça révèle immédiatement** : `LoopEdge::Iteration` devra soit exécuter
l'étape 5 (`emit_cleanups_above_depth`) que les deux copies actuelles omettent,
soit la sauter explicitement avec une ligne de justification. Aujourd'hui,
personne n'a à choisir — l'asymétrie existe sans décision.

---

### E7 — `DenseMap::clear` + borne (ferment M3, P2-8)

```rust
impl<T: Copy> DenseMap<T> {
    /// Vide toutes les entrées sans libérer la capacité — la forme dont un
    /// cache par bloc a besoin à chaque rotation (l'allocation est réutilisée
    /// d'un bloc au suivant).
    pub fn clear(&mut self);

    /// Nombre d'entrées **occupées** (pas la longueur du vec sous-jacent).
    /// C'est la mesure qu'un test de rotation doit lire pour prouver qu'il a
    /// réellement vidé quelque chose.
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;

    /// Insertion bornée : refuse une clé au-delà de `max_key` plutôt que
    /// d'allouer `max_key + 1` slots.
    ///
    /// # Errors
    /// `Err(id)` quand `id > max_key`. Le caller — qui connaît sa borne d'ids
    /// (`next_local_id`, le nombre de builtins enregistrés) — décide du
    /// diagnostic.
    pub fn try_insert(&mut self, id: u32, value: T, max_key: u32) -> Result<Option<T>, u32>;
}
```

---

### E8 — `AttrPlan` (ferme M5)

```rust
// axle_codegen/src/hir_codegen/optimization/attrs/plan.rs

/// Tout ce qu'une fonction mérite au niveau LLVM, **calculé** avant d'être
/// **appliqué**. Séparer les deux rend la dérivation testable sans contexte
/// LLVM (c'est un `PartialEq` de données) et rend l'ordre d'application
/// non porteur — aujourd'hui treize appels dont l'ordre est tacite.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::hir_codegen) struct FnAttrPlan {
    /// Attributs sans opérande, dans l'ordre de déclaration (l'ordre
    /// d'attachement LLVM n'a pas d'effet, donc un `Vec` suffit).
    pub fn_attrs: Vec<AttrKind>,
    /// `memory(…)`, quand la pureté est connue.
    pub memory: Option<MemoryEffectSpec>,
    /// `allocsize(elt[, num])`, pour un allocateur.
    pub allocsize: Option<(u32, Option<u32>)>,
    /// Attributs de chaîne (`"target-cpu"`, `"target-features"`).
    pub strings: Vec<(String, String)>,
    /// Convention d'appel, `None` = la convention C par défaut.
    /// **Doit être appliquée symétriquement au site d'appel** — le plan la
    /// porte pour que les deux côtés lisent la même valeur.
    pub call_conv: Option<u32>,
    /// Par paramètre (index de slot LLVM, déjà post-`skip(1)`).
    pub params: Vec<ParamAttrPlan>,
    /// Position de retour.
    pub ret: ReturnAttrPlan,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::hir_codegen) struct ParamAttrPlan {
    pub slot: u32,
    pub attrs: Vec<AttrKind>,
    /// `dereferenceable(n)` — `n` est une **borne inférieure vraie**.
    pub dereferenceable: Option<u64>,
    /// `align(n)` — `n` est une puissance de deux non nulle **et** un
    /// alignement réellement garanti. Sur-déclarer est de l'UB.
    pub align: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::hir_codegen) struct ReturnAttrPlan {
    pub attrs: Vec<AttrKind>,
    pub dereferenceable: Option<u64>,
}

/// Dériver le plan depuis le HIR stampé. **Aucune émission d'IR** : c'est une
/// projection pure des champs sema, donc testable sur des `HirFunction`
/// construits à la main sans contexte LLVM.
///
/// La politique « native vs Axle » est décidée **ici, une fois** — aujourd'hui
/// trois sites (`declare.rs:96`, `:107`, `:167`) la réimplémentent chacun.
pub(in crate::hir_codegen) fn plan_fn(
    cg: &ProgramCodegen<'_, '_>,
    f: &HirFunction,
    effective_return: &HirType,
    effective_params: &[HirParameter],
) -> FnAttrPlan;

/// Appliquer le plan. Le seul point qui touche inkwell.
///
/// # Errors
/// [`CodegenError`] si le kernel refuse un opérande (un `align` non
/// puissance-de-deux — voir P1-5).
pub(in crate::hir_codegen) fn apply_fn_plan<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    plan: &FnAttrPlan,
) -> Result<(), CodegenError>;
```

**Le gain qui compte** : `plan_fn` étant une fonction pure d'un `HirFunction`
vers un `FnAttrPlan` `PartialEq`, on peut écrire
`assert_eq!(plan_fn(&cg, &f, …), expected_plan)` — un test qui **échoue** si un
dérivateur change de politique. Aujourd'hui les tests d'attributs lisent l'IR
imprimée en cherchant des sous-chaînes, ce qui rate un attribut posé sur le
mauvais slot dès que deux slots existent.

---

## Métadonnées LLVM

**Question directrice** : quel fait sema est déjà connu, et quelle métadonnée
n'est pas émise malgré lui ?

### Inventaire des faits stampés par sema (mesuré)

| Champ / table | Porteur | Consommé par codegen ? |
|---|---|---|
| `ParamAbiAttrs.{nonnull,noundef,noalias,readonly,writeonly,nocapture}` | `HirParameter` | **oui** (4 modules) |
| `LoadAbiAttrs.{nonnull,dereferenceable}` | `HirExpr` (field/index) | **oui** |
| `HirLocal.{slot_class,owns_ffi_string,static_buf_count,load_nonnull}` | `HirLocal` | **oui** (12 / 3 sites) |
| `HirFunction.{may_throw,fp_mode,inline_hint,returns_fresh_alloc,nonneg_locals,returns_owned_string}` | `HirFunction` | oui, **sauf `nonneg_locals` (0) et `returns_owned_string` (0)** |
| `HirProgram.purity` (`no_free`, `no_sync`, `memory_effect`) | table | **oui** |
| `HirProgram.termination` (`will_return`, `must_progress`) | table | **oui** |
| `HirProgram.cold_functions`, `cold_if_arms` | tables | **oui** |
| `HirProgram.nonneg_values: HashMap<HirNodeId, Interval>` | table | **partiellement** — 12 références, toutes pour `@llvm.assume` d'argument et le choix signé/non signé de la division magique |
| `HirProgram.tail_call_sites` | table | **non** (0 référence ; `set_tail_call` est posé sur un autre critère, `expr/calls.rs:171`) |
| `HirProgram.class_invariants` | table | **non** (0 référence dans tout `axle_codegen`) |
| `HirProgram.discharged_faults` | table | **non** (0) |
| `HirProgram.div_guard_safe`, `loop_invariant_divisors`, `assume_suppressed` | tables | oui (2/3/1) |
| `HirLoopMeta.trip_count` | nœud | **oui** (`!prof`) |
| `HirType::alias_class()` | dérivé | **oui** (TBAA) |
| `HirIndex.idx_signedness` | nœud | **oui** |

### La grande table

Légende : **fait requis** = ce qui doit être vrai pour que la métadonnée soit
sonore. **Risque** = ce qui arrive si le fait est faux.

| Métadonnée | Fait requis | Déjà stampé ? | Émis ? | Gain | Risque si faux | Garde |
|---|---|---|---|---|---|---|
| `noalias` (param) | le pointeur n'est basé sur aucun autre atteignable | **oui** `ParamAbiAttrs.noalias` | **oui** `param_attrs/annotated.rs` | élevé (AA) | **miscompile silencieux** (réordonnancement illégal) | preuve sema `param_abi_attrs` |
| `noalias` (retour) | retour d'allocation fraîche + pas de second canal | **oui** `returns_fresh_alloc` | **oui** `return_attrs.rs:103` | élevé | miscompile | `returns_fresh` + move-only `own` + E0513 + E0707 (documenté `return_attrs.rs:39-65`) |
| `captures(none)` | le pointeur ne survit pas à l'appel | **oui** `.nocapture` | **oui** `ref_attrs.rs:57` | moyen (réutilisation de pile) | UAF | preuve d'échappement sema |
| `readonly` (param) | jamais écrit à travers | **oui** | **oui** | élevé | **store supprimé** | walk writes-through sema |
| `writeonly` (param) | jamais lu à travers | **oui** | **oui** | moyen | **load supprimé** | idem |
| `nonnull` (param/ret) | jamais nul | **oui** `.nonnull` / `is_nonnull_pointer` | **oui** | moyen | branche nulle supprimée | typage `Nullable<T>` + gate `!may_throw` |
| `noundef` | jamais `undef`/`poison` | **oui** | **oui** | moyen | UB propagée | gate `!may_throw` (`return_attrs.rs:95`) |
| `dereferenceable(n)` (param) | `n` octets lisibles | **oui** `.nonnull` + layout | **oui** `param_attrs/dereferenceable.rs` | élevé (hoisting) | **UB au load spéculatif** | `n` = `AbiLayout::abi_size`, jamais estimé |
| `align(n)` (param) | alignement réel ⩾ `n` | **dérivable** (`AbiLayout::abi_alignment`) | **NON** | moyen (vectorisation) | UB au premier accès désaligné | à ajouter : `n = abi_alignment(pointee)`, jamais plus |
| `!range` (load bool/char/tag) | valeur dans `[lo,hi)` | **oui** (langage) | **oui** `range_md.rs` | moyen | **poison ⇒ `unreachable`** | garde de représentabilité (**bug P2-9**) |
| **`!range` (load entier borné)** | intervalle prouvé | **oui** `nonneg_values: Interval` | **NON** | **élevé** | idem | à câbler ; le fait existe déjà |
| **`range(lo,hi)` (attribut de param, LLVM 19+)** | intervalle sur l'argument | **partiel** (`nonneg_values` sur le nœud d'argument) | **NON** | moyen | idem | idem |
| `!nonnull` (load) | pointeur chargé non nul | **oui** `LoadAbiAttrs.nonnull` / `HirLocal.load_nonnull` | **oui** `nonnull_md.rs` | moyen | branche supprimée | sema |
| `!noundef` (load) | idem | **oui** | **oui** `noundef_md.rs` | faible | UB | sema |
| `!invariant.load` | l'emplacement n'est jamais réécrit | **partiel** (2 sites câblés : tag RTTI, longueur de tableau) | **oui, partiel** | élevé (hoisting) | **valeur périmée réutilisée** | câblage site par site |
| **`!invariant.load` (champ `readonly` de classe)** | champ écrit une fois au ctor | **non stampé** | **NON** | élevé | idem | nécessite une passe sema « champ jamais réécrit après ctor » |
| `!tbaa` (plat) | classe d'alias du type | **oui** `HirType::alias_class()` | **oui** `tbaa/tree.rs` | élevé | miscompile | classes disjointes par construction |
| `!tbaa` (struct-path) | layout physique + pas d'héritage | **oui** (layout `AbiLayout`) | **oui** `tbaa/plan.rs` | élevé | **miscompile base/dérivée** | exclusion explicite de l'héritage (`plan.rs:46-51`) — raisonnement remarquable |
| **`!alias.scope` / `!noalias` (scoped)** | deux pointeurs disjoints sur une région | **AUCUN fait** | **NON** | **élevé** (boucles memcpy-like, `concat`, `fill`) | **le pire miscompile silencieux du catalogue** | nécessite une passe sema de disjonction ; **ne pas émettre sans elle** |
| `nounwind` | ne lève pas | **oui** `may_throw` | **oui** `declare.rs:293-308` | élevé | tables d'unwind fausses | ensemble `may_throw` + modèle polling |
| `willreturn` / `mustprogress` | terminaison | **oui** `termination` | **oui** `declare.rs:211-219` | moyen | boucle infinie supprimée | passe `analysis::termination` |
| `nofree` / `nosync` | pureté | **oui** `purity` | **oui** | moyen | UAF / course | passe `hir_analyses::purity` |
| `memory(...)` | effets par emplacement | **oui** `purity.memory_effect` | **oui** | élevé | **store global déplacé** | `MemoryEffectSpec` 4 emplacements + test de grille |
| `allocsize(n)` | l'argument *est* la taille | **implicite** (catalogue) | **oui** (3 sites) | moyen | analyse de tas fausse | `runtime_attrs::CATALOG` |
| `cold` | tous les chemins sortent par `throw` | **oui** `cold_functions` | **oui** | moyen | layout suboptimal (pas un miscompile) | passe `hir_analyses::cold_fn` |
| **`hot`** | fonction sur le chemin chaud | **non stampé** | **NON** (absent de `AttrKind`) | faible | — | — |
| `speculatable` | pas d'effet, exécutable inconditionnellement | **oui** (via `purity`) | **oui**, 1 site | moyen (LICM) | **effet exécuté hors garde** | `purity` |
| `!prof` (branch_weights) | profil de branche | **oui** `cold_if_arms` + `trip_count` | **oui** `branch_weights.rs` (7 profils) | moyen | layout suboptimal | poids heuristiques nommés comme tels (`UNKNOWN_LOOP_BACKEDGE_WEIGHT`) |
| `!llvm.loop` (vectorize/unroll) | annotation source | **oui** `VectorizeHint` | **oui** `loops/metadata.rs` | élevé | vectorisation illégale si le hint ment | l'utilisateur porte la preuve (`@vectorize`) |
| **`!llvm.loop.parallel_accesses` + `!llvm.access.group`** | pas de dépendance portée par la boucle | **non stampé** | **NON** | **élevé** (c'est ce qui débloque réellement le vectoriseur) | miscompile | nécessite une analyse de dépendance sema |
| **`llvm.loop.unroll.disable` / `.full`** | décision de déroulage | **partiel** (`@unroll(n)` → `UNROLL_COUNT`) | **partiel** | faible | — | — |
| `llvm.assume` | prédicat vrai au point d'insertion | **oui** `nonneg_values` | **oui, partiel** (args d'appel `expr/args.rs:93-130`, arène) | moyen | **UB immédiate si faux** | `Interval::is_nonneg` + `assume_suppressed` |
| `lifetime.start/end` | portée du slot | **oui** (`lifetime_slots`) | **oui** `intrinsics/lifetime.rs` | moyen | slot réutilisé trop tôt | tenue de la pile |
| flags fast-math | mode FP | **oui** `fp_mode` | **oui** `intrinsics/fast_math.rs` | élevé (numérique) | résultat numérique différent | `FpMode::Contract` gèle `reassoc` (mémoire sprint-11) |
| `inbounds` | l'adresse reste dans l'allocation | **oui** (bornes/preuves) | **oui, sauf 3 sites** (§M1) | moyen | UB | `// SAFETY:` par site |
| `nsw` | pas de débordement signé | **oui** (`trip_count`, bornes) | **oui** `int_nsw_add` | élevé (SCEV) | poison ⇒ UB en branche | précondition `hi < TYPE_MAX` documentée |
| `nuw` | pas de débordement non signé | **oui** `RangeSignedness::BothNonNeg` | **oui**, mais par patch llvm-sys brut (§P1-2) | élevé | poison ⇒ UB | `InductionNuw::{Allowed,Forbidden}` |
| `alignstack` | — | non | **NON** | nul | — | sans objet |
| `sret` | agrégat retourné par mémoire | — | géré par inkwell/ABI (4 mentions) | — | — | — |
| `byval` | agrégat passé par valeur | — | **NON** (0 mention) | nul aujourd'hui (Axle passe par pointeur) | — | — |
| `!unpredictable` | branche non prédictible | non stampé | **NON** | faible | — | — |
| `!callees` | ensemble de callees d'un appel indirect | **dérivable** (table de vtable) | **NON** | moyen (dévirtualisation) | dévirtualisation vers le mauvais callee | nécessite l'ensemble complet, prouvé |

### Les trois gains à saisir, par ordre de rapport gain/risque

#### C1 — `!range` depuis `nonneg_values` (gain élevé, risque maîtrisable)

Sema stampe déjà des `Interval` sur des `HirNodeId`. Codegen les lit — mais
seulement pour émettre un `@llvm.assume` **avant un appel** (`expr/args.rs:115`)
et pour choisir la variante signée de la division magique.

Un `!range` sur le **load** correspondant est strictement plus fort qu'un
`assume` : il n'ajoute aucune instruction, il est lu par
`computeKnownBits`/`LazyValueInfo` partout, et il élimine les extensions
redondantes que l'`assume` ne touche pas.

Le câblage : `typed_load` connaît déjà le `HirNodeId` de l'expression ; il
suffit de consulter `cg.hir.nonneg_values.get(&node.id)` et d'appeler
`range_md::attach_int_range` — **après avoir corrigé P2-9**, sans quoi un
intervalle dont la borne haute égale `2^width` produit un `!range` vide et
donc un `unreachable`.

La garde exigée par la doctrine : un sample qui **tourne** et dont le code de
sortie change si l'intervalle est faux. Concrètement, un programme qui indexe
avec une valeur bornée puis imprime une somme ; injecter un intervalle faux
(via un test de sema) doit changer le résultat, pas seulement le compte de
lignes d'IR.

#### C2 — `align(n)` sur les paramètres pointeurs (gain moyen, risque nul si dérivé)

`AbiLayout::abi_alignment` existe et est déjà utilisé pour `dereferenceable`.
Le même site (`param_attrs/dereferenceable.rs`) tient déjà le `StructType` du
pointee. Ajouter `apply_param_align(ctx, f, abi_alignment(pointee), slot)` est
littéralement une ligne, et **le risque est nul** tant que `n` vient de
`abi_alignment` : c'est par définition une borne inférieure de l'alignement que
les allocateurs rendent (documenté `layout.rs:32-34`).

Prérequis : corriger P1-5 (le kernel doit refuser un `n` non puissance de deux),
sans quoi la ligne ajoutée peut produire un module invalide sur un type exotique.

#### C3 — `!invariant.load` sur les champs jamais réécrits après construction

Aujourd'hui deux sites câblés à la main (tag RTTI, longueur de tableau). Le fait
généralisé — « ce champ est écrit dans le constructeur et jamais après » — est
exactement le genre de fait qu'une passe `hir_analyses` sait établir (un walk
d'écritures sur `HirExprKind::Field` par `TypeId × field index`). C'est le
moteur sema manquant qui débloque le plus de hoisting sur du code objet.

**Ce qu'il ne faut PAS faire** : les `!alias.scope` / `!noalias` scopés. Le fait
requis (« ces deux pointeurs ne se recouvrent pas sur cette région ») n'existe
nulle part dans le HIR, et une assertion de non-aliasing fausse est le
miscompile le plus difficile à diagnostiquer du catalogue. Tant que la passe de
disjonction n'existe pas, l'absence est la bonne décision.

---

## Schéma d'architecture cible

```
                            ┌──────────────────────────────────────────┐
                            │            axle_sema  (L2)               │
                            │  décide : intervalles, pureté, noalias,  │
                            │  terminaison, froideur, trip_count, …    │
                            └───────────────────┬──────────────────────┘
                                                │  stampé sur le HIR
                                                ▼
   ╔════════════════════════════════════════════════════════════════════════════╗
   ║                      axle_codegen  (L3) — LE PILOTE                        ║
   ║  Lit les champs stampés. Choisit QUOI émettre. N'assemble RIEN lui-même.   ║
   ║                                                                            ║
   ║   hir_codegen/expr/dispatcher.rs ──┐                                       ║
   ║   hir_codegen/stmt/dispatcher.rs ──┤                                       ║
   ║   hir_codegen/loops/…            ──┼──▶  cg.ir()  ─────┐                   ║
   ║   hir_codegen/alloc/…            ──┤    (FnBuilder)    │                   ║
   ║   hir_codegen/concurrency/…      ──┘                   │                   ║
   ║                                                        │                   ║
   ║   optimization/attrs/*      ──▶ plan_fn ──▶ AttrPlan ──┤   [E8, à créer]   ║
   ║   optimization/metadata/*   ──▶ MdNode ────────────────┤                   ║
   ╚════════════════════════════════════════════════════════╪═══════════════════╝
                                                            │
                                                            ▼
   ╔════════════════════════════════════════════════════════════════════════════╗
   ║              axle_codegen_kernel  (L0) — LE MOTEUR                          ║
   ║  Assemble l'IR qu'on lui dit d'assembler. Ne lit aucun HIR. R-09.           ║
   ║                                                                            ║
   ║   FnBuilder ──┬── control flow : append / position / br / cond_br /         ║
   ║               │                  switch / unreachable / ret                ║
   ║               │                  ▲ tous derrière require_open_block        ║
   ║               ├── φ            : phi (non vide, types homogènes)           ║
   ║               │                  PhiSeal (#[must_use], seal() consommant)  ║
   ║               ├── mémoire     : alloca_in_entry / load / store /           ║
   ║               │                  memset / memcpy / memmove                 ║
   ║               ├── adressage   : struct_gep (safe)                          ║
   ║               │                  ElemGep + element_gep  ┐                  ║
   ║               │                  byte_gep               ├─ unsafe,          ║
   ║               │                  gep / gep_in_bounds    ┘  gep.rs seul     ║
   ║               ├── arithmétique: int_* / float_* / mulhi_signed /            ║
   ║               │                  int_add_flags          [E1, à créer]      ║
   ║               ├── SIMD        : vector_*_compare / insert / extract /       ║
   ║               │                  shuffle_vector                            ║
   ║               ├── downcasts   : expect_int/float/ptr/struct/vector/…       ║
   ║               │                  (12 fns, match exhaustif, Shape typé)     ║
   ║               └── tailles     : type_size_i64 / type_align_i64  [E3]       ║
   ║                                                                            ║
   ║   Diamond::seal      — join φ 2-voies, 4 formes de vivacité                ║
   ║   HeapStructLayout   — pack/unpack de frame tas          [E5, à créer]     ║
   ║   ScopedCacheSet     — invalidation de caches par portée [M4, à créer]     ║
   ║   attributes::*      — AttrKind fermé, MemoryEffectSpec, apply_*           ║
   ║   metadata::*        — MdNode, set_metadata, branch_weights_node,          ║
   ║                        distinct_self_referential          [E2, à créer]    ║
   ║   intrinsics::*      — get_or_declare_fn / get_or_create_internal_global   ║
   ║   globals::*         — get_or_define_tls_global (idempotent)  [P1-7]       ║
   ║   layout::AbiLayout  — abi_size / abi_alignment / offset_of_element        ║
   ║   link::*            — import_ir_* / link_bitcode_module                   ║
   ║   native_ir::*       — NativeIrRegistry                                     ║
   ║   builtins::*        — BuiltinDispatcher<C,A,V,E>                          ║
   ║   dense_map::*       — DenseMap<T: Copy> (+ clear / len)      [E7]         ║
   ║   target::*          — build_machine / MachineCache           [P0-2]       ║
   ║   strength_reduce    — signed_magic_64 (ré-export axle_common)             ║
   ╚════════════════════════════════════════════════════════╪═══════════════════╝
                                                            │
                                                            ▼
                            ┌──────────────────────────────────────────┐
                            │              inkwell / LLVM 21           │
                            └──────────────────────────────────────────┘

   Légende des flèches
   ───▶   « appelle »          ═══    frontière de crate (gate check_layers.sh)
   ──┬──  « famille de »       ▲      « protégé par »

   CE QUI DOIT DEVENIR INTERDIT HORS DU KERNEL
   ┌────────────────────────────────────────────────────────────────────────┐
   │ ✗ cg.mcg.builder.*            — déjà gaté (check_no_burst_builder.sh), │
   │                                  mais l'exception GEP du gate est      │
   │                                  périmée : plus aucun site ne l'utilise│
   │ ✗ inkwell::llvm_sys::*        — 2 sites survivants (latch.rs:65,       │
   │                                  distinct_md.rs:71) → E1 + E2          │
   │ ✗ .size_of() brut             — 16 sites → E3                          │
   │ ✗ cg.ir().gep_in_bounds(…)    — 10 sites → ElemGep / byte_gep (M1)     │
   │ ✗ .into_*_value()/.into_*_type() — déjà gaté                           │
   │ ✗ HashMap<u32, _>             — 4 sites → DenseMap (M3)                │
   │ ✗ un φ construit hors phi/phi_seal/Diamond                             │
   │ ✗ let _ = …phi_seal(…)        — non gaté aujourd'hui (P1-4)            │
   └────────────────────────────────────────────────────────────────────────┘
```

---

## Plan algorithmique

Arbre d'appel de la correction, chaque cas traité, dans l'ordre où les
dépendances l'exigent.

```
racine : « le kernel est infaillible et le pilote se réduit à des appels chaînés »
│
├─ A. SÛRETÉ DU MOTEUR  (aucune dépendance ; à faire en premier)
│  │
│  ├─ A1. link.rs — garde NUL-terminaison                          [P0-1]
│  │   ├─ ajouter `fn require_nul_terminated(&[u8]) -> Result<(), ModuleLinkError>`
│  │   ├─ l'appeler en tête de import_ir_as_available_externally (l.77)
│  │   ├─ …de link_bitcode_module (l.108)
│  │   ├─ …de import_ir_as_linkonce_odr (l.140)
│  │   └─ cas : slice vide → Err (pas de `.last()`), slice sans NUL → Err,
│  │            slice avec NUL → Ok
│  │
│  ├─ A2. target.rs — MachineKey complète                          [P0-2]
│  │   ├─ MachineKey = (triple, cpu, features, opt, reloc, model)
│  │   ├─ get_or_try_build : le closure `build` lit cpu/features DEPUIS la clé
│  │   ├─ répercuter sur les 2 call-sites de axle_codegen (compiler/*)
│  │   └─ cas : même triple + cpu différent → 2 machines ;
│  │            clé strictement égale → 1 machine, 1 invocation
│  │
│  ├─ A3. phi() / PhiSeal — doublon de prédécesseur                [P1-1]
│  │   ├─ phi() : scan O(n²) sur ⩽4 incomings, Shape si (bb égal, valeur ≠)
│  │   ├─ PhiSeal : mémoriser (bb, valeur), surfacer à seal() comme type_mismatch
│  │   └─ cas : même bb + MÊME valeur → accepté (LLVM le tolère, c'est légal) ;
│  │            même bb + valeur ≠ → Shape ;
│  │            bbs distincts → accepté
│  │
│  ├─ A4. attributes.rs — valider align                            [P1-5]
│  │   ├─ apply_param_align / apply_call_param_align → IrResult<()>
│  │   ├─ refuser n == 0 || !n.is_power_of_two()
│  │   ├─ répercuter le `?` sur les 3+5 call-sites
│  │   └─ cas : 0 → Shape ; 3 → Shape ; 1/8/16 → Ok ; 2^33 → Shape (>2^32)
│  │
│  ├─ A5. globals.rs — idempotence                                 [P1-7]
│  │   ├─ get_or_define_tls_global(module, name, ty) -> IrResult<GlobalValue>
│  │   ├─ garde de dérive de type identique à get_or_create_internal_global
│  │   ├─ define_tls_global conservé ? NON — supprimé, un seul chemin
│  │   └─ cas : 1er appel → crée + Internal + TLS ; 2e même type → même global ;
│  │            2e type ≠ → Shape
│  │
│  ├─ A6. les P2 groupés (une PR, un test chacun)
│  │   ├─ fence : Shape si name non vide                           [P2-1]
│  │   ├─ memset/memcpy/memmove : Shape si align invalide          [P2-2]
│  │   ├─ switch : Shape si deux cases de même valeur              [P2-3]
│  │   ├─ shifts : documenter l'UB décalage ⩾ largeur              [P2-4]
│  │   ├─ Diamond tv==ev : garde « constante ou domine »           [P2-5]
│  │   ├─ AbiLayout : rendre from_data_layout fallible             [P2-7]
│  │   ├─ DenseMap::try_insert borné                               [P2-8]
│  │   └─ range_md attach_int_range : `>=` + lo < hi               [P2-9]
│  │
│  └─ A7. block_caches.rs — RÉÉCRIRE les deux tests vides          [P0-3]
│      ├─ seeder RÉELLEMENT chaque cache (Context::create() local)
│      ├─ asserter len() > 0 AVANT la rotation
│      ├─ asserter len() == 0 APRÈS
│      └─ vérifier que le test ÉCHOUE en commentant une ligne de
│         rotate_for_new_block — sans quoi il ne prouve rien
│
├─ B. MOTEURS MANQUANTS  (dépendent de A pour les erreurs typées)
│  │
│  ├─ B1. int_add_flags                        [E1] ── dépend de : rien
│  │   ├─ IntWrapFlags { nsw, nuw } + 3 constantes
│  │   ├─ builder/flags.rs avec #[allow(unsafe_code)] documenté
│  │   ├─ cas : WRAPPING → add nu ; NSW → add nsw ; NSW_NUW → add nsw nuw
│  │   └─ migration : latch.rs:52-71, suppression du bloc unsafe du pilote
│  │
│  ├─ B2. MdNode::distinct_self_referential    [E2] ── dépend de : rien
│  │   ├─ seconde exemption unsafe du kernel, justification écrite
│  │   ├─ le slot 0 est RÉSERVÉ (le caller ne passe que ses propriétés)
│  │   ├─ cas : properties vide → nœud `distinct !{<self>}` valide ;
│  │   │        properties non vide → `distinct !{<self>, p0, p1, …}`
│  │   ├─ suppression de MdNode::into_raw()
│  │   └─ migration : distinct_md.rs supprimé (168 l.), loops/metadata.rs adapté
│  │
│  ├─ B3. type_size_i64 / type_align_i64       [E3] ── dépend de : rien
│  │   ├─ cas : type dimensionnable → i64 normalisé ;
│  │   │        type opaque → Shape ; déjà i64 → bit_cast no-op
│  │   └─ migration : 16 sites, dont heap.rs:349 supprimé
│  │
│  ├─ B4. DenseMap::clear / len / try_insert   [E7] ── dépend de : rien
│  │   └─ prérequis de B5 et de la migration M3
│  │
│  ├─ B5. ScopedCacheSet                       [M4] ── dépend de : B4, A7
│  │   ├─ trait ScopedCache + CacheScope + ScopedCacheSet::live_entries()
│  │   ├─ cas : Block sur rotate → vidé ; Function sur rotate → intact ;
│  │   │        les deux sur clear_alias_leaking → vidés
│  │   └─ migration : block_caches.rs devient 20 lignes d'`add(…)`
│  │
│  ├─ B6. HeapStructLayout                     [E5] ── dépend de : B3
│  │   ├─ cas : pack avec le bon nombre → Ok ; nombre ≠ → Shape ;
│  │   │        type de champ ≠ → Shape ; index hors layout → Shape
│  │   └─ migration : spawn_args_layout, join_create, join_resume,
│  │                  thunk (boxing), await_op (unboxing)
│  │
│  ├─ B7. Abi64Encoding                        [E4] ── dépend de : rien
│  │   ├─ abi64_encoding(ty) — LA table, exhaustive
│  │   ├─ widen_to_abi64 / narrow_from_abi64 la lisent tous deux
│  │   ├─ cas par encodage : SignedInt(8/16/32/64), UnsignedInt(1/8/32),
│  │   │  FloatBits(32/64), Pointer, Boxed, Unit
│  │   └─ migration : thunk.rs:295, await_op.rs:219
│  │
│  ├─ B8. unwind_to_loop_edge                  [E6] ── dépend de : rien
│  │   ├─ LoopEdge { Break, Continue, Iteration }
│  │   ├─ TRANCHER : Iteration exécute-t-il emit_cleanups_above_depth ?
│  │   │   → aujourd'hui NON dans les deux copies, OUI dans break/continue.
│  │   │     La décision doit être écrite, quelle qu'elle soit.
│  │   ├─ cas : finally terminant → arrêt à l'étape 2, pas de branche ;
│  │   │        arena_mark absent → étape 6 sautée ;
│  │   │        Iteration → pas de branche émise
│  │   └─ migration : break_continue.rs (2 fns → 2 lignes),
│  │                  loops/mod.rs:192, loops/range/mod.rs:308
│  │
│  └─ B9. AttrPlan                             [E8] ── dépend de : A4
│      ├─ plan_fn : projection pure, testable sans LLVM
│      ├─ apply_fn_plan : le seul point inkwell
│      ├─ la politique « native vs Axle » décidée UNE fois
│      ├─ cas : native → pas de return_attrs, pas de cold, nounwind forcé,
│      │        catalogue consulté ; Axle → l'inverse ;
│      │        entrée de programme → jamais Internal
│      └─ migration : declare.rs:58-113 → 2 appels
│
├─ C. MÉTADONNÉES  (dépendent de A6 pour range_md, de A4 pour align)
│  │
│  ├─ C1. !range depuis nonneg_values  ── dépend de : A6 (P2-9)
│  │   ├─ typed_load consulte cg.hir.nonneg_values.get(&node.id)
│  │   ├─ cas : Interval::Range{lo, hi} avec hi fini et représentable → émis ;
│  │   │        hi == POS_INF → pas de !range (pas de borne haute) ;
│  │   │        lo >= hi → JAMAIS émis (ensemble vide = poison) ;
│  │   │        hi == 2^width → JAMAIS émis (P2-9)
│  │   └─ garde : un sample qui TOURNE dont le code de sortie change si
│  │              l'intervalle est faux
│  │
│  ├─ C2. align(n) sur param pointeur  ── dépend de : A4 (P1-5)
│  │   ├─ param_attrs/dereferenceable.rs tient déjà le StructType
│  │   ├─ n = AbiLayout::abi_alignment(pointee) — jamais estimé
│  │   └─ cas : pointee dimensionné → align émis ;
│  │            pointee opaque / non résolu → rien
│  │
│  └─ C3. !invariant.load généralisé  ── dépend de : une passe SEMA nouvelle
│      ├─ HORS de ce périmètre côté sema — à cadrer avec @architect
│      └─ côté codegen, le câblage est le même que les 2 sites existants
│
└─ D. GATES  (dépendent de B : on ne gate pas ce qui n'a pas d'alternative)
   ├─ D1. check_gep_through_shape.sh          ── après M1
   ├─ D2. check_no_raw_size_of.sh             ── après B3
   ├─ D3. check_no_llvm_sys_outside_kernel.sh ── après B1 + B2
   ├─ D4. check_no_dropped_phi_seal.sh        ── indépendant  [P1-4]
   ├─ D5. check_no_u32_hashmap_in_codegen.sh  ── après B4
   ├─ D6. check_block_cache_registered.sh     ── après B5
   ├─ D7. resserrer check_no_burst_builder.sh : retirer l'exception GEP
   │      (plus aucun site ne l'utilise ; le commentaire du gate est périmé —
   │       il parle de `#![forbid(unsafe_code)]`, le kernel est en `deny`)
   └─ chacun avec SA fixture rejetée ET SA fixture acceptée dans
      tools/watchdogs/fixtures/<gate>/, câblées dans test_watchdogs.sh
      (aujourd'hui seuls 3 gates sur 31 ont des fixtures)
```

---

## Tests à écrire

Pour chacun : ce qu'il verrouille, et **comment il échoue sans le fix**.

### Sûreté du kernel

| Test | Verrouille | Échoue sans le fix par |
|---|---|---|
| `test_link_bitcode_module_unterminated_buffer_is_parse_error` | P0-1 | **panic** dans inkwell au lieu d'un `Err` |
| `test_import_ir_empty_buffer_is_parse_error` | P0-1 | idem (`.last()` sur slice vide) |
| `test_machine_cache_distinct_cpu_builds_distinct_machine` | P0-2 | compteur d'invocations = 1 au lieu de 2 |
| `test_machine_cache_identical_key_builds_once` | P0-2 (non-régression) | — (doit rester vert) |
| `test_phi_duplicate_predecessor_different_values_is_shape_error` | P1-1 | `phi()` retourne `Ok`, puis `module.verify()` rejette |
| `test_phi_duplicate_predecessor_same_value_is_accepted` | P1-1 (pas de sur-refus) | — |
| `test_phi_seal_duplicate_predecessor_is_shape_error` | P1-1 | idem, côté `PhiSeal` |
| `test_apply_param_align_zero_is_shape_error` | P1-5 | `Ok` puis `verify()` rejette |
| `test_apply_param_align_non_power_of_two_is_shape_error` | P1-5 | idem |
| `test_get_or_define_tls_global_is_idempotent` | P1-7 | deux globaux (`x`, `x.1`) au lieu d'un |
| `test_get_or_define_tls_global_type_drift_is_shape_error` | P1-7 | second global créé silencieusement |
| `test_fence_with_non_empty_name_is_shape_error` | P2-1 | IR invalide acceptée |
| `test_memcpy_zero_align_is_shape_error` | P2-2 | idem |
| `test_switch_duplicate_case_value_is_shape_error` | P2-3 | idem |
| `test_abi_layout_invalid_datalayout_is_error` | P2-7 | tailles LLVM par défaut, silencieusement fausses |
| `test_dense_map_try_insert_beyond_max_key_is_err` | P2-8 | allocation de 4 G slots |
| `test_attach_int_range_hi_equals_representable_is_noop` | P2-9 | `!range !{i8 0, i8 0}` émis ⇒ **poison** |
| `test_attach_int_range_lo_ge_hi_is_noop` | P2-9 | ensemble vide émis |

### Couverture manquante (modules non testés)

| Test | Verrouille | Échoue sans le fix par |
|---|---|---|
| `test_mulhi_signed_negative_operands_matches_i128_reference` | P1-3 — `ashr` vs `lshr` | un `lshr` donne un résultat faux sur opérandes négatifs, aujourd'hui indétectable |
| `test_mulhi_signed_non_i64_operand_is_shape_error` | garde de largeur | garde jamais exercée |
| `test_mulhi_signed_emits_single_sext_mul_ashr_trunc_sequence` | forme reconnue par LLVM | un changement de forme casse le `imul`-and-take-high |
| `test_vector_int_compare_yields_n_by_i1_vector` | `builder/vector.rs` (0 test) | module entier non couvert |
| `test_vector_float_compare_yields_n_by_i1_vector` | idem | idem |
| `test_insert_element_then_extract_element_round_trips` | idem | idem |
| `test_shuffle_vector_constant_mask_selects_expected_lanes` | idem | idem |
| `test_shuffle_vector_non_constant_mask_is_builder_error` | invariant non écrit | LLVM rejette au verify |
| `test_link_bitcode_module_folds_bodies_into_dest` | `link.rs` (0 test) | chemin d'entrée du stdlib non couvert |
| `test_import_ir_as_linkonce_odr_retags_definitions` | `relabel_defs_as_linkonce_odr` | fonction entièrement non couverte |
| `test_import_ir_leaves_declarations_untouched` | garde `count_basic_blocks() == 0` | une déclaration re-taguée casse la résolution du linker |
| `test_call_indirect_through_fn_pointer_builds_valid_ir` | `call_indirect` | non couvert |
| `test_memmove_overlapping_regions_builds_valid_ir` | `memmove` | non couvert |
| `test_insert_value_out_of_range_index_is_builder_error` | `insert_value` | non couvert |
| `test_int_to_ptr_round_trips_with_ptr_to_int` | `int_to_ptr` | non couvert |
| `test_signed_int_to_float_emits_sitofp` | `signed_int_to_float` | non couvert |
| `test_builtin_dispatcher_from_entries_registers_every_row` | `from_entries` | non couvert |
| `test_builtin_dispatcher_lookup_returns_copy_without_borrow` | `lookup` | non couvert |

### Tests de propriété (les plus rentables)

| Test | Propriété | Échoue sans le fix par |
|---|---|---|
| `test_abi64_narrow_of_widen_is_identity_for_every_encoding` | ∀ encodage, `narrow(widen(v)) == v` | **impossible à écrire aujourd'hui** — les deux `match` n'ont pas de vocabulaire commun (§M7). Le test *est* le moteur E4 |
| `test_heap_struct_layout_unpack_of_pack_is_identity` | ∀ layout, ∀ valeurs, `unpack(pack(v)) == v` | idem, moteur E5 |
| `test_heap_struct_layout_pack_wrong_arity_is_shape_error` | arité vérifiée | le pack manuel accepte un champ oublié |
| `test_scoped_cache_set_rotate_leaves_zero_block_entries` | `live_entries() == 0` après rotation, **> 0 avant** | **le test actuel passe sur un corps vide** (§M4, P0-3) |
| `test_scoped_cache_set_rotate_preserves_function_scope_entries` | les caches `Function` survivent | non exprimable aujourd'hui |
| `test_plan_fn_native_declaration_omits_return_attrs` | la politique « native » est unique | trois sites la réimplémentent, aucun test ne les compare |
| `test_plan_fn_is_deterministic_for_identical_hir` | `plan_fn` est une fonction pure | non exprimable aujourd'hui |
| `test_int_add_flags_nsw_nuw_emits_both_flags` | E1 | le patch llvm-sys actuel n'est vérifié par aucun test |
| `test_distinct_self_referential_node_prints_distinct_and_self_refs` | E2 | couvert dans `distinct_md.rs` — à **déplacer** vers le kernel avec le code |
| `test_type_size_i64_is_always_i64_regardless_of_pointer_width` | E3 | l'asymétrie `transitions.rs` vs `heap.rs` n'est détectée par rien |

### Sample de bout en bout (la garde que la doctrine exige)

| Sample | Verrouille | Échoue sans le fix par |
|---|---|---|
| `tests/samples/compile_pass/range_md_bounded_index.axle` (compile **et tourne**) | C1 — `!range` depuis `nonneg_values` | un intervalle faux change le code de sortie du binaire, pas seulement le compte de lignes d'IR |
| `tests/samples/compile_pass/loop_break_synchronized_defer.axle` (compile **et tourne**) | E6 — l'ordre defer→unlock | une inversion produit une course, donc un code de sortie non déterministe sous répétition |
| `tests/samples/compile_pass/spawn_await_every_scalar_type.axle` | E4 — réciprocité ABI64 | un encodage asymétrique corrompt la valeur retournée par `await` |

---

## Ordre de bataille

Chaque phase se termine par : `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets`, `cargo test --workspace -j 2`,
les 31 watchdogs, `test_watchdogs.sh`, et
`cargo test -p axle_cli --test integration` (le corpus compile-and-run — la
seule chose qui détecte un double-free).

### Phase 0 — P0 (bloquants, sans dépendance)

1. **A1** `link.rs` garde NUL-terminaison + 2 tests.
2. **A2** `MachineKey` complète + 2 tests.
3. **A7** réécrire les deux tests vides de `block_caches.rs` — et **vérifier
   qu'ils échouent** en commentant une ligne de `rotate_for_new_block`.

Aucune de ces trois ne change de comportement observable en usage normal ;
elles ferment trois trous où le compilateur ment (panic, mauvaise machine,
test qui certifie du code cassé).

### Phase 1 — P1 du kernel

4. **A3** doublon de prédécesseur φ (`phi` + `PhiSeal`) + 3 tests.
5. **A4** validation `align` + 2 tests (déblocage de C2).
6. **A5** `get_or_define_tls_global` + 2 tests.
7. **B1** `int_add_flags` + migration `latch.rs` — **supprime un `unsafe` du pilote**.
8. **B2** `MdNode::distinct_self_referential` + suppression de `distinct_md.rs`
   et de `into_raw()` — **supprime le second `unsafe` du pilote, le kernel
   redevient hermétique**.
9. **D3** `check_no_llvm_sys_outside_kernel.sh` + fixtures — la rechute des
   deux précédentes devient impossible.
10. **D4** `check_no_dropped_phi_seal.sh` + fixtures (P1-4).

### Phase 2 — adoption des moteurs existants (gain immédiat, risque faible)

11. **M1** `ElemGep` / `byte_gep` : 10 sites + 3 sites `inbounds`, puis
    `gep_in_bounds` devient `pub(crate)` dans le kernel.
12. **D1** `check_gep_through_shape.sh` + fixtures (si (4) de M1 n'est pas fait).
13. **B3** `type_size_i64` : 16 sites + **D2** son gate.
14. **B4** `DenseMap::clear/len/try_insert`, puis **M3** les 4 `HashMap<u32,_>`
    + **D5** son gate.
15. **M2** `Diamond::seal` sur les 7 diamants (le φ d'en-tête de
    `loops/range/mod.rs` reste en `PhiSeal` — c'est son cas d'usage).

### Phase 3 — moteurs à créer

16. **B5** `ScopedCacheSet` + migration `block_caches.rs` + **D6** son gate.
17. **B8** `unwind_to_loop_edge` — **et trancher explicitement** la question des
    cleanups en fin d'itération.
18. **B7** `Abi64Encoding` + le test de réciprocité (qui n'existe pas
    aujourd'hui faute de vocabulaire commun).
19. **B6** `HeapStructLayout` + promotion de `join_frame_type` en
    `HirTypeDef::Struct` enregistré par sema.
20. **B9** `AttrPlan`.

### Phase 4 — métadonnées

21. **A6** le lot P2, dont **P2-9** (prérequis de C1).
22. **C2** `align(n)` sur les paramètres pointeurs — une ligne, risque nul.
23. **C1** `!range` depuis `nonneg_values` + le sample qui **tourne**.
24. **C3** — cadrage seulement : la passe sema « champ jamais réécrit après
    ctor » est un travail `@architect`, hors de ce périmètre.

### Phase 5 — couverture

25. Les 18 tests de couverture manquante (§Tests à écrire), en commençant par
    `mulhi_signed` et `builder/vector.rs`.
26. **D7** resserrer `check_no_burst_builder.sh` : retirer l'exception GEP
    (périmée) et corriger son commentaire (`forbid` → `deny`).
27. Fixtures pour les gates existants qui n'en ont pas — **28 gates sur 31**
    (seuls `no_burst_builder`, `no_into_value_panic`, `hash_seed_before_use`
    en ont). Un gate sans fixture ne distingue pas « rien trouvé » de
    « ne cherche rien ».

---

## Hors périmètre

Décidé, ne pas rouvrir dans ce fil.

- **`runtime_attrs.rs::CATALOG`** (2 288 lignes, keyé par nom de symbole).
  Déjà tranché en §« Hors périmètre » de `responsibility-audit.md` : il décrit
  la bibliothèque runtime figée et la libc, pas un fait par programme. Aucune
  passe sema ne peut être en désaccord avec « `malloc` retourne `noalias` ».
  Sa *golden matrix* recopiée à la main reste de la dette, pas un risque.
  Ce rapport ne le remet pas en cause ; il note seulement (§M5) que
  l'orchestration de `declare.rs` gagnerait à consommer catalogue et stamps
  par une seule structure.

- **`loops/idiom.rs:230 is_same_buffer`** — teste l'identité SSA de deux
  pointeurs, indérivable en amont (sema ne voit que l'identité textuelle).
  Exception légitime à CONV-001, pas une violation.

- **L'architecture générale de `hir_codegen`** (découpage des dossiers, taille
  des fichiers, placement des lowerers) — un autre agent la possède. Les
  citations de `hir_codegen/**` dans ce rapport sont **uniquement** des sites
  d'adoption du kernel ou des `fichier:ligne` d'un fait mesuré.

- **`axle_sema_kernel`** (§P4 de `responsibility-audit.md`) — trois prouveurs de
  non-négativité, trois constructeurs `CfgGraph`, trois fixpoints faits main.
  Hors tranche.

- **Le runtime** (§P5) — tier d'allocation, `round_up_pow2`, `BoundedFreeList`.
  Hors tranche.

- **`!alias.scope` / `!noalias` scopés** — le fait requis n'existe pas dans le
  HIR et une assertion de non-aliasing fausse est le miscompile le plus coûteux
  du catalogue. Concevoir la passe sema de disjonction est un travail
  `@architect` ; **ne rien émettre d'ici là est la bonne décision**, pas un
  oubli.

- **`sret` / `byval` / `alignstack`** — Axle passe et retourne les agrégats par
  pointeur ; inkwell gère le `sret` que l'ABI impose. Aucun gain à saisir.

- **La passe sema « champ jamais réécrit après le constructeur »** (prérequis de
  C3) — conception sema, hors tranche codegen.
