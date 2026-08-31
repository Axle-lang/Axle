# Sema bugs — Modèle d'erreur `!` / `?` / `catch` (may_throw, effects)

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur le modèle d'erreur strict d'Axle — la
non-silence (tout throw doit être attesté), le calcul du fixpoint `may_throw`
qui décide si codegen émet ou **saute** le poll `axle_has_exception` après un
appel, et les constructeurs `! E`. Le sens du bug ici est **l'under-taint** :
une fonction qui *peut* propager une exception mais qui n'entre **pas** dans
`program.may_throw` → codegen saute son poll post-appel → l'exception traverse
son handler **silencieusement** (miscompile / exception avalée). Fichiers :
`axle_sema/src/hir_analyses/may_throw.rs`, `axle_hir_facts/src/call/{from_hir,resolve,edge}.rs`,
`axle_sema/src/hir_analyses/call_effects.rs`, `error/msg/exception.rs`. Angle bug
(pas le contrat `CONTRACT_EFFECTS_MAY_THROW` de la sprint-11).

---

## Résumé

Aucun `.unwrap()` / `panic!` / `Span::dummy()` de production (tout est en
`#[cfg(test)]`). Le fixpoint est bien construit : les cibles opaques
(`Indirect`, `Import` → `CallEdge::Opaque`) taintent **conservativement** le
caller (resolve.rs:113, may_throw.rs:121-127) — dans le bon sens (un poll de
trop, jamais de moins), et une construction de graphe qui échoue marque *toutes*
les fonctions (may_throw.rs:80-98). Les edges de constructeur via `new Foo()`
(allocation) sont câblés (`resolve_alloc`, resolve.rs:125-132), avec un sample
dédié (`exceptions/s08_ctor_throw_caught_by_caller.axle`).

**Mais un edge de propagation manque : `super(...)`.** L'appel de constructeur
de base est un `HirStmtKind::SuperCall`, dont le walker HIR ne descend que dans
les `args` (visitor/visit.rs:207-211) ; l'`EdgeScan` du graphe d'appels partagé
n'implémente que `visit_expr` (from_hir.rs:188-201), donc **aucune** arête n'est
câblée vers le `base_ctor` que `HirSuperCall` porte pourtant résolu. Un
constructeur `! E` invoqué par `super(msg)` ne taint donc pas le ctor dérivé →
le caller de `new Derived()` saute son poll → l'exception du ctor de base est
**avalée**.

**Verdict :** pas de crash ; un under-taint S2 **reproduit** sur le chemin
`super(...)`, doublé d'un trou de non-silence en amont (aucun E0005 sur
`super(...)`) + une hypothèse « handle `_new` throws-free » à attester (S3).

---

## Findings

### [S2] `super(...)` ne câble pas d'arête vers le ctor de base → exception avalée

**Problème.** L'`EdgeScan` qui construit le graphe d'appels partagé n'implémente
que `visit_expr` (from_hir.rs:188-201) : une arête naît d'un `HirExprKind::Call`
ou d'une allocation (`resolve_alloc`). Or l'appel du constructeur parent est un
**statement** distinct, `HirStmtKind::SuperCall`, dont la descente ne visite que
les `args` (axle_hir/src/visitor/visit.rs:207-211) — jamais matché comme arête
d'appel, alors même que `HirSuperCall::base_ctor` porte le `FunctionId` déjà
résolu par sema (axle_hir/src/stmt/payloads.rs:318-324).

En amont, le contrôle de non-silence ne voit pas non plus le site, et pour la
même raison : `ExceptionVisitor::visit_stmt` ne traite que `TryCatch` et `Throw`
(`hir_checks/exception_check.rs:82-91`), et son `visit_expr` couvre `Call` plus
les quatre variantes d'allocation — dont `check_ctor_throws` sur le `new`
(`:92-117`) — mais aucune arm ne nomme `SuperCall`. Un appel ordinaire vers une
fonction `! Exception` non attestée rend E0005 (`check_throws_set`, `:192-222`) ;
`super(x)` vers un ctor de base `! Exception` passe sans un diagnostic.

