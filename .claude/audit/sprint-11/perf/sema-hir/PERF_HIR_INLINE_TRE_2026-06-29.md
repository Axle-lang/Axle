# Perf HIR — Inline & TRE

**Date:** 2026-06-29
**Lens:** perf

> Lentille **optimisations manquées** dans `hir_passes/inline_trivial/` et
> `hir_passes/self_tail_call/`. On ne touche à rien (consolidation, lecture
> seule). Chaque finding cite `fichier:ligne` réel ; les hypothèses non
> vérifiées par lecture directe sont marquées **(à confirmer)**. Le mode
> LSP (`for_lsp()` : `inline_trivial = false`, `self_tail_call = false`,
> `pipeline.rs:144` / `:156`) doit rester intact — aucune des pistes
> ci-dessous ne le remet en cause.

---

## Résumé

Le **fait sema** qui décide l'inlining et la TRE est nettement plus étroit
que ce que la sémantique autorise. Deux gates trop conservateurs dominent :

- **Inline** : la reconnaissance « trivial » repose sur
  `HirExpr::is_pure_arith_leaf` (`predicates.rs:85`), qui **rejette toute
  lecture mémoire** (`Field` / `Index` / `Deref` / `TupleAccess`). Or le
  prédicat frère `is_read_only_expr` (`predicates.rs:106`) les accepte. Donc
  l'accesseur le plus courant et le plus chaud d'un code orienté objet —
  `fn x(self) { return self.x; }` — n'est **ni inliné au HIR ni stampé
  `alwaysinline`** (il retombe sur le faible `Hint`).
- **TRE** : l'éligibilité exige `is_by_value_scalar` sur **tous** les
  paramètres (`self_tail_call/mod.rs:90`), excluant les pointeurs
  non-possédants (`Borrow` / `Ptr` / `ArenaRef`) qui n'ont pourtant aucune
  machinerie drop/refcount à rejouer par itération. Les parcours
  tail-récursifs d'arbre/liste sur un paramètre emprunté débordent la pile
  au lieu de boucler.

| Prio | Finding | Fichier |
|------|---------|---------|
| **P1-hot** | Accesseurs (`Field`/`Index`/`Deref`) non reconnus triviaux → getters ni inlinés ni `alwaysinline` | `inline_trivial/mod.rs:117`, `inline_decision.rs:110` |
| **P2** | TRE bridée aux scalaires by-value : exclut `Borrow`/`Ptr`/`ArenaRef` non-possédants | `self_tail_call/mod.rs:90` |
| **P2** | Corps en expression-finale (`body.result`) ignorés par inline **et** TRE | `inline_trivial/mod.rs:111`, `self_tail_call/mod.rs:89` |
| **P2** | Gate de pureté des args refuse les lectures read-only (`f(obj.field)` reste un call) | `inline_trivial/mod.rs:212` |
| **P3** | Thin-wrapper / branch-then-return attribués mais jamais substitués au HIR | `inline_trivial/mod.rs:107` vs `inline_decision.rs:85` |
| **P3** | Callee méthode jamais inliné au HIR (`HirCallTarget::Function` requis) | `inline_trivial/mod.rs:182` |
| **P3** | Trivial multi-statements (`let t = pure; return …`) exclu | `inline_trivial/mod.rs:111` |
| **P3** | Aucun comptage de sites : un callee appelé une seule fois n'est pas inliné | `inline_trivial/mod.rs` (global) |
| **P3** | Récursion mutuelle / fratrie non gérée (doc-assumée) | `self_tail_call/mod.rs:71` |
| **P3** | Drift doc : « -O0 only » alors que la passe tourne à tous les niveaux | `inline_trivial/mod.rs:23`, `pipeline.rs:103` |

---

## Findings

### [P1-hot] — **inline_trivial/mod.rs:117** + **hir_analyses/inline_decision.rs:110**
**Optimisation manquée.** Le gate de trivialité unique est
`HirExpr::is_pure_arith_leaf` (`predicates.rs:85`), dont la whitelist
(`trivial_leaf_children`, `predicates.rs:193`) couvre uniquement
`IntLiteral` / `FloatLiteral` / `Bool` / `Char` / `Local` / `Param` /
`This` / `Unary` / `ArithBinary` / `CmpBinary` / `BitBinary`. Toute
**lecture mémoire** (`Field`, `SafeField`, `Index`, `Deref`,
`TupleAccess`) renvoie `None` → non-triviale. Conséquence :

