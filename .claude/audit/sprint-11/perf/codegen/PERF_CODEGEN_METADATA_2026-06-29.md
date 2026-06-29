# Perf codegen — Métadonnées LLVM

**Date:** 2026-06-29
**Lens:** perf

Audit de consolidation (lecture seule, aucune édition de code) du sous-système
`hir_codegen/optimization/metadata/` + `loops/metadata.rs`, sous l'angle des
**métadonnées LLVM sous-exploitées**. Chaque manque listé est adossé à un fait
sema déjà calculé (ou trivialement calculable par une analyse existante) ; on ne
propose jamais d'« optimiser dans le codegen » — le fait doit être stampé en
sema et lu au site d'attache (CONV-001). Les métadonnées dont la soundness
dépend d'un fait non garanti sont explicitement signalées.

Référence : `.claude/docs/codegen/optimization/metadata.md`.

---

## Résumé

L'infra metadata est solide et défensive (chaque attacheur garde-fou sa
soundness : `underlying_load`, garde de largeur `!range`, `is_scalar_load` pour
`!noundef`, power-of-two pour `!align`, garde d'opérande pour `distinct`). Les
manques sont des **faits sema réels non propagés jusqu'au site d'attache**, pas
des bugs. Aucune métadonnée **unsound** émise n'a été trouvée. Deux dérives
doc↔code sont à corriger (commentaires qui sur-promettent).

**Priorisation :**

- **P1 (hot path)** — 2 findings
  - [P1-1] `!range` issu de `bounds::infer` (IntRange) jamais propagé aux loads
    d'entiers / variable d'induction.
  - [P1-2] TBAA plat par primitive : pas de hiérarchie struct-field → deux
    loads de champs `i32` de structs différentes supposés aliasés.
- **P2** — 4 findings
  - [P2-3] `HirType::Array` (et `Vec` SIMD) classés `Unknown` en TBAA → aucun
    `!tbaa` sur les loads de handle de tableau (dérive doc : le commentaire
    annonce `Array → Ptr`).
  - [P2-4] `nonnull` / `noundef` absents en **position de retour** des fonctions
    user renvoyant un pointeur non-null (`add_return_enum` n'est câblé que pour
    le `noalias` runtime).
  - [P2-5] `!invariant.load` limité au tag RTTI + longueur de tableau ; champs
    user immuables et globales string non couverts (dérive doc : « String
    globals » annoncé câblé, ne l'est pas).
  - [P2-6] `!dereferenceable(N)` différé partout (loads + params) faute de
    taille de pointee au site.
- **P3** — 3 findings
  - [P3-7] `!prof` sur les `if`/`match` user : aucune entrée sema de
    probabilité (seuls 4 patterns codegen-owned). `cold_functions` ne pose que
    l'attribut `cold` de fonction, pas de poids de branche au site d'appel.
  - [P3-8] `!noalias` seulement via `@noalias` + `own<T>` solitaire ; les
    `borrow` prouvés non-aliasants par l'escape analysis ne l'obtiennent pas.
  - [P3-9] `!align` jamais sur les loads scalaires (correct côté LLVM) — mais
    l'alignement réel des allocas sur-alignés ne ride pas l'opérande `align` du
    load scalaire (perte mineure, hors-métadonnée stricto sensu).

---

## Findings

### [P1-1] — **optimization/metadata/range_md.rs:14-16 ; mem/index/read.rs:51 ; hir_builder/bounds/infer.rs:20**

**Métadonnée manquante.** `!range` n'est attaché qu'aux loads `Bool`
(`i8 [0,2)`), `Char` (`i32 [0,0x110000)`) et aux tags RTTI/enum
(`attach_tag_range`, `expr/rtti.rs:56`). Aucun load d'entier général ne porte de
`!range`, **alors même que** `attach_int_range` est un builder public générique
déjà prêt à recevoir `(lo, hi_exclusive)` arbitraires. Le doc-comment du module
l'admet noir sur blanc (lignes 14-16) : « Bounds-driven integer ranges ride on
the same `attach_int_range` builder *once `bounds::infer` data reaches load
sites* ». Ce câblage n'existe pas.

**Fait sema.** `axle_sema/src/hir_builder/bounds/infer.rs::infer_range` produit
déjà un `IntRange { lo, hi }` pour `IntLiteral`, `Local` (via `BoundsScope`),
`ArithBinary`, `BitBinary`, `Unary(Neg)`. Cette analyse alimente aujourd'hui
l'élision des bounds-checks (`hir_builder/bounds/mod.rs`,
`induction_range_in_bounds_is_elided`) et connaît donc, à chaque point de
programme, l'intervalle d'une variable d'induction de boucle `for i in 0..n` et
de tout entier dérivé. Il manque le **pont** : un champ stampé (p.ex.
`HirLocal.value_range: Option<(i64, i64)>` ou un `LoadAbiAttrs.int_range`)
qu'une analyse `hir_analyses` poserait sur les loads concernés, et que
`typed_load` lirait pour appeler `attach_int_range`. Le fait existe ; seul le
canal de transport manque (CONV-001 : sema décide, codegen lit).

