# Perf HIR — Promotion de tier d'allocation

**Date:** 2026-06-29
**Lens:** perf

> Cible : trouver les allocations **heap** qui *pourraient prouvablement* descendre en
> **stack** (`alloca`, le moins cher) ou **arène** (bump O(1) + reset O(chunks)) mais que
> les passes `hir_passes/escape/{collector,promoter,arena}`, `hir_analyses/alloc_routing/`
> et `hir_passes/slot_class/` laissent sur `malloc`/`SharedAlloc` par excès de prudence.
>
> Règle de fond : **une promotion fausse = use-after-free / use-after-reset**. Chaque
> finding ne propose une descente de tier que là où elle est *prouvablement sûre*, et
> chaque finding cite explicitement la garde de soundness qu'il ne faut **pas** retirer.
> Les fixes vivent en sema (CONV-001) : on étend une analyse d'escape, jamais le codegen.

---

## Résumé

Pipeline observé (ordre réel, `hir_passes/escape/mod.rs:181-227`) :
`StackPromoter` (heap→stack) → `promote_arena_allocations` (heap résiduel→arène) →
plus tard `hir_analyses::alloc_routing::run` qui *stampe la stratégie* (libc/huge/calloc)
sur le tier déjà choisi. Les tableaux d'arrays (`MallocArray`, `ArrayRepeat`) **ne passent
jamais** par l'escape : leur tier est décidé directement dans `alloc_routing/strategy.rs`.

| Prio | Finding | Tier manqué | Coût hot-path |
|---|---|---|---|
| **P1-hot** | F1 — args de **constructeur** (`HeapAlloc.args`) toujours marqués escaping, l'ownership du ctor n'est jamais consulté | heap→stack/arène | élevé (construction imbriquée en boucle) |
| **P2** | F2 — le collecteur **stack** n'a pas le fixpoint « held-by-container » du walker arène → des allocs descendent en arène (ou restent heap) là où le stack serait sûr | heap→stack | moyen |
| **P2** | F3 — tail-expr de **bloc imbriqué** marqué frame-escaping dans *tous* les blocs (pas de bit `is_fn_body_tail`) | heap→arène/stack | moyen |
| **P2** | F4 — branches d'un **conditionnel-valeur** (`?:`, `if`-valeur, `match`-arm, `??`) toujours escaping ; le flux du *résultat* n'est pas suivi | heap→arène/stack | moyen |
| **P3** | F5 — `MallocArray` (tableaux dynamiques) jamais arène-promu même scope-local | heap→arène | moyen (malloc/free par itération) |
| **P3** | F6 — `ArrayRepeat` à fill **non byte-réplicable** mais petit & non-échappant jamais stack/arène | heap→stack | faible-moyen (dépend codegen) |
| **P3** | F7 — args de **builtin / vector-builtin** conservativement retenus | heap→stack/arène | faible |
| **P3** | F8 — la passe **arène saute entièrement les lambdas** | heap→arène | faible (niche) |
| **P3** | F9 — `SharedAlloc` (`new shared`) jamais redescendu en heap-owned même sans partage cross-thread | shared→heap-owned | faible, **risqué** |

Total : **1 P1-hot, 3 P2, 5 P3.**

---

## Findings

### [P1-hot] — **crates/axle_sema/src/hir_passes/escape/collector.rs:216-221** (+ `arena/escape.rs:308-318`, `mod.rs:116-125`)

**Optimisation manquée.**
Les arguments d'un site d'allocation d'objet sont traités comme *tous retenus* :

```rust
// collector.rs:216
HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
    for arg in &a.args { self.mark_if_heap(arg); }   // ← chaque arg = escaping, inconditionnel
}
```