- `inline_trivial` (`trivial_return_expr`, `:117`) ne substitue pas le
  corps d'un accesseur `fn first(p : Pair) : i32 { return p.a; }`.
- `inline_decision::is_inline_friendly_return` (`:110`) le rejette aussi
  (ni `is_pure_arith_leaf`, ni `Call`, ni `Cast`) → il retombe sur
  `body_stmt_count ≤ THRESHOLD` ⇒ `InlineHint::Hint` (faible
  `inlinehint`), **pas** `Always`/`alwaysinline`.

Le getter `self.field` est *la* fonction triviale chaude d'un code OOP
(boucle qui lit `obj.x` à chaque tour). Pourtant `is_read_only_expr`
(`predicates.rs:106`) sait déjà classer ces formes comme « lecture pure
sans écriture/appel/alloc » — l'information existe, elle n'est juste pas
branchée sur la décision d'inline.

**Coût.** Chaque lecture passe par un `call`/`ret` réel (ou au mieux un
`inlinehint` que le cost-model LLVM peut ignorer sur une fonction à
linkage externe). Sur une boucle chaude qui accède un champ par
itération, c'est un appel non éliminé par tour + la barrière d'optim
(LLVM voit un appel opaque au lieu d'un `load`).

**Où corriger (sema).** Élargir la reconnaissance triviale à une
**lecture-accesseur simple** : un corps `return <read-only-leaf>` où
chaque `Param`/`This` référencé l'est **≤ 1 fois** (pas de duplication de
`load`). Concrètement : un prédicat partagé `is_trivial_accessor` adossé
à la forme de `is_read_only_expr`, consommé à la fois par
`trivial_return_expr` et `is_inline_friendly_return`. Le single-use borne
le coût de duplication à zéro (un `Field{receiver: Param(0)}` ne lit le
récepteur qu'une fois). La substitution réutilise
`trivial_leaf_children_mut` étendue aux variantes accesseur.

**Gain attendu.** Élimination du call par accès de champ chaud +
ré-ouverture des optims LLVM aval (le `load` devient visible pour LICM /
CSE LLVM). Fort sur tout kernel OOP getter-heavy.

**Réf.** `predicates.rs:85` (gate), `:106` (read-only déjà calculé),
`:193` (whitelist) ; `inline_decision.rs:98-126`.

---

### [P2] — **self_tail_call/mod.rs:90**
**Optimisation manquée.** `is_eligible` exige
`f.params.iter().all(|p| p.ty.is_by_value_scalar())`. D'après
`classify.rs:206`, `is_by_value_scalar` n'accepte que `I8..I64` / `F32` /
`F64` / `Bool` / `Char` / `Unit` / `Error`. Tous les **pointeurs
non-possédants** — `Borrow(_)`, `Ptr(_)`, `ArenaRef(..)` — sont exclus.
Or la justification de la restriction (module doc, `:20-23` :
« no ownership / refcount machinery to re-run each iteration ») ne
s'applique **pas** à eux : réassigner un shadow `Borrow`/`Ptr`/`ArenaRef`
par itération est une simple copie de pointeur, sans `RefcountInc/Dec`,
sans `Free`, sans dtor. Seuls `HeapOwned` / `HeapShared` / `String` /
`HeapWeak` portent ce poids et doivent rester exclus.

**Coût.** La forme idiomatique `fn walk(borrow node : Tree, acc : i32)
{ if (node == null) return acc; return walk(node.next, acc + node.v); }`
reste une récursion O(profondeur) en frames → débordement de pile sur
structure profonde (SIGSEGV) au lieu de la boucle O(1) que la TRE produit
pour la version scalaire.

**Où corriger (sema).** Remplacer le gate par un prédicat
`is_tre_shadowable` = `is_by_value_scalar(t) || matches!(t, Borrow(_) |
Ptr(_) | ArenaRef(..))`. Le reste de `transform` / `prepare_shadows`
(`:138`) est inchangé : un shadow `Borrow` est un `HirLocal` de type
pointeur réassigné, exactement comme un shadow `i32`. Le `slot_class`
aval garde déjà le shadow réassigné en `Alloca` (placement avant
`slot_class`, `pipeline.rs:49`).

**Gain attendu.** Transforme une classe entière de parcours
récursifs-terminaux (arbres/listes empruntés) de O(profondeur) frames en
O(1) — supprime le risque de stack overflow et le coût push/pop de frame
par niveau.

**Réf.** `self_tail_call/mod.rs:84-92` (`is_eligible`), `classify.rs:206`
(`is_by_value_scalar`), module doc `:18-25`.

---

### [P2] — **inline_trivial/mod.rs:111** + **self_tail_call/mod.rs:89**
**Optimisation manquée.** Les deux passes refusent un corps dont le
résultat est porté par **l'expression finale** plutôt que par un `return`
explicite :

- `trivial_return_expr` (`:111`) : `if f.body.stmts.len() != 1 ||
  f.body.result.is_some() { return None; }`.
- `single_return_expr` côté attribut (`inline_decision.rs:183`) : même
  rejet `body.result.is_some()`.
- TRE `is_eligible` (`:89`) : `f.body.result.is_none()` requis ; et
  `count_rewritable` (`:200`) ne matche que `Return(Some(Call))`, jamais
  un self-call en position de résultat.

Un corps en forme expression — `fn double(x : i32) : i32 { x * 2 }`, ou
`fn fact(n, acc) { if (n<=1) { acc } else { fact(n-1, acc*n) } }` — est
donc invisible à **la fois** à l'inline trivial, à l'attribut `Always`,
et à la TRE. **(à confirmer)** que la surface Axle produise effectivement
des corps de fonction avec `body.result = Some(_)` (la doc async-lowering,
`transforms/async-lowering.md`, distingue « block-*expressions* keep their
result » des corps de fonction dont les trailing exprs deviennent des
statements — si le lowering de fonction normalise toujours en `Return`,
ce finding est sans objet pour les fonctions libres mais reste valable
pour les corps de bloc-valeur inlinables).

**Coût.** Les fonctions courtes idiomatiques écrites sans `return`
explicite paient l'appel et perdent la TRE — exactement les fonctions que
ces passes visent.

**Où corriger (sema).** Normaliser en amont (ou dans la reconnaissance) un
`body.result = Some(pure)` en la forme `return <pure>` reconnue : un petit
helper `single_tail_value(block)` rendant `Option<&HirExpr>` qui accepte
*soit* l'unique `Return(Some)` *soit* le `result` quand `stmts` est vide,
partagé par `trivial_return_expr`, `single_return_expr`, et le détecteur
TRE.

**Gain attendu.** Aligne la couverture inline/TRE sur le style
expression-bodied ; gain proportionnel à la fréquence de ce style dans le
code cible.

**Réf.** `inline_trivial/mod.rs:111`, `inline_decision.rs:182-193`,
`self_tail_call/mod.rs:89` + `:200-202`.

---

### [P2] — **inline_trivial/mod.rs:212**
**Optimisation manquée.** Le gate de pureté des arguments,
`is_pure_arg` → `is_pure_arith_leaf` (`:213`), refuse tout argument qui
lit la mémoire. Un site `lcg(state.seed)` ou `step(arr[i])` — où le
callee est pourtant un trivial pur — **n'est pas inliné**, alors que
`state.seed` / `arr[i]` sont des lectures `is_read_only_expr`
(`predicates.rs:106`). La crainte légitime (`mod.rs:14-18`) est la
duplication d'un arg quand un `Param` apparaît plusieurs fois dans le
corps ; mais elle ne tient que si le param est dupliqué.

**Coût.** Site d'appel trivial laissé en `call`/`ret` réel dès qu'un
argument est une lecture de champ/index — fréquent (passer un champ d'un
agrégat à un helper arithmétique).

**Où corriger (sema).** Autoriser `is_read_only_expr` comme argument
**lorsque le `Param` correspondant est référencé ≤ 1 fois** dans le corps
trivial (comptage local sur l'arbre `trivial_leaf_children`). Single-use ⇒
pas de duplication de `load` ⇒ aucun coût ajouté, et le corps trivial
n'écrit jamais (donc pas de réordonnancement d'effet à craindre).

**Gain attendu.** Étend l'inline trivial aux sites « champ → helper »,
supprimant l'appel et exposant le `load` aux optims LLVM. Modéré, large
surface.

**Réf.** `inline_trivial/mod.rs:196` (gate d'appel), `:212` (`is_pure_arg`),
`predicates.rs:106`.

---

### [P3] — **inline_trivial/mod.rs:107** vs **hir_analyses/inline_decision.rs:85**
**Optimisation manquée.** L'analyse d'attribut reconnaît **trois** formes
`Always` (`inline_decision.rs:11-29` : leaf-return, thin-wrapper-call,
branch-then-return). La transformation HIR `inline_trivial` n'en
substitue qu'**une** (single-`return`-leaf, `trivial_return_expr:107`).
Les thin-wrappers (`return libm::sin(x);`) et les branch-then-return
(`absI64`/`minI64`) reçoivent donc `alwaysinline` mais **aucune
substitution au HIR**. Pour les thin-wrappers c'est intrinsèque (le corps
contient un `Call`, que la passe ne produit jamais) ; pour
branch-then-return, c'est une forme substituable laissée de côté.

**Coût.** **(à confirmer)** dépend du niveau d'opt LLVM choisi par
codegen : le `AlwaysInliner` LLVM tourne même à `-O0`, donc
`alwaysinline` devrait suffire — auquel cas l'écart HIR est sans impact
runtime. Si le backend était invoqué sans le pass `AlwaysInliner`, ces
fonctions paieraient l'appel. À mesurer avant d'agir.

**Où corriger (sema).** Si mesure positive : étendre `inline_trivial` à la
forme branch-then-return (réutiliser `is_branch_return_shape` de
`inline_decision`) en substituant via un `Ternary`/`if`-expr. Sinon,
ne rien faire — `alwaysinline` est gratuit.

**Réf.** `inline_decision.rs:85-93`, `:128-180` ; module doc inline_trivial
`:1-26`.

---

### [P3] — **inline_trivial/mod.rs:182**
**Optimisation manquée.** `try_inline_call` exige
`HirCallTarget::Function(fid)` (`:182`). Les appels **méthode**
(`HirCallTarget::Method { .. }`, `call_target.rs`) ne sont jamais
substitués au HIR. Combiné au finding P1, un getter de classe `obj.x()`
ne profite d'aucun inline HIR — il ne repose que sur l'attribut (lui-même
seulement `Hint` aujourd'hui, cf. P1).

**Coût.** Tout accès via méthode (getters/forwarders OOP) reste un appel
au niveau HIR ; cumulé à P1, c'est la double peine sur le code objet.

**Où corriger (sema).** Étendre la substitution aux
`HirCallTarget::Method` **statiquement résolus** (classe finale / pas de
dispatch virtuel) : le récepteur devient l'argument 0 (`This`), avec le
même garde single-use que P1/P4. Les cibles `TraitMethod` (dispatch
dynamique) restent exclues. Plus lourd — nécessite de retrouver le
`HirFunction` de la méthode par `(class, method)`.

**Gain attendu.** Débloque l'inline des accesseurs/forwarders méthode ;
gain réel surtout couplé à P1.

**Réf.** `inline_trivial/mod.rs:174-207`, `expr/call_target.rs`.

---

### [P3] — **inline_trivial/mod.rs:111**
**Optimisation manquée.** `trivial_return_expr` exige `stmts.len() == 1`.
Un corps trivial-mais-à-deux-statements — `fn f(x) { let t = x * 2;
return t + 1; }` — est rejeté, alors qu'il est sémantiquement aussi
inlinable (la decl locale est pure, le local est lu dans le `return`).

**Coût.** Helpers arithmétiques avec une étape intermédiaire nommée
restent des appels. Faible fréquence vs P1.

**Où corriger (sema).** Reconnaître la forme `let l = <pure>; return
<pure-utilisant-l>` : substituer `l` par son init (s'il est pur et
single-use) puis appliquer le chemin trivial existant. Réutilise la
substitution de params déjà en place (`substitute.rs`).

**Gain attendu.** Marginal, dépend du style. À traiter après P1/P2.

**Réf.** `inline_trivial/mod.rs:107-121`, `substitute.rs:23`.

---

### [P3] — **inline_trivial/mod.rs (global)**
**Optimisation manquée.** Aucune des deux passes ne compte les **sites
d'appel**. Une fonction non-triviale appelée **exactement une fois** est
le candidat d'inline classique « sans coût de taille » (le corps
disparaît du callee, zéro duplication). Ni `inline_trivial` (limité au
pur-arith) ni `inline_decision` (heuristique de taille seule,
`:66`) ne l'exploitent.

**Coût.** Fonctions « extraites pour la lisibilité » appelées une seule
fois paient l'appel + bloquent les optims inter-procédurales LLVM si le
cost-model refuse. Impact variable.

**Où corriger (sema).** Une analyse de comptage de sites (`call_count`)
sur `HirCallTarget::Function`, puis stamp `InlineHint::Always` quand
`count == 1` et corps non-récursif/non-throwing. La substitution HIR
complète d'un corps arbitraire est plus lourde (renumérotation locale,
re-mapping des `LocalId`, sémantique drop) — l'attribut `Always` seul est
le pas le moins risqué. Mesurer avant d'investir.

