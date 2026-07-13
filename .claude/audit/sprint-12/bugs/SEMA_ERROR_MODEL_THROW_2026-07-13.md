# Sema bugs — Modèle d'erreur `!` / `?` / `catch` (may_throw, effects)

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur le modèle d'erreur strict d'Axle — la
non-silence (tout throw doit être attesté), le calcul du fixpoint `may_throw`
qui décide si codegen émet ou **saute** le poll `axle_has_exception` après un
appel, et les constructeurs `! E`. Le sens du bug ici est **l'under-taint** :
une fonction qui *peut* propager une exception mais qui n'entre **pas** dans
`program.may_throw` → codegen saute son poll post-appel → l'exception traverse
son handler **silencieusement** (miscompile / exception avalée). Fichiers :
`hir_analyses/may_throw.rs`, `hir_analyses/call_effects.rs`,
`error/msg/exception.rs`. Angle bug (pas le contrat `CONTRACT_EFFECTS_MAY_THROW`
de la sprint-11).

---

## Résumé

Aucun `.unwrap()` / `panic!` / `Span::dummy()` de production (tout est en
`#[cfg(test)]`). Le fixpoint est bien construit : les cibles opaques
(`TraitMethod`, `Import`, `Indirect`, `Lambda`) taintent **conservativement**
le caller (may_throw.rs:274-290) — dans le bon sens (un poll de trop, jamais
de moins). Les edges de constructeur via `new Foo()` (allocation) sont câblés
(`record_ctor_edge`, :191-201), avec tests dédiés (:554-583).

**Mais un edge de propagation manque : `super(...)`.** L'appel de constructeur
de base est un `HirStmtKind::SuperCall`, et le `BodyScanner` de may_throw ne
reconnaît que `HirStmtKind::Throw` en `visit_stmt` (may_throw.rs:205-210) : il
ne câble **aucune** arête vers le ctor de base. Un constructeur `! E` invoqué
par `super(msg)` ne taint donc pas le ctor dérivé → le caller de
`new Derived()` peut sauter son poll → l'exception du ctor de base est
**avalée**.

**Verdict :** pas de crash ; un under-taint S2 réel sur le chemin
`super(...)` (à confirmer selon la couverture exacte de SuperCall) + une
hypothèse « handle `_new` throws-free » à attester (S3).

---

## Findings

### [S2] `super(...)` ne câble pas d'arête vers le ctor de base → exception avalée (à confirmer)

**Problème.** `BodyScanner::visit_stmt` ne teste que `HirStmtKind::Throw`
pour seeder `direct_throw` (may_throw.rs:205-210), et les arêtes d'appel ne
sont construites que sur `HirExprKind::Call` (+ `allocation_ctor_type` pour
`new Foo()`) dans `visit_expr` (:212-297). Or l'appel du constructeur parent
est un **statement** distinct, `HirStmtKind::SuperCall`
(axle_hir/src/visitor/visit.rs:198) — jamais matché comme arête d'appel.

Conséquence : soit `class Base { new(msg) ! IOException { … } }` et
`class Derived extends Base { new(msg) { super(msg); } }`. Le corps de
`Derived::__ctor` contient un `SuperCall` vers `Base::__ctor` (qui throw),
mais **aucune** de ces conditions n'est vraie pour `Derived::__ctor` :

- pas de `throws` déclaré propre,
- pas de `Throw` direct dans son corps,
- pas de `Call` / `new` vers une cible taintée (le `SuperCall` est invisible).

→ `Derived::__ctor` reste **hors** de `may_throw`. Le caller de
`new Derived("x")` voit un ctor « pur » → codegen saute le poll
`axle_has_exception` post-alloc → l'`IOException` levée par `Base::__ctor`
traverse le site sans être captée par le `catch` englobant.

**Pourquoi c'est grave.** C'est exactement l'under-taint que le module-doc
dit vouloir éviter (« a throwing constructor's exception is swallowed »,
may_throw.rs:184-190) — le commentaire ne couvre que le cas `new`, pas le
relais `super`. La non-silence du modèle d'erreur (tout throw attesté) est
rompue sur la chaîne d'héritage.

**Correction.** Dans `BodyScanner::visit_stmt`, matcher
`HirStmtKind::SuperCall(sc)` et câbler l'arête vers le `FunctionId` du ctor de
base (via `sc`'s classe de base → `ctor_lookup`, exactement comme
`record_ctor_edge`). Ajouter un test miroir de
`function_allocating_throwing_ctor_is_in_set` (:554) pour la voie `super`.