Conséquence, reproduite de bout en bout : `class Base { constructor(x : i32)
! Exception { … throw … } }` et `class Derived : Base { constructor(x : i32)
{ super(x); } }` (aucun `!` sur le ctor dérivé, et sema l'accepte). Aucune de
ces conditions n'est vraie pour `Derived::__ctor` :

- pas de `throws` déclaré propre,
- pas de `Throw` direct dans son corps (`LocalThrow`, may_throw.rs:176-193),
- pas de `Call` / `new` vers une cible taintée (le `SuperCall` est invisible).

→ `Derived::__ctor` reste **hors** de `may_throw`. Le caller de
`new Derived(-1)` voit un ctor « pur » → codegen saute le poll
`axle_has_exception` post-alloc → l'exception levée par `Base::__ctor`
traverse le site sans être captée par le `catch` englobant : le programme prend
la branche non-throw. Le même programme avec `! Exception` écrit sur le ctor
dérivé est correct — c'est le seed `!f.throws.is_empty()` qui le sauve, pas
l'arête.

**Pourquoi c'est grave.** La non-silence du modèle d'erreur (tout throw
attesté) est rompue sur la chaîne d'héritage, et le graphe fautif est celui que
**tous** les consommateurs interprocéduraux lisent (`may_throw`, `nofree`, …) —
l'arête manquante ne coûte pas qu'un poll.

**Correction.** Deux moitiés, la seconde ne remplaçant pas la première :
implémenter `visit_stmt` sur `EdgeScan` pour classer
`HirStmtKind::SuperCall(sc)` via `sc.base_ctor` (`CallEdge::Ctor`, ou
`UnresolvedCtor` sur `None`) ; et faire voir le site au contrôle de non-silence
pour qu'un `super(...)` vers un ctor de base `! E` exige la même attestation
qu'un appel ordinaire (E0005). Fixtures : un `compile_pass` miroir de
`exceptions/s08_ctor_throw_caught_by_caller.axle` par la voie `super`, et un
`compile_fail` sur le ctor dérivé non attesté.

**Réf.** from_hir.rs:188-201 ; may_throw.rs:101-128 ; visitor/visit.rs:207-211 ;
stmt/payloads.rs:318-324 ; hir_checks/exception_check.rs:82-117.

---

### [S3] Ctor de handle-class supposé `throws`-free — à attester

**Problème.** Une alloc dont le `ctor_of` manque de l'index de constructeurs
**mais** dont la classe est une stdlib handle-class produit un
`CallEdge::UnresolvedCtor { stdlib_handle: true }` (resolve.rs:81-89), la seule
arête non résolue que `taints` laisse passer **sans taint** (may_throw.rs:204-212),
au motif que le `_new` synthétisé est « `throws`-free by construction ». Si une
handle-class exposait un `_new` qui **peut** échouer (ouverture de fichier,
socket, …) modélisé comme handle plutôt que comme méthode `! IOException`, son
throw serait invisible → caller sans poll → avalé.

**Pourquoi.** La stdlib montre des ouvertures faillibles (`Path::size` fait
`throw IOException` en cas d'échec `fopen`, path.axle:419-423) : elles sont des
**méthodes** à `throws` déclaré (donc taintées). Aucun constructeur de la
surface `.axle` de la stdlib ne porte de clause `!` aujourd'hui, donc
l'invariant tient — mais rien ne l'atteste : c'est une propriété du corpus
stdlib, vérifiée par lecture, qu'aucun gate ne maintient.

**Correction.** Attester l'invariant « tout `_new` de handle-class est
infaillible » (par un check build.rs ou une convention documentée) ; sinon,
propager le `throws` déclaré du `_new` dans le seed.

**Réf.** resolve.rs:81-89 ; edge.rs:26-43 ; may_throw.rs:195-212.

---

### [S4] Builtins classés `never-throw` en bloc

**Problème.** L'arm `Builtin(_) | VectorBuiltin { .. } => CallEdge::Intrinsic`
(resolve.rs:114) suppose qu'aucun builtin ne throw : `EdgeScan::file` jette
l'arête `Intrinsic` sans la compter ni comme edge ni comme site non résolu
(from_hir.rs:176-180). C'est vrai aujourd'hui (wrappers printf, intrinsics
vectoriels), mais c'est une hypothèse **de bloc** : un futur builtin faillible
(division checkée, parse, conversion bornée) hériterait silencieusement du
« never-throw » et casserait la non-silence sans qu'un match exhaustif ne le
signale (l'arm couvre *tous* les builtins d'un coup), et sur le graphe partagé,
donc pour tous ses consommateurs à la fois.

**Correction.** Quand un builtin faillible apparaîtra, remplacer l'arm-bloc par
une classification par `builtin id` (une table `builtin → may_throw`).

**Réf.** resolve.rs:114 ; from_hir.rs:176-180.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | **S2** | from_hir.rs:188-201 ; exception_check.rs:82-117 | `super(...)` non câblé → ctor de base throwing n'entre pas dans may_throw → exception avalée (et aucun E0005 au site) | `visit_stmt` sur `EdgeScan` → `sc.base_ctor` ; attestation du site + samples |
| 2 | S3 | resolve.rs:81-89 ; may_throw.rs:204-212 | Handle-class `_new` supposé throws-free | Attester l'invariant / propager le `throws` déclaré |
| 3 | S4 | resolve.rs:114 | Builtins classés never-throw en bloc | Table `builtin → may_throw` quand un builtin faillible arrive |

**Le fixpoint est sain dans le sens conservateur** (cibles opaques →
sur-taint, graphe perdu → tout tainté), mais la **non-silence** casse sur le
relais `super(...)` : le throw d'un constructeur de base n'est attesté ni au
site ni chez le dérivé. C'est le seul under-taint qui produit une exception
avalée en code que sema accepte, et il vaut un sample miroir de la voie
`new Foo()` déjà couverte.