`new Foo(new Bar())` marque donc le `HeapAlloc` de `Bar` comme échappant **quelle que soit
l'ownership du paramètre du constructeur de `Foo`**. Or pour un appel de fonction ordinaire,
la passe consulte précisément cette ownership : `resolve_call_fid` + `callee_retains_arg_async`
(`mod.rs:116-172`) ne marquent escaping que les args d'un paramètre `own` (ou callee inconnu /
async). Un paramètre `borrow`/`mut` ne fait *pas* échapper (`stack.md:21`). Le constructeur a
exactement les mêmes `HirParameter` typés avec leur `OwnershipKind`, mais `resolve_call_fid`
retombe sur `_ => None` (et `None` ⇒ « retient », `callee_retains_arg` `mod.rs:141-143`), donc
le fait connu (« ce ctor ne fait que *lire* son argument ») n'est jamais exploité.

Conséquence : tout objet temporaire passé à un constructeur qui se contente de le lire
(`new Logger(new Config(...))`, `new View(borrow model)`, wrappers, builders) reste sur le
heap au lieu de descendre stack/arène.

**Coût.** Construction imbriquée en chemin chaud (boucles de parsing, builders, ré-instanciation
par itération) : un `malloc`+`free` évitable par objet temporaire. Élevé.

**Où corriger (sema).** Dans `collector.rs` et `arena/escape.rs`, pour le bras
`HeapAlloc(a)|StackAlloc(a)|SharedAlloc(a)` : résoudre le `FunctionId` du constructeur de
`a.ty` (via `method_fids` / la table de classe — *(à confirmer : `HirAllocation` n'embarque pas
le `FunctionId` du ctor, il faut le retrouver par `a.ty → classe → constructeur`)*) et n'appeler
`mark_if_heap`/`mark_frame`/`add_alloc_dep` que sur les args pour lesquels
`callee_retains_arg_async(ctor_fid, i, …)` est `true`. Exactement le mécanisme déjà en place pour
`HirExprKind::Call` — il suffit de l'étendre au site d'allocation.

**Gain attendu.** Descente heap→stack (ou arène) de tout argument temporaire passé en
`borrow`/`mut` à un constructeur. Sur du code orienté objet idiomatique, c'est la promotion
manquée la plus fréquente.

**Sûreté.** Sûr **uniquement** parce que `borrow`/`mut` ne peuvent prouvablement pas retenir
l'argument au-delà de l'appel (même invariant que pour les appels ordinaires). Ne **pas**
relâcher pour un ctor inconnu / un param `own` : `own` signifie que le ctor *stocke* l'arg dans
un champ (souvent libéré par `libc::free` du dtor du conteneur), promotion alors interdite — la
garde `is_heap_owned_object` de `arena/escape.rs:21-23` reste la référence. Si la résolution du
`FunctionId` du ctor échoue, retomber sur le défaut conservateur actuel (tout retenu).

**Ref.** `escape-analysis.md:37` (borrow/mut ne causent pas d'escape) ; `mod.rs:136-172`.

---

### [P2] — **crates/axle_sema/src/hir_passes/escape/collector.rs:228-261** (asymétrie collecteur stack ↔ walker arène)

**Optimisation manquée.**
Le **collecteur stack** (`EscapeCollector`) marque escaping *toute* valeur entrant dans un
agrégat ou écrite via une projection non-locale, sans aucun suivi de durée de vie du conteneur :

- `StructInit` → chaque `f.value` marqué escaping (`collector.rs:228-232`)
- `ArrayInit`/`TupleInit`/`ArrayRepeat` → chaque élément escaping (`collector.rs:241-248`)
- `Assign`/`Compound` vers `Field`/`Index`/`Deref` → valeur escaping (`collector.rs:254-269`)

Le **walker arène** (`FrameWalker`, `arena/escape.rs`) est nettement plus fin : il construit un
graphe d'arêtes `held_by_alloc` / `held_by_local` (`escape.rs:42-46`, `176-192`) et propage
l'escape par *fixpoint* (`escape.rs:417-443`). Une valeur placée dans un conteneur qui ne
frame-échappe pas n'est donc *pas* marquée par la passe arène — mais elle l'a déjà été par la
passe stack, qui tourne avant. Résultat structurel : **une alloc dont le conteneur est lui-même
stack-promouvable ne descend jamais en stack**, elle atterrit au mieux en arène (et reste heap
si le conteneur frame-échappe).

**Coût.** Stack = `alloca` (zéro coût). Arène = bump + reset. La perte stack→arène est modeste
par alloc mais structurelle (touche tout code construisant des agrégats locaux). Moyen.

**Où corriger (sema).** Donner au collecteur stack le même fixpoint « held-by-container » que
`FrameWalker` : ne marquer escaping un élément d'agrégat que si le conteneur lui-même échappe.
Mutualiser le graphe d'arêtes plutôt que de le dupliquer (le `OriginMap` est déjà partagé,
`origin.rs`). Idéalement, fusionner les deux walkers en un seul classifieur paramétré par le tier
visé (stack vs frame) pour qu'ils ne divergent plus.

