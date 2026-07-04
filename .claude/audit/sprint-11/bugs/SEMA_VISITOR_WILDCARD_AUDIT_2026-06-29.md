# Bugs — Wildcards dans les walkers HIR (anti-exhaustivité)

**Date:** 2026-06-29

**Lens:** Chasse systématique aux bras `_ =>` / catch-all à l'intérieur des
walkers HIR de `axle_sema` qui **défont l'exhaustivité**. La cause racine
visée : les deux watchdogs greppés (`check_no_hir_stmt_walk_wildcard.sh` et
`check_no_manual_full_hir_walk.sh`) **exemptent explicitement** tout `match`
situé à l'intérieur d'un `impl HirVisit* / HirStmtRewrite` *ou* qui délègue à
`walk_hir_stmt*` / `walk_stmt_rewrite`. Or **tous** les walkers ci-dessous
sont dans l'un de ces deux cas. Conséquence : quand un nouveau variant
`HirExprKind` / `HirStmtKind` est ajouté, le build casse **uniquement** dans
`axle_hir::visitor` (le squelette de descente exhaustif, CONV-028) ; l'auteur
le corrige en ajoutant la descente, et **chaque analyse absorbe
silencieusement le nouveau variant dans son bras `_ =>`** avec le traitement
par défaut. Aucun signal ne force l'auteur à reconsidérer escape /
double-await / async / drop-insertion. C'est exactement la fenêtre de drift
(escape manqué → UAF, move manqué → double-free, gate async manquée →
coroutine miscompilée) que ce lens traque.

> Périmètre : `hir_checks/flow/*`, `hir_checks/ownership/flow/walk/*`,
> `hir_analyses/may_throw.rs`, `hir_passes/escape/*`,
> `hir_passes/drop_insertion/*`, `hir_checks/double_await.rs`,
> `hir_checks/async_check.rs`. Aucune édition de code. Aucun changement du
> contrat de test. Sévérités alignées sur l'échelle bug-hunter (S1/S2/S3).

---

## Résumé

40 bras catch-all recensés (39 `_ =>` + 1 `other =>` binding), dont **36 en
production** et **4 dans `#[cfg(test)]`** (`drop_insertion/mod.rs`
L479/L508/L517/L779 — hors périmètre). Zéro `_ if` et zéro `.. =>`.

Verdict global : **BLOCKED** au sens du lens — il existe des bras où un futur
variant HIR provoquerait silencieusement une **corruption mémoire** (UAF /
double-free) ou une **miscompilation** (coroutine async), sans aucun garde-fou
mécanique.

Tri par danger :

| Classe | Compte | Effet d'un futur variant non traité |
|---|---|---|
| **S1 — corruption silencieuse** | 5 | escape manqué → use-after-return / arena-reset-sous-pointeur-vivant ; move manqué → double-free |
| **S2 — miscompile / UB / faux positif** | 11 | gate async manquée → coroutine cassée ; E0510 manqué → lecture d'une promesse libérée ; faux E0008/E0010 |
| **S3 — diagnostic manqué / défaut étroit** | 8 | E0001/E0724 manqué, classifieur-feeder du blind-spot escape |
| **Sûrs (défaut conservateur correct)** | 12 | `None`/`false`/`Vec::new()` = direction sûre par construction |
| **Test-only (hors scope)** | 4 | — |

Le point structurel : **3 walkers (`break_continue`, `double_await`,
`async_check`) énumèrent exactement 4 variants de boucle dans un `match
&stmt.kind`** — la signature même que `check_no_manual_full_hir_walk.sh`
rejette (`loops >= 4`) — et ne sont sauvés du watchdog *que* par l'exemption
`impl HirVisit`. Ils sont donc précisément le cas que le lens dit non couvert.

---

## Inventaire des wildcards

Légende danger : 🔴 S1 (corruption) · 🟠 S2 (miscompile/UB/faux positif) ·
🟡 S3 (diag manqué / étroit) · 🟢 sûr · ⚪ test-only.