**Gain attendu.** `!range` laisse LLVM (1) éliminer les zext/sext redondants en
sortie de load, (2) replier les comparaisons aval (`i < n` → `true` dans le
corps de boucle borné), (3) choisir une jump-table sur un `match` dont le
scrutinee est borné. Sur du code boucle-lourd et match-lourd (le cœur d'un
compilateur), c'est le gain le plus large des findings ; classé hot.

**Réf.** metadata.md §`!range` (« Induction bounds: `!{i32 0, i32 max+1}` when
computed by `bounds::infer` ») — décrit un comportement non encore câblé.

---

### [P1-2] — **optimization/metadata/tbaa.rs:27-29, 44-98**

**Métadonnée manquante.** Le schéma TBAA est **plat, une feuille par primitive**
(`I8…F64, Bool, Char, Ptr`). Tous les champs `i32` de toutes les structs
partagent le **même** access-tag `i32` (memoïsé par classe sur l'arbre). LLVM en
déduit que `a.x` et `b.y` (deux `i32`) **peuvent aliaser**, ce qui bloque la
réordonnance load/store, le CSE et la vectorisation dès qu'un store de champ
sépare deux loads de champs. La hiérarchie struct-field (TBAA « path-aware ») est
explicitement différée (doc-comment lignes 27-29 : « Struct-field offsets … are
deferred »).

**Fait sema.** Le layout de chaque type user (offsets de champs, type de chaque
champ) est entièrement connu côté sema/HIR (utilisé par le `HirTypeMapper` et les
GEP de `mem/field.rs`). Une feuille TBAA par `(TypeId, field_index)` rattachée au
parent struct produirait l'arbre hiérarchique clang-like
(`!{!struct_node, !field_leaf, i64 offset}`). Le fait — la position (struct,
offset, type) de chaque accès de champ — est déjà porté par `HirFieldExpr`
(`receiver.ty`, `index`, `origin`). Il faut une analyse qui stampe une clé de
nœud TBAA stable par champ, lue par `attach_load`/`attach_store` au lieu de la
réduction `from_hir` purement primitive.

**Gain attendu.** Documenté à 5-10 % sur du code array-friendly, jusqu'à 30 % sur
du SIMD-able (metadata.md §`!tbaa`). La hiérarchie struct débloque
spécifiquement les boucles qui lisent un champ et écrivent un autre du même type
primitif (très fréquent : `node.left` / `node.right`, `p.x` / `p.y`). C'est le
plus gros gain structurel restant. À confirmer par bench ; la borne haute (30 %)
suppose des kernels vectorisables.

**Réf.** metadata.md §`!tbaa` (arbre TBAA, ligne « per-struct nodes — future,
see roadmap »).

---

### [P2-3] — **optimization/metadata/tbaa.rs:41-43, 88-96**

**Métadonnée manquante + dérive doc.** Le doc-comment de `TbaaLeafKey`
(lignes 41-43) affirme que « Array » et « user-typed reference » s'effondrent sur
`Ptr`. Or `from_hir` (lignes 78-97) ne liste **pas** `HirType::Array { .. }` :
celui-ci tombe dans le bras `_ => Self::Unknown`, et `attach_load`/`attach_store`
**skippent entièrement** l'attache pour `Unknown` (lignes 153-155, 175-177). Idem
pour `HirType::Vec` (SIMD). Conséquence : tout load d'un **handle de tableau** (le
pointeur vers le tableau, manipulé comme valeur) et tout load/store de registre
SIMD chargé par valeur ne portent **aucun** `!tbaa` et sont supposés aliaser
tout.