**Gain attendu.** Potentiellement notable sur du code factorisé en petits
helpers ; coût d'implémentation élevé → P3.

**Réf.** `inline_decision.rs:57-70`, `inline_trivial/mod.rs:47-100`.

---

### [P3] — **self_tail_call/mod.rs:71** (récursion mutuelle / fratrie)
**Optimisation manquée.** Seuls les self-calls **directs** sont détectés
(`is_tail_self`, `rewrite.rs:262` : `id == self_id`). La récursion
mutuelle (`even`/`odd`) et les appels-terminaux-frères ne sont pas
convertis — explicitement « Not wired » (module doc `:30-32`,
`transforms/tail-call-tre.md:69-73`).

**Coût.** Les mutuelles tail-récursives gardent O(profondeur) frames →
débordement possible. Faible fréquence, transformation lourde
(contification multi-fonction, fusion en une boucle à dispatch d'état).

**Où corriger (sema).** Hors périmètre d'une consolidation : nécessite une
nouvelle analyse de cycle d'appels tail + une fusion de corps. À garder
comme item roadmap, pas comme quick-win.

**Gain attendu.** Ciblé (rare), coût élevé → P3.

**Réf.** `self_tail_call/mod.rs:71` (driver direct uniquement),
`rewrite.rs:262`.

---

### [P3] — **inline_trivial/mod.rs:23** vs **pipeline.rs:103** (drift doc, non-perf)
**Constat.** Le module doc affirme « This pass runs only at -O0 […] At
-O1+ […] `alwaysinline` + LLVM DCE inline the callee […]. This pass runs
only at -O0 » (`:22-26`). Or `TransformsToggle::for_opt_level`
(`pipeline.rs:86-105`) mappe `1..=3 => Self::for_opt_level(0)` : la passe
est **active à tous les niveaux** (`inline_trivial: true`, `:91`).

**Impact perf.** Aucun coté vitesse (l'inline HIR à tous niveaux est
plutôt bénéfique). C'est un **drift de doc** (CONV-035) : le commentaire
décrit une politique de gating qui n'existe pas. À aligner lors d'un
passage doc — pas une optimisation manquée.

**Où corriger.** Réécrire le `//!` de `inline_trivial/mod.rs:22-26` pour
refléter « tourne à tous les niveaux ; redondant avec `alwaysinline` au
niveau LLVM mais garantit la forme inlinée indépendamment du cost-model ».

**Réf.** `inline_trivial/mod.rs:22-26`, `pipeline.rs:86-105`.

---

## Synthèse priorisée

1. **[P1-hot] Reconnaître les accesseurs read-only comme triviaux**
   (`inline_trivial/mod.rs:117` + `inline_decision.rs:110`). Le getter
   `self.field` / `p.field` est la fonction triviale la plus chaude du code
   OOP et n'est aujourd'hui ni inliné au HIR ni `alwaysinline`. Le fait
   existe déjà (`is_read_only_expr`, `predicates.rs:106`) — il suffit de le
   brancher avec un garde single-use. **Plus haut ratio gain/risque.**

2. **[P2] Élargir l'éligibilité TRE aux pointeurs non-possédants**
   (`self_tail_call/mod.rs:90`). `Borrow`/`Ptr`/`ArenaRef` n'ont aucune
   machinerie drop/refcount par itération ; les exclure prive les parcours
   d'arbre/liste empruntés de la conversion O(profondeur)→O(1) et les
   laisse déborder la pile. Changement chirurgical d'un seul prédicat.

3. **[P2] Couvrir les corps en expression-finale** (`body.result`) côté
   inline **et** TRE (`inline_trivial/mod.rs:111`, `inline_decision.rs:183`,
   `self_tail_call/mod.rs:89`), et **[P2]** relâcher le gate de pureté des
   args aux lectures read-only single-use (`inline_trivial/mod.rs:212`).
   Deux alignements « le fait est plus large que le gate » ; le premier est
   **(à confirmer)** selon que la surface Axle émet des corps `result`.

Les P3 (thin-wrapper/branch-return non substitués, callee méthode,
trivial multi-statements, callee single-use, récursion mutuelle, drift
doc) sont soit subsumés par `alwaysinline` au niveau LLVM **(à
confirmer)**, soit à coût d'implémentation élevé : à mesurer (`axle bench`
+ `--emit=llvm`) avant tout investissement, conformément à la règle d'or
« measure first ».