| Fichier:ligne | Type matché (match @L) | Danger | Variant futur à risque |
|---|---|---|---|
| `hir_checks/flow/bool_condition.rs:41` | `&stmt.kind` (L30) | 🟡 | nouveau stmt porteur de condition → E0001 non vérifié (descente OK via walk L43) |
| `hir_checks/flow/break_continue.rs:91` | `&stmt.kind` (L28) | 🟠 | nouvelle boucle → `loop_depth` non incrémenté → `break`/`continue` interne faussement E0008/E0013 (rejet de code valide) |
| `hir_checks/flow/definite_assignment.rs:293` | `&stmt.kind` (L207) | 🟠 | nouveau stmt à branches → join non fait → E0010 manqué → l'ICE codegen que la règle prévient revient |
| `hir_checks/flow/definite_assignment.rs:339` | `&expr.kind` (L298) | 🟠 | nouvelle expr à branches → idem (assigné-sur-une-branche traité comme défini) |
| `hir_passes/escape/arena/escape.rs:32` | `&rhs.kind` (L28) `alias_source_local` | 🟢 | helper : non-local → `None` (conservateur) |
| `hir_passes/escape/arena/escape.rs:85` | `&expr.kind` (L71) `collect_alloc_ids` | 🟡 | nouvelle expr portant une alloc → id non collecté → alimente le blind-spot escape |
| `hir_passes/escape/arena/escape.rs:106` | `&expr.kind` (L100) `record_escaped_slot` | 🟡 | nouveau wrapper autour d'un Local → slot non enregistré → escape blanchi par réassignation manqué |
| `hir_passes/escape/arena/escape.rs:241` | `&receiver.kind` (L215) `handle_assign` | 🟢 | défaut = `mark_frame` (escape conservateur) |
| `hir_passes/escape/arena/escape.rs:275` | `&stmt.kind` (L262) `visit_stmt` | 🔴 | nouveau stmt-position-d'escape → alloc non frame-escapée → promue arène → reset sous pointeur vivant |
| `hir_passes/escape/arena/escape.rs:382` | `&expr.kind` (L290) `visit_expr` | 🔴 | nouvelle expr-position-d'escape (agrégat/stockage) → alloc enfant non marquée → arène UAF |
| `hir_passes/escape/arena/mod.rs:161` | `def` (L157) | 🟢 | non-Class → liste de méthodes vide (correct) |
| `hir_passes/escape/arena/promote.rs:37` | `&expr.kind` (L35) | 🟢 | seul `HeapAlloc` donne un type ; sinon `None` (conservateur) |
| `hir_passes/escape/collector.rs:86` | `&expr.kind` (L70) `mark_if_heap` | 🟡 | nouveau wrapper d'alloc/local → non marqué → alimente le blind-spot stack-escape |
| `hir_passes/escape/collector.rs:151` | `&rhs.kind` (L146) `reassign_source` | 🟢 | RHS sans valeur heap → `None` (conservateur) |
| `hir_passes/escape/collector.rs:180` | `&stmt.kind` (L166) `visit_stmt` | 🔴 | nouveau stmt-position-d'escape → alloc non marquée escaped → stack-promue → use-after-return |
| `hir_passes/escape/collector.rs:302` | `&expr.kind` (L195) `visit_expr` | 🔴 | nouvelle expr-position-d'escape → alloc enfant non marquée → stack-promue → use-after-return |
| `hir_passes/escape/mod.rs:96` | `def` (L92) | 🟢 | non-Class → liste vide |
| `hir_passes/escape/mod.rs:123` | `target` (L117) `resolve_call_fid` | 🟢 | cible non-Function/Method → `None` (conservateur : retient l'arg) |
| `hir_passes/escape/origin.rs:107` | `&expr.kind` (L93) `resolve` | 🟢 | forme sans origine → `None` (conservateur) |
| `hir_passes/escape/promoter.rs:39` | `&expr.kind` (L37) | 🟢 | seul `HeapAlloc` → type ; sinon `None` |
| `hir_passes/drop_insertion/collectors.rs:42` | `def` (L34) | 🟢 | enum sans champ String / non-enum → `None` |
| `hir_passes/drop_insertion/collectors.rs:165` | `&expr.kind` (L149) `ExitEscapeCollector` | 🟢 | défaut = walk complet (collecte tout : conservateur, garde vivant) |
| `hir_passes/drop_insertion/collectors.rs:245` | `&expr.kind` (L209) `MovedOutCollector::visit_expr_post` | 🔴 | nouvelle expr déplaçant un local dans un stockage propriétaire → move non enregistré → free au scope-exit **et** par le destinataire → double-free |
| `hir_passes/drop_insertion/collectors.rs:257` | `&expr.kind` (L254) `peel_to_local` | 🟢 | non-Local/Cast → `None` |
| `hir_passes/drop_insertion/handle_stmt.rs:421` | `stmt.kind` (L364) `handle_stmt` (`other =>`) | 🟠 | nouvelle boucle → `walk_loop_body` (frame de dec par-itération) sauté → `break`/`continue` interne émet des decs contre le mauvais frame (fuite ou double-free) ; délègue sinon à `walk_stmt_rewrite` |
| `hir_passes/drop_insertion/handle_stmt.rs:431` | `&other` (L422) | 🟠 | nouveau stmt avec expr d'en-tête qui throw → `stamp_throwing_calls` non appelé → locals possédés fuités sur l'arête d'unwind |
| `hir_passes/drop_insertion/mod.rs:131` | `ty` (L128) `is_drop_owned_object` | 🟡 | nouveau `HirType` d'objet-possédé → `false` → tié au conteneur au lieu de force-heap → mauvais tier |
| `hir_passes/drop_insertion/returns_fresh.rs:72` | `&e.kind` (L68) `is_fresh_owned` | 🟢 | non-frais → `false` (conservateur) |
| `hir_analyses/may_throw.rs:99` | `def` (L97) | 🟢 | non-Class → `None` |
| `hir_analyses/may_throw.rs:254` | `&expr.kind` (L249) | 🟠 | nouveau variant d'allocation (5e forme) → arête ctor non enregistrée → ctor qui throw non taint → poll post-appel sauté → exception avalée |
| `hir_checks/double_await.rs:110` | `place` (L101) `classify` | 🟢 | PlaceRef hors Local/Param → `None` |
| `hir_checks/double_await.rs:196` | `&stmt.kind` (L173) `visit_stmt` | 🟠 | nouvelle boucle → replay `visit_loop_body` sauté → double-await/double-join manqué (E0510) → lecture d'une promesse libérée = UB ; nouveau stmt à branches → walk séquentiel → faux E0510 |
| `hir_checks/double_await.rs:246` | `&expr.kind` (L202) `visit_expr` | 🟠 | nouvelle expr à branches → faux E0510 ; nouvelle forme de consommation de handle → E0510 manqué |
| `hir_checks/async_check.rs:160` | `&stmt.kind` (L137) `visit_stmt` | 🟠 | nouvelle boucle → `loop_depth` non bumpé → `await` interne non gété (E0721) → la machine à états plate ne peut ré-entrer une boucle structurée → coroutine miscompilée ; nouveau scope protégé → `scoped()` sauté → cleanup non rejoué au suspend |
| `hir_checks/async_check.rs:185` | `&expr.kind` (L166) `visit_expr` (in_async) | 🟠 | nouvelle forme de suspension (await-like) / nouvelle alloc-arène en async → non gétée → coroutine miscompilée |
| `hir_checks/async_check.rs:239` | `target` (L227) `spawn_target_is_async` | 🟡 | nouvelle cible d'appel pouvant être `async` → E0724 manqué (étroit) |
| `hir_passes/drop_insertion/mod.rs:479,508,517,779` | `#[cfg(test)]` | ⚪ | code de test — hors scope |

`hir_checks/ownership/flow/walk/{stmt,branches,mod,expr}.rs` : **zéro
wildcard** (les quatre fichiers énumèrent à plat, sans `_`). De même
`flow/{mod,bare_return,reachable_return}.rs`. Ces walkers sont déjà conformes
au principe d'exhaustivité — un nouveau `HirStmtKind` y casse le build.

---

## Findings

### S1 — Corruption mémoire silencieuse sur un futur variant

#### [S1-001] / [S1-002] Blind-spot d'escape (stack) — `escape/collector.rs:180` (stmt) + `:302` (expr)

`EscapeCollector` (lecture seule) marque chaque `HeapAlloc` qui peut survivre
à son scope ; `StackPromoter` réécrit en `StackAlloc` tout `HeapAlloc` **non**
marqué. Le marquage se fait depuis des **positions d'escape** : `Return`,
`Throw`, `SuperCall`, `TryResources` (visit_stmt L166-180) et `Call(own arg)`,
`StructInit`, `EnumCtor`, `ArrayInit`/`TupleInit`, `ArrayRepeat`, `Assign`/
`Compound` vers non-local, `ShareOwned`, `Spawn` (visit_expr L195-302).

La descente continue toujours (`walk_hir_stmt` L182, `walk_hir_expr` L304),
**mais** une `HeapAlloc` visitée isolément n'est jamais marquée escaped
(c'est précisément ce qui permet la promotion). Donc si un futur variant
introduit une **nouvelle position d'escape** (un nouvel agrégat, une nouvelle
forme de stockage / move-into, un nouveau porteur de valeur), il tombe dans
`_ => {}` : l'alloc enfant n'est pas marquée → `StackPromoter` la réécrit en
`StackAlloc` → le pointeur escape la frame → **use-after-return**. Aucun
diagnostic, aucune erreur de compilation : le binaire segfault sous charge.

Les auteurs connaissent le risque : ils ont **déjà** fermé le sous-cas des
branches conditionnelles via le choke-point `expr.as_control_flow()` +
`for_each_branch` (L192-194, commentaire explicite « so a new such variant
cannot silently reintroduce the unsound stack-promotion blind spot »). Mais le
`match &expr.kind` principal garde son `_ => {}`. La protection est partielle :
seules les *branches* sont couvertes, pas les nouvelles positions
agrégat/stockage.

**FIX:** étendre le pattern de choke-point déjà en place — introduire dans
`axle_hir` un classifieur **exhaustif** des positions d'escape
(`HirExprKind::escape_positions(&self) -> impl Iterator<&HirExpr>` ou un
`for_each_escape_child`), construit comme `as_control_flow`, de sorte que
l'ajout d'un variant casse le build dans **ce** match exhaustif et force une
décision. `collector.rs` et `arena/escape.rs` lisent alors le classifieur au
lieu de ré-énumérer.

#### [S1-003] / [S1-004] Blind-spot d'escape (arène) — `escape/arena/escape.rs:275` (stmt) + `:382` (expr)

Strict miroir de S1-001/002 côté `FrameWalker` (promotion arène). Mêmes
positions énumérées, même `as_control_flow` partiel (L287-289), même
`_ => {}`. Un futur variant-position-d'escape → l'alloc reste éligible à la
promotion arène → `axle_arena_reset` la libère en masse **pendant qu'un
pointeur vivant la référence encore** (retour, champ, autre thread via spawn).
Corruption identique, déclenchée par le reset au lieu du pop de frame.

**FIX:** même classifieur partagé que S1-001 — le code documente déjà
(`escape.rs:286`) que les deux passes « never diverge » via
`for_each_conditional_branch` ; généraliser à toutes les positions d'escape.

#### [S1-005] Move-out non enregistré → double-free — `drop_insertion/collectors.rs:245`

`MovedOutCollector::visit_expr_post` recense les locals **déplacés hors** de la
frame pour que `drop_insertion` **n'émette pas** leur free au scope-exit (le
destinataire en devient propriétaire). Il couvre `Call(own arg)`, `Spawn`, et
`Assign` vers `Field`/`Index`/`Deref` (L210-244). Le commentaire L228-234 est
explicite : sans cet enregistrement, « a scope-exit free here too would
double-free ».

