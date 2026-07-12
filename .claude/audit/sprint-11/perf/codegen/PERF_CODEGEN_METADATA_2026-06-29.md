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

- **P1 (hot path)** — 1 finding
  - [P1-1] `!range` issu de `bounds::infer` (IntRange) jamais propagé aux loads
    d'entiers / variable d'induction.
- **P2** — 1 finding
  - [P2-5] `!invariant.load` limité au tag RTTI + longueur de tableau ; champs
    user immuables et globales string non couverts (dérive doc : « String
    globals » annoncé câblé, ne l'est pas).
- **P3** — 2 findings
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

**Investigué, différé.** Une expérience `opt -O3` montre que mem2reg retire la
métadonnée des seuls loads que l'analyse sait borner : le câblage serait donc
inerte tant qu'il ne s'attache pas à des loads survivant à la promotion. Reste
ouvert.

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

**Investigué, différé.** Un champ reste inscriptible via un `Deref` aliasé ; une
version sound exige donc une preuve d'escape/alias complète, pas une simple
analyse de non-réassignation. Reste ouvert.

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

**Investigué, différé.** Prouver la disjonction d'un `borrow<T>` demande une
analyse whole-program des sites d'appel — indécidable en présence d'appels
indirects. Reste ouvert.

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

**Investigué, différé.** Hors du scope métadonnée et gain marginal ; conservé
comme observation. Reste ouvert.

**Réf.** metadata.md §`!align`.

---

## Synthèse priorisée

| # | Prio | Site | Métadonnée | Fait sema (existant ?) | Action (sema d'abord) |
|---|---|---|---|---|---|
| P1-1 | hot | range_md.rs:14 / read.rs:51 | `!range` entiers/induction | `bounds::infer` IntRange — **oui**, non propagé | stamper `value_range` sur les loads, lire dans `typed_load` — inerte tant que mem2reg strippe la métadonnée |
| P2-5 | P2 | invariant_md.rs:9 | `!invariant.load` champs immuables | mutabilité de champ — **à créer** | analyse de non-réassignation → stamp load_attr (+ fix doc string-globals) ; sound seulement avec preuve d'alias complète |
| P3-8 | P3 | annotated.rs:1 | `noalias` sur borrows disjoints | escape analysis — **partiel** | élargir stamp `abi_attrs.noalias` ; requiert analyse whole-program des sites d'appel |
| P3-9 | P3 | llvm_helpers.rs:135 | align opérande scalaire (hors-md) | alignement alloca — **oui** | propager l'align de l'alloca au load scalaire |

**Dérives doc↔code à corriger en même temps que le fix** (CONV-035) :
1. metadata.md §`!invariant.load` — « String globals » listé câblé, ne l'est
   pas. → [P2-5].
2. metadata.md §`!range` — « Induction bounds … when computed by `bounds::infer` »
   décrit un câblage absent. → [P1-1].

**Soundness — aucun cas unsound émis aujourd'hui.** Les sites les plus risqués
des futurs fixes : [P2-5] (`!invariant.load` sur un champ en réalité muté =
miscompile), [P3-8] (`noalias` faux). Tout fix doit passer par un fait sema
prouvé, jamais une heuristique codegen.