**Réf.** may_throw.rs:205-210, :184-201 ; visitor/visit.rs:198.

---

### [S3] `HirCallTarget::Method` traité en arête précise — dépend de la précision de `resolve_call_fid` sur les overloads (à confirmer)

**Problème.** L'arm `Method` résout via `self.program.resolve_call_fid`
(may_throw.rs:246-253) et, sur `Some(fid)`, le traite en arête **précise**.
Si `resolve_call_fid` (call_resolve.rs:24) résout vers le **mauvais** overload
— un `m.put(k, v)` mappé sur un `put` non-throwing alors que l'overload
réellement dispatché throw — le verdict `may_throw` suit un overload qui ne
throw pas → poll sauté → exception avalée.

**Pourquoi.** L'arête précise est un pari sur l'exactitude positionnelle du
résolveur (le même appareil qui a déjà causé des collisions d'overloads
ailleurs — cf. `class_method_decl_fids`). Le fallback `None → unresolvable`
(:250-252) protège contre l'absence, pas contre une **mauvaise** résolution.

**Correction.** Confirmer que `resolve_call_fid` sélectionne l'overload par
signature (pas last-wins). Si l'union des verdicts est plus sûre, tainter dès
qu'**un** overload du nom peut throw (sur-approximation vs. mauvais-overload).

**Réf.** may_throw.rs:240-254 ; call_resolve.rs:24.

---

### [S3] Ctor de handle-class supposé `throws`-free — à attester

**Problème.** Un `HirCallTarget::Constructor` / une alloc dont le `ctor_of`
manque de `ctor_lookup` **mais** dont la classe est une stdlib handle-class
est traité **sans taint** (may_throw.rs:196, :259-267), au motif que le `_new`
synthétisé est « `throws`-free by construction ». Si une handle-class exposait
un `_new` qui **peut** échouer (ouverture de fichier, socket, …) modélisé
comme handle plutôt que comme méthode `! IOException`, son throw serait
invisible → caller sans poll → avalé.

**Pourquoi.** La stdlib montre des ouvertures faillibles (`Path::size` fait
`throw IOException` en cas d'échec `fopen`, path.axle:417-422) : elles sont des
**méthodes** à `throws` déclaré (donc taintées). Le risque n'est réel que si un
`_new` de handle-class encapsule une opération faillible sans `throws`. Reste
à vérifier qu'aucun `_new` synthétisé n'est faillible.

**Correction.** Attester l'invariant « tout `_new` de handle-class est
infaillible » (par un check build.rs ou une convention documentée) ; sinon,
propager le `throws` déclaré du `_new` dans le seed.

**Réf.** may_throw.rs:191-201, :255-273.

---

### [S4] Builtins classés `never-throw` en bloc

**Problème.** L'arm `Builtin(_) | VectorBuiltin` (may_throw.rs:291-295) suppose
qu'aucun builtin ne throw. C'est vrai aujourd'hui (wrappers printf, intrinsics
vectoriels), mais c'est une hypothèse **de bloc** : un futur builtin faillible
(division checkée, parse, conversion bornée) hériterait silencieusement du
« never-throw » et casserait la non-silence sans qu'un match exhaustif ne le
signale (l'arm couvre *tous* les builtins d'un coup).

**Correction.** Quand un builtin faillible apparaîtra, remplacer l'arm-bloc par
une classification par `builtin id` (une table `builtin → may_throw`).

**Réf.** may_throw.rs:291-295.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | **S2** (à conf.) | may_throw.rs:205-210 | `super(...)` non câblé → ctor de base throwing n'entre pas dans may_throw → exception avalée | Matcher `HirStmtKind::SuperCall` → arête vers ctor de base + test |
| 2 | S3 (à conf.) | may_throw.rs:240-254 | Arête `Method` précise dépend de la précision overload de `resolve_call_fid` | Confirmer résolution par signature, sinon sur-approx par nom |
| 3 | S3 (à conf.) | may_throw.rs:196,259-267 | Handle-class `_new` supposé throws-free | Attester l'invariant / propager le `throws` déclaré |
| 4 | S4 | may_throw.rs:291-295 | Builtins classés never-throw en bloc | Table `builtin → may_throw` quand un builtin faillible arrive |

**Le fixpoint est sain dans le sens conservateur** (cibles opaques →
sur-taint), mais la **non-silence** casse sur le relais `super(...)` : le
throw d'un constructeur de base n'est pas attesté chez le dérivé. C'est le seul
under-taint qui produit une exception avalée en code correct, et il vaut un
test miroir de la voie `new Foo()` déjà couverte.