`visit_expr_post` étant post-ordre, la descente est garantie — mais une
**nouvelle expr qui déplace un local dans un stockage propriétaire** (un
nouveau move-into-aggregate, une nouvelle transition de propriété) tombe dans
`_ => {}` : le local n'est pas marqué moved → `drop_insertion` émet son free au
scope-exit **alors que** le destinataire le libère aussi → **double-free**.
C'est le tripwire anti-double-free du corpus d'intégration (exit None/SIGSEGV)
qui sauterait — mais seulement à l'exécution, jamais à la compilation.

**FIX:** classifieur exhaustif `HirExprKind::move_into_owner_targets` dans
`axle_hir`, partagé avec `escape::arena::escape::handle_assign` (qui marque
déjà les mêmes cibles `Field`/`Index`/`Deref`) — l'ajout d'un variant casse le
build et force la décision « est-ce un move propriétaire ? ».

### S2 — Miscompilation / UB / faux positif sur un futur variant

#### [S2-001] / [S2-002] Async — boucle/scope/suspension manqués — `async_check.rs:160` + `:185`

`AsyncRules` énumère les 4 boucles (bump `loop_depth`, L138-145), les scopes
protégés `TryCatch(finally)` / `TryResources` / `Synchronized` / `Defer`
(`scoped()`, L156-159), puis `_ => walk_hir_stmt`. En `visit_expr`, gate
`Await`/`AwaitTimeout` (loop+protected) et `ArenaAlloc`, puis `_ => {}`.