**Gain attendu.** Descente arène→stack (et heap→stack) des valeurs tenues par un conteneur
local prouvablement non-échappant.

**Sûreté.** Le `HeapOwned<class>` stocké dans un champ doit **rester heap** (libéré par
`libc::free` du dtor du conteneur, `arena/escape.rs:226-232`) — toute fusion doit préserver
exactement la garde `is_heap_owned_object`. Conservateur par défaut : conteneur d'origine inconnue
⇒ escaping (`escape.rs:238-241`).

**Ref.** `escape-analysis.md:58-65` ; comparer `collector.rs:228-269` à `arena/escape.rs:168-245`.

---

### [P2] — **crates/axle_sema/src/hir_passes/escape/arena/escape.rs:248-259** (+ `collector.rs:156-163`)

**Optimisation manquée.**
Le tail-expr de **chaque** bloc est marqué frame-escaping, y compris les blocs imbriqués qui
ne sont pas le corps de la fonction :

```rust
// arena/escape.rs:255 — commentaire d'aveu inclus
if let Some(tail) = &block.result {
    self.mark_frame(tail);   // « Conservative: mark frame. (Refinement would require
                             //   threading a "is_fn_body_tail" bit through the visitor.) »
}
```

Même chose côté stack (`collector.rs:159` marque `block.result` de tout bloc). Donc
`let x = { setup(); new T() };` — où `x` est un local non-échappant — voit son `new T()` marqué
escaping et reste **heap**, alors qu'il pourrait être arène (et même stack si `x` ne frame-échappe
pas). À noter : `OriginMap::resolve` (`origin.rs:92-109`) ne gère pas `HirExprKind::Block`, donc
l'origine de `x` n'est même pas tracée — la valeur est marquée directement et perdue pour les deux
passes.

**Coût.** Tout pattern « bloc-expression initialisant un local » (calcul puis allocation,
`let cfg = { …; new Config() };`) paie un malloc/free évitable. Moyen.

**Où corriger (sema).** (1) Threader un drapeau `is_fn_body_tail` dans le visiteur pour ne traiter
en escape que la *vraie* queue du corps de fonction (et seulement quand la fonction la retourne) ;
les tails de blocs internes flottent vers leur binding. (2) Étendre `OriginMap::resolve` pour
peler `HirExprKind::Block` vers son `result`, afin que `let x = { …; alloc }` trace l'origine de
`x` comme les autres inits.

**Gain attendu.** Descente heap→arène (et heap→stack si binding non-échappant) des allocs
produites en queue de bloc.

**Sûreté.** Le tail du *corps de fonction* qui est réellement retourné doit rester frame-escaping —
le drapeau doit être faux par défaut (conservateur). La queue d'un bloc dont la valeur est jetée
(statement-expr) est déjà scope-locale et sûre à promouvoir.

**Ref.** commentaire `arena/escape.rs:250-254` ; `origin.rs:92-109`.

---

### [P2] — **crates/axle_sema/src/hir_passes/escape/collector.rs:192-194** (+ `arena/escape.rs:287-289`)

**Optimisation manquée.**
Chaque branche d'une forme conditionnelle-valeur (`Ternary`, `if`-valeur, bras de `Match`,
opérandes de `??`) est marquée escaping inconditionnellement :

```rust
// collector.rs:192
if let Some(cf) = expr.as_control_flow() {
    cf.for_each_branch(|b| self.mark_if_heap(b));   // chaque branche escaping, quel que soit
}                                                   // le devenir du résultat du conditionnel
```