**Fait sema.** Un `HirType::Array { .. }` est une référence pointeur-shaped
(tableau heap-backed avec header de longueur) ; sa classe d'alias est exactement
`Ptr`, comme `HeapOwned`/`Borrow`. Le fait (« c'est un pointeur ») est porté par
le `HirType` lui-même — il suffit d'ajouter `HirType::Array { .. }` au bras `Ptr`
de `from_hir`. Pour `Vec`, une feuille dédiée (ou la primitive du lane) serait
plus juste qu'`Unknown`.

**Gain attendu.** Débloque l'alias-info sur les loads de handle de tableau (le
chaînon manquant qui contredit le « up to 30 % on SIMD-able code » annoncé).
Faible risque, fait déjà disponible. P2 car l'impact dépend de la fréquence des
loads de handle vs. d'éléments (les éléments passent par `read.rs` avec le type
élément, déjà couvert).

**Réf.** metadata.md §`!tbaa` (« axle_ptr (all pointer variants collapse here) »
— contredit par le code pour `Array`/`Vec`).

---

### [P2-4] — **ctx/attr/api.rs:171-183 ; functions/declare.rs:60-62 ; optimization/attrs/param_attrs/nullness.rs**

**Métadonnée/attribut manquant.** `add_return_enum` (position de retour LLVM)
existe et fonctionne, mais n'est appelé que pour `noalias` sur les déclarations
d'allocateurs runtime (`runtime_attrs.rs:237`). Les fonctions **user** renvoyant
un type pointeur non-null (`HeapOwned`, `HeapShared`, `Borrow`, `ArenaRef`)
n'obtiennent **ni `nonnull` ni `noundef`** en position de retour. Le résultat
d'un appel n'est donc pas connu non-null : un `?.`/`!`/déréférencement aval sur
la valeur retournée re-teste la nullité que sema a déjà prouvée impossible.

**Fait sema.** Le prédicat `HirType::is_nonnull_pointer()` est **déjà** utilisé
côté paramètre (`ParamAbiAttrs.nonnull`, `nullness::apply`,
`hir_analyses::param_abi_attrs`). Le type de retour effectif
(`HirFunction.effective_return_type`) est stampé. Appliquer le même prédicat au
retour est une projection triviale d'un fait existant ; symétrique du côté
paramètre déjà câblé.

**Gain attendu.** Élimine les null-checks redondants sur les valeurs de retour
chaînées (constructeurs, getters renvoyant `own<T>`/`borrow<T>`), et `noundef`
débloque les simplifications `select`/phi sur le résultat. Gain modéré mais très
large en surface (toute fonction renvoyant un objet). P2.

**Réf.** metadata.md §`!nonnull` + attrs-param.md (côté paramètre, complément du
côté retour manquant).

---

### [P2-5] — **optimization/metadata/invariant_md.rs:9-17 ; expr/rtti.rs:57 ; mem/index/gep.rs:262**

**Métadonnée manquante + dérive doc.** `!invariant.load` n'est posé que sur deux
sites : le tag RTTI (`expr/rtti.rs:57`) et le header de longueur de tableau
(`mem/index/gep.rs:262`). Le doc du module (metadata.md §`!invariant.load`)
annonce « String globals (constants in `.rodata`) » comme site câblé — aucun
appel `invariant_md::` n'existe dans le lowering des strings (grep vide). Dérive
doc↔code. Surtout, les **champs user immuables** (un champ jamais re-stocké après
construction, p.ex. les champs d'un objet sans setter, ou un `let` non réassigné)
ne portent pas `!invariant.load`.

**Fait sema.** La mutabilité d'un champ / la non-réassignation d'un local sont
des faits que l'ownership/mutability walker de sema peut établir (un champ qui
n'apparaît jamais en LHS d'un store post-constructeur est invariant). Un stamp
`HirFieldExpr.load_attrs.invariant` ou `HirLocal.load_invariant`, posé par une
analyse `hir_analyses`, serait lu au site de load comme l'est déjà
`load_attrs.nonnull`.

**Gain attendu.** LLVM hisse les loads invariants hors des boucles (LICM
inconditionnel), les CSE entre blocs, et replie les usages aval en constantes
quand la globale est découverte. Gain net sur les boucles qui relisent un champ
immuable à chaque itération. P2 (nécessite une nouvelle analyse de mutabilité de
champ ; soundness critique — un faux invariant sur un champ muté = miscompile).