La machine à états async est **plate** : elle ne peut pas ré-entrer une boucle
structurée ni rejouer le cleanup d'un scope protégé sur l'arête
suspend/resume. C'est pour cela que `await` y est interdit (E0721/E0722). Un
futur **variant de boucle** → `loop_depth` non incrémenté → `await` interne non
gété → la coroutine est **miscompilée** (le resume ne retombe pas dans la
boucle). Un futur **scope porteur de cleanup** (un `using`/`with`) → `scoped()`
sauté → cleanup non rejoué → fuite ou double-cleanup. Une futur **forme de
suspension** (nouvel `await`-like) → non gétée → idem.

**FIX:** classifieurs `HirStmtKind::is_loop()` / `is_suspend_protected_scope()`
et `HirExprKind::is_suspension_point()` exhaustifs dans `axle_hir`, lus par
`async_check`, `double_await` et `break_continue` (mutualisation).

#### [S2-003] / [S2-004] Double-await — boucle/branche manquées — `double_await.rs:196` + `:246`

`DoubleAwait` rejoue le corps de boucle deux fois (`visit_loop_body`) pour les
4 boucles, et intersecte les branches mutuellement exclusives (`If`, `Ternary`,
`Match`). Un futur **variant de boucle** → pas de replay → un `await x` /
`.join()` interne consommé à l'itération *k+1* n'est **pas** détecté (E0510
manqué) → le runtime draine le slot à la 1re consommation puis relit une
**promesse libérée = UB**. Un futur **variant à branches** → walk séquentiel
(pas d'intersection) → `await x` dans deux arms exclusifs → **faux E0510**
(rejet de code valide).

**FIX:** mêmes classifieurs `is_loop()` / branches via `as_control_flow`
(déjà partiellement présent ailleurs) ; lecture partagée.

#### [S2-005] Break/continue — faux positif sur une future boucle — `break_continue.rs:91`

Énumère While/DoWhile/ForLoop/ForOf (bump `loop_depth`, `return` chacun), puis
`_ => {}` + `walk_hir_stmt`. Une **future boucle** → `loop_depth` non
incrémenté → un `break`/`continue` dans son corps au niveau 0 → **faux
E0008/E0013** → un programme valide est **rejeté**. (4 variants de boucle
énumérés = signature `check_no_manual_full_hir_walk.sh`, sauvée seulement par
l'exemption `impl HirVisit`.)

**FIX:** `HirStmtKind::is_loop()` exhaustif.

#### [S2-006] / [S2-007] Definite-assignment — branche manquée → ICE codegen — `definite_assignment.rs:293` + `:339`

Énumère les constructions à join (If/While/DoWhile/ForLoop/ForOf/Defer côté
stmt ; Assign/Compound/IncDec/Ternary/Match côté expr) puis `_ => walk_*`. La
règle E0010 existe précisément pour transformer un ICE codegen (`Direct` local
sans init) en compile-fail propre (doc `flow-reachability.md` L60-65). Un futur
**variant à branches** non géré → walk séquentiel → un local assigné sur une
seule branche est traité comme défini sur toutes → **E0010 manqué** → l'ICE
codegen que la règle prévient **revient**.

**FIX:** classifieur de branches partagé (`as_control_flow` + variante stmt).

#### [S2-008] / [S2-009] Drop-insertion — boucle/en-tête-throwant manqués — `handle_stmt.rs:421` + `:431`

`handle_stmt` énumère VariableDecl/Return/Throw/4-boucles/Break/Continue puis
`other =>` (avec un sous-`match &other` qui stamp Expression/If, sinon
`_ => {}`) délègue à `walk_stmt_rewrite` (exempt watchdog par délégation). Une
**future boucle** → `walk_loop_body` (qui pose le frame de dec par-itération
pour break/continue) sauté → un `break` interne émet `emit_loop_exit_decs`
contre le mauvais frame → **fuite ou double-free**. Un **futur stmt à expr
d'en-tête throwante** (comme la condition d'`If`) → `stamp_throwing_calls`
non appelé → les locals possédés vivants au throw **fuient** sur l'arête
d'unwind sans `try` englobant.

**FIX:** `is_loop()` partagé + classifieur des expr d'en-tête porteuses
(`HirStmtKind::header_exprs()`).

#### [S2-010] may_throw — future allocation → ctor-throw avalé — `may_throw.rs:254`

Le match alloc (L249-254) couvre Heap/Stack/Shared/Arena pour enregistrer
l'arête vers le ctor (sinon le poll post-appel du caller est sauté et
l'exception du ctor est avalée — doc `effects.md` L17-24). Une **5e forme
d'allocation** → `_ => {}` → arête ctor non enregistrée → fonction non taint →
exception du constructeur **silencieusement avalée**.

**FIX:** `HirExprKind::alloc_payload() -> Option<&HirAllocation>` exhaustif
dans `axle_hir` (déjà quasi-présent via le dispatch codegen `AllocKind`).

### S3 — Diagnostic manqué / défaut étroit

- **`bool_condition.rs:41`** — futur stmt porteur de condition → E0001 non
  vérifié. La descente continue (L43) ; risque limité (le type-checker
  d'assignabilité peut rattraper). 🟡
- **`collector.rs:86` / `arena/escape.rs:85` / `:106`** — helpers `mark_if_heap`
  / `collect_alloc_ids` / `record_escaped_slot` : un nouveau wrapper d'alloc ou
  de local (au-delà de `Cast`/`AddrOf`/`Local`) → non collecté → **alimente**
  le blind-spot S1. À corriger en même temps que S1-001..004 (un seul peeler
  exhaustif). 🟡
- **`drop_insertion/mod.rs:131`** — `is_drop_owned_object` : un futur `HirType`
  représentant un objet possédé → `false` → tié au conteneur au lieu de
  force-heap → mauvais tier (potentiel double-free arène, étroit). 🟡
- **`async_check.rs:239`** — `spawn_target_is_async` : nouvelle cible d'appel
  potentiellement `async` → E0724 manqué (étroit). 🟡

### Sûrs (défaut conservateur correct, à laisser)

`alias_source_local` (L32), `reassign_source` (collector L151), `handle_assign`
receiver (arena L241, défaut = `mark_frame`), `arena/promote.rs:37`,
`promoter.rs:39`, `arena/mod.rs:161`, `escape/mod.rs:96` + `:123`
(`resolve_call_fid` → `None` = retient l'arg, conservateur), `origin.rs:107`,
`collectors.rs:42` + `:165` (collecte-tout) + `:257` (`peel_to_local`),
`returns_fresh.rs:72`, `may_throw.rs:99`, `double_await.rs:110` (`classify`).
Tous renvoient `None` / `false` / `Vec::new()` / un escape conservateur : un
futur variant y reçoit la **direction sûre** (sous-promotion, reste-heap,
traité-comme-escapant, garde-vivant). Aucune action requise.

---

## Correction systémique

Le défaut n'est pas un bras isolé : c'est que **l'exhaustivité de
`axle_hir::visitor` ne propage aucune obligation aux analyses**. Le build casse
au seul endroit où la *descente* doit être ajoutée ; les *catégories
sémantiques* (position d'escape, point de suspension, boucle, scope protégé,
move-into-owner, header throwant, forme d'allocation) restent décidées par des
`match` privés à chaque analyse, chacun terminé par `_ =>` qui avale le nouveau
variant en silence.

### Recommandation principale — choke-points exhaustifs dans `axle_hir`

Généraliser le pattern **déjà adopté** pour les branches
(`HirExpr::as_control_flow()` + `for_each_branch`) à toutes les catégories
sémantiques que les walkers réinterprètent. Chaque classifieur est un `match`
**exhaustif sans `_`** vivant dans `axle_hir` (L1), donc l'ajout d'un variant
casse le build *là* et force une décision unique, lue ensuite par toutes les
analyses :

| Choke-point proposé | Remplace les `match` privés de | Ferme |
|---|---|---|
| `for_each_escape_child` / `escape_positions()` | collector.rs:180/302, arena/escape.rs:275/382 (+ helpers 85/86/106) | S1-001..004 + feeders |
| `move_into_owner_targets()` | collectors.rs:245, partagé avec arena handle_assign | S1-005 |
| `is_loop()` | break_continue:91, double_await:196, async_check:160, handle_stmt loops | S2-003/005/008 + async |
| `is_suspension_point()` | async_check:185, double_await await arms | S2-001/003 |
| `is_suspend_protected_scope()` | async_check:156-159 | S2-001 |
| `alloc_payload()` | may_throw:254, escape alloc arms | S2-010 |
| join/branch classifier (extension de `as_control_flow` au niveau stmt) | definite_assignment:293/339, double_await branches | S2-004/006/007 |

Avantage : la décision est **stampée une fois** (esprit CONV-001 « sema decides
once »), l'ajout d'un variant déclenche une cascade d'erreurs de compilation
ciblées (« ce nouveau variant est-il une position d'escape ? un point de
suspension ? »), et les analyses lisent un fait au lieu de le ré-dériver — ce
qui supprime aussi le risque de divergence inter-passes (collector vs arena,
déjà signalé comme « never diverge » mais maintenu à la main).

### Recommandation complémentaire — élargir les watchdogs à `impl HirVisit*`

Aujourd'hui `check_no_hir_stmt_walk_wildcard.sh` et
`check_no_manual_full_hir_walk.sh` posent `match_in_impl == 0` comme condition
de déclenchement : tout `match` dans un `impl HirVisit*` est exempté, sur
l'hypothèse que « la descente délègue à `walk_hir_stmt` donc rien n'est
perdu ». L'audit montre que l'hypothèse est **fausse pour la sémantique** : la
descente est préservée, mais le *traitement spécifique* du variant est avalé.

Proposition (à confier à `@dev` / tooling — hors périmètre de ce rapport qui
n'édite rien) : une **3e passe** de watchdog, ou un assouplissement de
l'exemption, qui à l'intérieur d'un `impl HirVisit*` flagge un `match
&{stmt,expr}.kind` énumérant ≥3 variants **dont au moins un bras de boucle**
(`While|DoWhile|ForLoop|ForOf`) terminé par `_ =>`, *sauf* si le match passe
par un classifieur whitelisté (`as_control_flow`, `is_loop`, …). Cela cible
exactement les 3 walkers (`break_continue`, `double_await`, `async_check`) qui
portent la signature `loops>=4` aujourd'hui invisible. L'allowlist par chemin
(comme celle déjà utilisée par `check_no_manual_full_hir_walk.sh` pour
`reachable_return.rs`, `ownership/flow/walk/stmt.rs`, …) absorberait les cas
légitimes restants avec justification d'une ligne.

### Recommandation minimale (si pas de refacto)

À défaut des classifieurs, remplacer les `_ => {}` / `_ => walk_*` **dans les 5
sites S1 et les 6 sites S2** par une énumération explicite des variants
restants se terminant par un bras nommé qui documente l'intention (`HirExprKind::Foo
| HirExprKind::Bar => { /* pas une position d'escape */ }`), de sorte que
l'ajout d'un variant casse la compilation localement. Plus verbeux et fragile
que les choke-points, mais immédiatement build-breaking sans nouveau tooling.

---

## Synthèse priorisée

1. **🔴 S1 (5 sites) — corruption silencieuse, à fermer en priorité.** Les deux
   walkers d'escape (`collector.rs:180/302`, `arena/escape.rs:275/382`) et le
   `MovedOutCollector` (`collectors.rs:245`) : un futur variant-position-
   d'escape ou move-into-owner produit un UAF / arena-reset-sous-pointeur /
   double-free **sans aucun signal compile-time**. Correction : un classifieur
   exhaustif `escape_positions()` + `move_into_owner_targets()` dans `axle_hir`,
   prolongeant le `as_control_flow()` déjà en place. Mutualise collector↔arena
   (divergence aujourd'hui évitée à la main).

2. **🟠 S2 (11 sites, ~6 findings) — miscompile/UB/faux positif.** Les gates
   async (`async_check:160/185`), double-await (`double_await:196/246`),
   break/continue (`:91`), definite-assignment (`:293/339`), drop-insertion
   (`handle_stmt:421/431`) et may_throw (`:254`) partagent **une seule racine** :
   l'absence de classifieurs `is_loop()` / `is_suspension_point()` /
   `is_suspend_protected_scope()` / `alloc_payload()` / branch-join. Un seul lot
   de choke-points ferme les 6 findings d'un coup.

3. **🟡 S3 (8 sites) — diagnostics manqués / feeders du blind-spot.** À corriger
   en même temps que S1 (les helpers `mark_if_heap`/`collect_alloc_ids`/
   `record_escaped_slot` partagent un peeler) et S2-mineur (`bool_condition`,
   `spawn_target_is_async`, `is_drop_owned_object`).

4. **Tooling — élargir les watchdogs à `impl HirVisit*`** (recommandation 2
   ci-dessus) pour que la régression ne puisse plus réapparaître : aujourd'hui
   les 3 walkers à 4-boucles sont structurellement invisibles aux deux gates.

5. **À laisser** : les 12 sites « sûrs » (défaut conservateur) et les 4
   test-only. Toute « total-isation » mécanique de ceux-là ne ferait
   qu'ajouter du bruit sans fermer de trou de soundness.

> Note de confiance : les effets « UAF / double-free / coroutine miscompilée »
> décrits sont la conséquence **logique** d'un futur variant non traité, pas un
> bug actuellement déclenchable (aucun variant manquant n'existe aujourd'hui —
> les analyses sont correctes sur l'ensemble actuel de `HirExprKind` /
> `HirStmtKind`). Le risque est **latent** : il s'arme au prochain ajout de
> variant. C'est exactement la classe « miscompilation qui attend son heure »
> du lens. **(à confirmer par un test : ajouter un variant HIR factice et
> vérifier que le build ne signale rien dans ces walkers.)**

---

## Statut 2026-07-04

Deux variants HIR ont atterri depuis l'audit — `HirExprKind::MatchType` (expr) et `HirStmtKind::ReclaimSlot` (stmt) — ce qui teste in vivo la thèse « latent, s'arme au prochain variant ». Preuves vérifiées par lecture directe.

**S1-004 — blind-spot escape arène, branche `MatchType` — RÉSOLU** (`6c4b997d`, *"route MatchType through ControlFlowRef so for_each_branch sees its arms"*). `MatchType` est désormais routé par le choke-point de branches :
- `axle_hir/src/expr/project.rs:96` : `HirExprKind::MatchType(m) => Some(ControlFlowRef::MatchType(m))` dans `as_control_flow`.
- `project.rs:174` : variant `ControlFlowRef::MatchType(&'a HirMatchType)` ajouté à l'enum fermé.
- `project.rs:208-212` : `for_each_branch` projette un corps par arm de `MatchType`.
- Le walker escape lit ce choke-point (`escape/collector.rs:190-191` : `if let Some(cf) = expr.as_control_flow() { cf.for_each_branch(|b| self.mark_if_heap(b)); }`), donc les arms d'un `match type` en position d'escape sont marqués. Le commentaire d'invariant (« a new such variant cannot silently reintroduce the unsound stack-promotion blind spot ») redevient exact. Miroir arène `arena/escape.rs` couvert par le même `as_control_flow`.

**S2-010 — may_throw, arête ctor d'une future forme d'allocation — RÉSOLU.** Le `match` alloc privé terminé par `_ => {}` a été remplacé par un classifieur exhaustif partagé dans `axle_hir` (esprit de la « Recommandation principale » de ce rapport) :
- `may_throw.rs:232` : `if let Some(ty) = expr.allocation_ctor_type() { self.record_ctor_edge(ty); }`.
- `axle_hir/src/ty/tier.rs:136` `allocation_ctor_type` → `as_allocation` (`tier.rs:61-…`) : `match &self.kind` **exhaustif sans `_`** (les 4 tiers `StackAlloc/ArenaAlloc/HeapAlloc/SharedAlloc` nommés, puis tous les autres variants énumérés à plat). Une 5e forme d'allocation casse le build ici et force la décision — le trou « ctor-throw avalé » ne peut plus s'armer en silence.

**S1-005 — MovedOutCollector, move-into-owner d'une future expr — RÉSOLU.** Le `_ => {}` de `collectors.rs:245` est désormais une **énumération exhaustive** (`collectors.rs:246-259+`) : chaque `HirExprKind` non-transférant est nommé, avec commentaire explicite (`:242-245` : « Enumerated (not `_`) so a NEW `HirExprKind` that moves a local into an outliving location breaks this match and forces a move/no-move decision »). Une nouvelle expr déplaçant un local dans un stockage propriétaire casse le build — le tripwire anti-double-free est armé au compile-time.

**S1-001 / S1-002 / S1-003, S2-001…S2-007 (+ S3 feeders) — RÉSIDUELS non-déclenchables.** Les wildcards latents demeurent (vérifié : `escape/collector.rs:178` et `:299`, `arena/escape.rs` stmt/expr, `async_check.rs:160` et `:185`, `double_await.rs:194` et `:244`, `break_continue.rs:91`, `definite_assignment.rs`, `handle_stmt.rs`). Les deux variants ajoutés ne les ont **pas** armés :
- `MatchType` (expr) est une branche de contrôle : absorbée sainement par `as_control_flow`/`for_each_branch` là où ces walkers descendent déjà les branches ; ce n'est ni une position d'escape-agrégat, ni un point de suspension, ni une boucle.
- `ReclaimSlot` (stmt) est traité exhaustivement là où il compte — `axle_hir/src/query/control_flow.rs:105,167` l'énumère à plat — et n'est ni une boucle ni un scope protégé, donc les `_ => walk_*` des walkers async/boucle lui appliquent la descente correcte sans traitement spécifique manquant.

Le refactor systémique (choke-points `escape_positions()` / `move_into_owner_targets()` / `is_loop()` / `is_suspension_point()` / `is_suspend_protected_scope()` + élargissement des watchdogs à `impl HirVisit*`) reste **déféré** : c'est la fermeture structurelle qui empêcherait toute future régression, mais aucun trou n'est déclenchable sur l'ensemble actuel de `HirExprKind` / `HirStmtKind`. Corps conservé.

**Verdict :** 3 findings fermés (S1-004 par `6c4b997d` ; S2-010 et S1-005 par le delta antérieur, via classifieurs exhaustifs conformes à la recommandation du rapport). Les 5 S1 + 11 S2 restants sont des latents non-armés — refactor choke-points déféré. Rapport maintenu.