`escape-promote.md`/`arena/mod.rs:32-33` le confirment : « the result-of-conditional flow is not
tracked ». Donc `let x = cond ? new A() : new B();` garde A et B sur le heap même si `x` est un
local qui ne s'échappe jamais.

**Coût.** Sélection d'objet par condition dans une boucle (dispatch, fabrique par cas) — un
malloc/free évitable par branche prise. Moyen.

**Où corriger (sema).** Traiter le nœud conditionnel comme un *alias multi-origine* : enregistrer
ses branches comme origines candidates du binding/contexte récepteur (via `OriginMap` + le graphe
d'arêtes de F2) et ne les marquer escaping que si le *résultat* du conditionnel échappe. Le
classifieur `for_each_branch` est déjà le point unique — l'enrichir d'un mode « tie-to-result »
plutôt que « toujours escape ».

**Gain attendu.** Descente heap→arène/stack des objets matérialisés en branche d'un conditionnel
dont le résultat reste local.

**Sûreté.** Sûr seulement si le suivi du résultat est complet : si *l'une* des branches échappe ou
si le résultat échappe, *toutes* les branches doivent rester heap (sur-approximation). Tant que ce
suivi n'est pas implémenté, garder le marquage inconditionnel actuel — c'est la garde anti
use-after-return citée en `collector.rs:185-191`. Ne pas promouvoir « à moitié ».

**Ref.** `arena/mod.rs:32-33` ; `collector.rs:185-194`.

---

### [P3] — **crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:256-270** (+ escape ne voit jamais `MallocArray`)

**Optimisation manquée.**
Les tableaux dynamiques `malloc<T>(n)` (`HirExprKind::MallocArray`) ne traversent **aucune** passe
d'escape — `StackPromoter`/`ArenaPromoter` ne réécrivent que `HeapAlloc`. Leur tier est figé par
`decide_malloc_array` à `LibcMalloc`/`HugeAlloc` (jamais `ArenaBump`). Un tampon dynamique
strictement scope-local (`let buf = malloc<i32>(n); …usage local…; // jamais retourné/stocké`)
pourrait bump-allouer dans l'arène par-fonction et être récupéré par `axle_arena_reset` au sortir
du frame, supprimant le couple malloc/free.

**Coût.** Tampon dynamique local recréé par itération en chemin chaud : un malloc + un free par
tour. Moyen.

**Où corriger (sema).** Faire analyser `MallocArray` par `FrameWalker` (le nœud porte déjà un
`HirNodeId` ; l'ajouter à `collect_alloc_ids`/`add_alloc_dep`) et, s'il ne frame-échappe pas et
n'a pas de dtor par-élément non trivial, le réécrire en variant arène. `buffer_drop` retourne déjà
`None` (pas de free) pour `ArenaBump` (`strategy.rs:80-86`), donc `drop_insertion` est déjà cohérent.

**Gain attendu.** Suppression d'un malloc/free par tampon dynamique scope-local.

**Sûreté.** Délicat : l'escape des tableaux dynamiques n'est aujourd'hui *pas du tout* modélisé, et
un buffer d'éléments-objets a un walk de cleanup par-élément (`dynamic-arrays.md`) que l'arène ne
peut pas exécuter. À restreindre aux éléments **triviaux** (primitifs, pas de dtor) et non-échappants.
Commencer ultra-conservateur.

**Ref.** `escape-analysis.md:88` (limite « doesn't handle dynamic arrays ») ; `strategy.rs:30-44`.

---

### [P3] — **crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:218-225**

**Optimisation manquée.**
La voie stack-alloca de `decide_array_repeat` exige un fill **byte-réplicable** :

```rust
// strategy.rs:224
if fill_byte.is_some() && total <= STACK_ALLOC_BYTES_MAX {
    return HirAllocStrategy::StackAlloca;
}
```

Un petit tableau à valeur non byte-réplicable (`Point[64](origin)`, `i64[50](7)` — 7 sur i64
n'est pas byte-réplicable) bien sous le seuil 32 KiB et non-échappant retombe en `LibcMalloc`,
jamais stack ni arène.

**Coût.** Initialisation de petits tableaux constants non-zéro en boucle. Faible-moyen.

**Où corriger.** Étendre la voie stack aux fills constants non byte-réplicables sous le seuil **à
condition** que codegen sache émettre une boucle de remplissage (ou un store déroulé) dans un
`alloca` — aujourd'hui le chemin stack ne fait qu'un `@llvm.memset` (`stack.md:25,36-38`). C'est
donc partiellement une **dépendance codegen** : sema peut stamper `StackAlloca`, mais seulement
si le lowering array sait remplir autrement que par memset. À coordonner.

**Gain attendu.** Descente heap→stack des petits tableaux à fill constant non-réplicable.

**Sûreté.** Sûr côté tier (taille bornée < 32 KiB, pas de débordement de pile). Bloqué tant que
codegen ne gère pas le fill non-memset sur alloca — ne pas stamper avant, sinon mismatch
sema/codegen (la garde `byte_replicable_fill_byte` `strategy.rs:122-159` est précisément là pour
que sema et codegen s'accordent).

**Ref.** `strategy.rs:191-242` ; `stack.md:23-31`.

---

### [P3] — **crates/axle_sema/src/hir_passes/escape/mod.rs:116-125**

**Optimisation manquée.**
`resolve_call_fid` ne résout que `Function` et `Method` ; `Builtin` / `VectorBuiltin` / `Lambda` /
`Import` retombent sur `None` ⇒ « retient tout » (`mod.rs:141-143`). Beaucoup de builtins (math,
ops vectorielles `splat`/`fma`/`sum`) ne retiennent pas un argument objet : un `new T()` passé à
un builtin pur pourrait rester stack/arène.

**Coût.** Faible — peu d'objets heap transitent par des builtins (surtout scalaires/vecteurs).

**Où corriger.** Stamper une table « builtin retient-il l'arg i » (la plupart : non) consultée par
`callee_retains_arg_async`. Les `VectorBuiltin` opèrent sur valeurs SIMD, jamais sur pointeurs heap
retenus.

**Gain attendu.** Marginal ; surtout un nettoyage de conservatisme.

**Sûreté.** N'autoriser le non-retain que pour les builtins explicitement connus comme purs/non
capturants ; défaut = retient. Lambda/Import doivent rester conservateurs (capture opaque,
`arena/mod.rs:33-36`).

**Ref.** `mod.rs:111-172`.

---

### [P3] — **crates/axle_sema/src/hir_passes/escape/arena/mod.rs:87-92**

**Optimisation manquée.**
La passe arène saute **entièrement** les lambdas (`let _ = lambdas;`). La passe stack, elle, tourne
sur les bodies de lambda (`escape/mod.rs:217-221`). Donc une alloc scope-locale *avec dtor non
trivial* dans un corps de lambda — le cas même que vise l'arène — reste heap, alors qu'une alloc
trivialement locale y obtient le stack.

**Coût.** Niche (lambda + arène + objet à dtor scope-local). Faible.

**Où corriger.** Une fois l'analyse de capture de lambda disponible, faire tourner
`collect_frame_escape` + `ArenaPromoter` sur les bodies de lambda non-capturants, en traitant toute
valeur visible dans la capture comme frame-échappant (même règle opaque que le commentaire
`arena/mod.rs:33-36`).

**Gain attendu.** Faible, ciblé closures à arène.

**Sûreté.** La capture de lambda est opaque ; toute valeur potentiellement capturée doit rester
heap. À garder ultra-conservateur jusqu'à une vraie analyse de capture.

**Ref.** `arena/mod.rs:87-92` vs `escape/mod.rs:217-221`.

---

### [P3] — **crates/axle_sema/src/hir_passes/escape/promoter.rs:44-57** (+ `arena/promote.rs:35-39`)

**Optimisation manquée.**
Aucune passe ne redescend jamais `SharedAlloc` (issu de `new shared Foo()`) vers `HeapAlloc`
owned. `StackPromoter` ne réécrit que `HeapAlloc` (`promoter.rs:44`) ; `ArenaPromoter` idem
(`promote.rs:35-39`). Un `new shared` dont la valeur n'est prouvablement jamais partagée
cross-thread ni aliasée paie pourtant le header 16 B + le refcount **atomique**
(`tiers/overview.md:8`) pour rien.

**Coût.** Faible en fréquence, mais cher par occurrence (compteur atomique inc/dec). `shared` est
toutefois un choix utilisateur explicite — l'occurrence « accidentellement non partagé » est rare.

**Où corriger.** *Future-work* : une analyse prouvant l'unicité de propriété et l'absence de
franchissement de thread (`spawn`/champ partagé) pourrait downgrade `SharedAlloc → HeapAlloc`.
Hors de portée d'une analyse function-local actuelle.

**Gain attendu.** Suppression d'inc/dec atomiques + 16 B de header sur les `shared` non partagés.

**Sûreté.** **Risqué — à ne pas implémenter sans analyse inter-procédurale solide.** L'escape est
explicitement function-local (`escape-analysis.md:87`) ; downgrader un `shared` sur la base d'une
vue locale casserait le refcount dès qu'un alias hors-vue existe (double-free / UAF). Mentionné par
exhaustivité du lens (« Shared<T> jamais partagé → tier inférieur ») mais classé prudemment P3 et
**non recommandé** tant que l'unicité n'est pas prouvée globalement.

**Ref.** `tiers/overview.md:8,27` ; `escape-analysis.md:87`.

---

## Synthèse priorisée

1. **F1 (P1-hot) — consulter l'ownership du constructeur sur `HeapAlloc.args`.** C'est la
   promotion manquée la plus fréquente et la plus rentable : le fait nécessaire (ownership des
   params du ctor) est *déjà* dans le HIR, le mécanisme (`resolve_call_fid` +
   `callee_retains_arg_async`) existe déjà pour les `Call` ordinaires ; il suffit de l'étendre au
   site d'allocation. Sûr car borrow/mut ne peuvent retenir. **Premier à faire.**

2. **F2 (P2) — unifier les deux walkers d'escape.** Le collecteur stack est strictement plus
   conservateur que le walker arène (pas de fixpoint held-by-container) : fusionner/paramétrer un
   walker unique ferait remonter en stack quantité d'allocs qui finissent en arène ou heap. Gros
   gain structurel, et supprime un risque de divergence des deux passes.

3. **F3 + F4 (P2) — suivre le flux du résultat des blocs et des conditionnels.** Deux trous du
   même type (« valeur en position-valeur toujours marquée escaping ») : un bit `is_fn_body_tail`
   + l'extension de `OriginMap` aux `Block`/conditionnels rendent arène/stack-promouvables les
   `let x = { … alloc }` et `let x = cond ? a : b` non-échappants.

4. **F5–F8 (P3) — gains ciblés** : arène pour tableaux dynamiques scope-locaux (F5), stack pour
   petits tableaux constants non-réplicables (F6, dépend codegen), non-retain des builtins purs
   (F7), arène dans les lambdas (F8). À traiter après F1–F4.

5. **F9 (P3) — `shared` → owned : ne PAS implémenter** sans analyse inter-procédurale d'unicité.
   Listé pour traçabilité du lens, classé non-recommandé (risque UAF en vue function-local).

**Garde-fous à ne jamais relâcher** (cross-référence soundness) : skip `is_async` /
`carried_body` (`mod.rs:197-208`), classes à dtor jamais arène (`arena/promote.rs:52-53`),
`is_heap_owned_object` force le heap (`arena/escape.rs:21-23,226-232`), `ShareOwned`/`EnumCtor`/
`spawn` toujours escaping (`collector.rs:236-301`), fixpoint `seal`/`seal_reassigns` des
réassignations laundered (`collector.rs:109-138`, `arena/escape.rs:131-161`), stdlib-handle
classes jamais promues (`promoter.rs:30-46`). Toute promotion F1–F8 doit *ajouter* de la précision
sans toucher à ces rails.