**Réf.** metadata.md §`!invariant.load` (liste « String globals » comme câblé —
à corriger).

---

### [P2-6] — **optimization/metadata/nonnull_md.rs:13-14 ; ctx/llvm_helpers.rs:112-140**

**Métadonnée manquante.** `!dereferenceable(N)` est explicitement différé sur
les loads de pointeurs (nonnull_md.rs:13-14 : « The `!noundef` and
`!dereferenceable` siblings are deferred — they require pointee size data the
load site does not always carry today »). Idem côté paramètre
(attrs-param.md). Sans lui, LLVM ne peut pas spéculer un load au-delà d'une
branche (hoisting spéculatif) même sur un pointeur prouvé non-null.

**Fait sema.** La taille du pointee est dérivable du layout du type pointé
(`HirType` + table de types), déjà calculée pour les `alloca`/GEP/`malloc`. Le
fait manquant est sa **propagation jusqu'au site de load/param** sous forme d'un
`u64` stampé (`LoadAbiAttrs.dereferenceable: Option<u64>` /
`ParamAbiAttrs.dereferenceable`). C'est un sur-ensemble du travail de [P2-4] :
`nonnull` + `dereferenceable(N)` voyagent ensemble.

**Gain attendu.** Débloque le hoisting spéculatif de loads et le if-conversion
sur les accès à des objets non-null de taille connue. Gain modéré, ciblé sur les
branches gardant un déréférencement. P2/P3 selon la fréquence ; soundness exige
que `N` soit ≤ la taille réellement allouée (un `N` trop grand = UB sur lecture
spéculative hors-borne).

**Réf.** metadata.md §`!nonnull` (siblings différés) ; attrs-param.md.

---

### [P3-7] — **optimization/metadata/branch_weights.rs:21-53 ; hir_analyses/cold_fn.rs**

**Métadonnée manquante.** Le `BranchProfile` ne couvre que **4 patterns
codegen-owned** (`ExceptionUnwind`, `RuntimeErrorGuard`, `LoopContinuation`,
`NullCheck`). Aucun `!prof` n'est posé sur les `if`/`match` **user** : il n'y a
pas d'entrée sema de probabilité de branche. `cold_fn.rs` peuple
`HirProgram.cold_functions` et codegen pose l'attribut `cold` sur la **fonction**
(`functions/declare.rs`), mais aucune branche de site d'appel vers une fonction
cold ne reçoit de `!prof` explicite — on s'en remet à l'inférence LLVM depuis
l'attribut `cold` (suffisant, mais moins directif).

**Fait sema.** Aujourd'hui inexistant pour les branches user : il faudrait soit
une annotation surface (`@likely`/`@cold` sur un `if`), soit une heuristique
(une branche dont **toutes** les sorties atteignent un `throw` / une fonction
`cold_functions` est froide — extension transitive que `cold_fn.rs` note comme
non modélisée). Tant que ce fait n'est pas stampé, rien à lire côté codegen.

**Gain attendu.** Placement cold-path (sortie de l'icache chaud), priorité
d'inlining et d'allocation de registres. Gain réel mais P3 : nécessite d'abord un
fait sema (annotation ou analyse de coldness transitive) qui n'existe pas encore.

**Réf.** metadata.md §`!prof` (catalogue `BranchProfile`) ; cold_fn.rs (note
« transitive coldness … is not modelled »).

---

### [P3-8] — **optimization/attrs/param_attrs/annotated.rs:1-23**

**Attribut sous-exploité.** `noalias` n'est appliqué que sur les paramètres
stampés `abi_attrs.noalias`, lequel combine l'annotation surface `@noalias` et le
pattern structurel « `own<T>` solitaire ». Les paramètres `borrow<T>` que
l'escape analysis prouverait **non-aliasants** (aucun autre paramètre/global ne
peut pointer la même région) n'obtiennent pas `noalias`.

**Fait sema.** L'escape analysis (`hir_passes/escape/`) et le modèle d'ownership
connaissent les relations d'aliasing. Élargir le stamp `abi_attrs.noalias` aux
borrows prouvés disjoints est une extension de l'analyse existante, lue par le
même applier `annotated::apply`.

**Gain attendu.** `noalias` est l'un des attributs les plus rentables (équivalent
`restrict`) : débloque réordonnance load/store et vectorisation sur les
fonctions à plusieurs pointeurs. P3 car l'analyse d'aliasing inter-paramètres est
non triviale et la soundness y est critique (un `noalias` faux = miscompile
silencieux).

**Réf.** attrs-param.md ; annotated.rs.

---

### [P3-9] — **ctx/llvm_helpers.rs:135-137, 171-189 (align_md)**

**Observation (hors-métadonnée stricte).** `!align` n'est posé que sur les loads
dont la **valeur chargée** est un pointeur (`loaded_pointer_alignment` renvoie
`None` pour les scalaires) — c'est **correct** : LLVM rejette `!align` (métadonnée
décrivant l'alignement du *pointeur résultat*) sur un load scalaire. Aucun gap de
métadonnée ici. En revanche, l'alignement réel d'un `alloca` sur-aligné ne se
propage pas à l'opérande `align` du load scalaire (qui reste à l'alignement ABI
du type). Ce n'est pas une métadonnée mais un attribut d'instruction ; mentionné
pour complétude.

**Fait sema.** L'alignement d'allocation est connu côté slot/alloca.

**Gain attendu.** Marginal (l'alignement ABI est déjà correct pour les
primitives) ; pertinent seulement si des allocas sur-alignées (SIMD) existent.
P3, hors-scope métadonnée.

**Réf.** metadata.md §`!align`.

---

## Synthèse priorisée

| # | Prio | Site | Métadonnée | Fait sema (existant ?) | Action (sema d'abord) |
|---|---|---|---|---|---|
| P1-1 | hot | range_md.rs:14 / read.rs:51 | `!range` entiers/induction | `bounds::infer` IntRange — **oui**, non propagé | stamper `value_range` sur les loads, lire dans `typed_load` |
| P1-2 | hot | tbaa.rs:27 | TBAA struct-field hiérarchique | layout struct — **oui** | stamper une clé de nœud par `(TypeId, field)` |
| P2-3 | P2 | tbaa.rs:88 | `!tbaa` sur Array/Vec | type pointeur-shaped — **oui** | ajouter `Array`/`Vec` au bras `Ptr` de `from_hir` (+ fix doc) |
| P2-4 | P2 | api.rs:171 / declare.rs:60 | `nonnull`/`noundef` retour | `is_nonnull_pointer()` — **oui** (côté param) | projeter sur `effective_return_type`, appeler `add_return_enum` |
| P2-5 | P2 | invariant_md.rs:9 | `!invariant.load` champs immuables | mutabilité de champ — **à créer** | analyse de non-réassignation → stamp load_attr (+ fix doc string-globals) |
| P2-6 | P2 | nonnull_md.rs:13 | `!dereferenceable(N)` | taille pointee (layout) — **oui**, non propagée | stamper `dereferenceable` sur load/param avec [P2-4] |
| P3-7 | P3 | branch_weights.rs:21 | `!prof` if/match user | probabilité de branche — **inexistant** | annotation `@likely`/`@cold` ou coldness transitive |
| P3-8 | P3 | annotated.rs:1 | `noalias` sur borrows disjoints | escape analysis — **partiel** | élargir stamp `abi_attrs.noalias` |
| P3-9 | P3 | llvm_helpers.rs:135 | align opérande scalaire (hors-md) | alignement alloca — **oui** | propager l'align de l'alloca au load scalaire |

**Dérives doc↔code à corriger en même temps que le fix** (CONV-035) :
1. tbaa.rs:41-43 — commentaire `Array → Ptr` faux (code : `Unknown`). → [P2-3].
2. metadata.md §`!invariant.load` — « String globals » listé câblé, ne l'est
   pas. → [P2-5].
3. metadata.md §`!range` — « Induction bounds … when computed by `bounds::infer` »
   décrit un câblage absent. → [P1-1].

**Soundness — aucun cas unsound émis aujourd'hui.** Les sites les plus risqués
des futurs fixes : [P2-5] (`!invariant.load` sur un champ en réalité muté =
miscompile), [P2-6] (`dereferenceable(N)` trop grand = lecture spéculative
hors-borne), [P3-8] (`noalias` faux). Tout fix doit passer par un fait sema
prouvé, jamais une heuristique codegen.
