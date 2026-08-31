# Perf codegen — Poids de branche `!prof` sur les gardes

**Date:** 2026-07-13
**Lens:** perf — quels branchements de garde restent sans profil `!prof`, laissant
le chemin froid inline dans le chemin chaud

Audit lecture seule de l'attache des poids de branche. Périmètre :
`optimization/metadata/branch_weights.rs` (l'infra), tous les sites d'attache
(`git grep branch_weights::`), et les émetteurs de garde qui *devraient*
consommer un profil : `runtime/call_builder.rs` (bounds/div/oob),
`exceptions/post_call_check.rs` (unwind), `alloc/refcount/mod.rs` (inc/dec),
`expr/match_expr.rs` (bras de match). Sites dont le gain dépend d'un bench :
**(à confirmer)**.

---

## Résumé

L'infra `!prof` est mûre. `BranchProfile` (`branch_weights.rs:43`, table de
poids `:94`) couvre six patrons : `ExceptionUnwind` (1/2000),
`RuntimeErrorGuard` (1/1000), `LoopContinuation(HirTripCount)`, `NullCheck`
(256/1), `UserColdArm` (1/1000) et `ArenaChunkExhausted` (1/1000, `:80`), avec
`attach` (`:136`) / `attach_flipped` (`:151`) selon le sens du prédicat
physique. `LoopContinuation` est **paramétré par le trip count stampé par sema**
(`HirLoopMeta::trip_count`) : `loop_backedge_weight` (`:117`) rend `(n, 1)` pour
`AtMost(n)` et sature à `UNKNOWN_LOOP_BACKEDGE_WEIGHT = 1024` (`:38`), qui est
aussi le repli `Unknown`.
**Tous les gardes runtime funnel** correctement via `emit_guard_with` →
`RuntimeErrorGuard` (`call_builder.rs:289`, attache `:321`, avec un repli
const-fold de la garde prouvée fausse `:307-310`) : bounds
(`emit_oob_guard`, défini `call_builder.rs:256`, appelé `mem/index/gep.rs:426` et
`loops/precheck.rs:40`), div-by-zero / INT_MIN (`ops/div_guard.rs:121,168,202`,
`ops/vector_div_guard.rs:101`), array-size (`mem/array_alloc_guards.rs:51`,
`mem/array_size.rs:265`). Les back-edges de boucle (`loops/mod.rs:167-171`,
`:181-185`, `loops/range/compare.rs:76-81`), le narrowing null-coalesce
(`expr/control.rs:84-85`), les champs en safe-nav (`mem/field.rs:170-171`) et les
bras `if` prouvés froids par `hir_analyses::cold_fn` (`stmt/if_stmt.rs:43,52,55`,
lu depuis `hir.cold_if_arms` `:146`) sont profilés. L'arène a aussi le sien
(`alloc/arena_inline.rs:374`, `alloc/arena_alloc.rs:150`).

Les manques sont **des branchements froids réels non marqués** — chacun laisse
LLVM traiter le chemin d'abort/rare comme équiprobable, l'inlinant dans la
fenêtre chaude et polluant la prédiction. Aucun profil *incorrect* n'a été
trouvé.

---

## Findings

### [S2] — Les bras de `match` ne portent aucun `!prof`
**`expr/match_expr.rs:66, 75`**

Chaque bras émet `cg.ir().cond_br(matches, on_match_bb, next_bb)` (`:66`) et, si
guardé, un second `cond_br` (`:75`) — **sans aucun poids** ; `branch_weights`
n'est pas même importé dans le fichier. Un `match` à bras
dominant + bras rares (dispatch de tokens, enum avec une variante d'erreur, AST
walk avec un cas fréquent) obtient un layout 50/50 par branche.

- **Problème.** Le chemin le plus fréquent n'est pas garanti en fall-through ;
  LLVM peut placer un bras rare en tête, allongeant la fenêtre I-cache du cas
  chaud et cassant la prédiction sur la cascade `icmp/br` (cf. fiche SWITCH :
  ce `match` est déjà une cascade, donc le layout compte double).
- **Pourquoi.** Le `match` est la construction de dispatch la plus chaude d'un
  compilateur ; un profil même grossier (dernier bras / `_` = froid, ou
  fréquence par bras) rapporte sur tout l'arbre.
- **Correction (côté sema).** L'analyse `cold_fn` qui alimente déjà
  `UserColdArm` sur `if` (`stmt/if_stmt.rs:52`) s'étend naturellement aux bras
  de `match` : `cold_if_arms` est aujourd'hui keyé sur des ids de statement
  `if`, donc aucun stamp n'atteint un bras de `match`. Stamper un bit « bras
  froid » (un bras qui `throw`/appelle un `cold` sur tout chemin) que
  `match_expr` lirait pour `attach(UserColdArm)`. À défaut, marquer le bras de
  garde de non-exhaustivité comme froid trivialement.
- **Réf.** `match_expr.rs:44-131` ; `stmt/if_stmt.rs:43-56` (patron déjà en
  place) ; `read/program.rs:71` (accès `cold_if_arms`).

### [S3] — Le null-skip de refcount inc/dec n'est pas profilé
**`alloc/refcount/mod.rs:199` (`emit_refcount_inc_ptr`), `:293` (dec)**

`emit_refcount_inc_ptr` (`:184`) émet `cond_br(is_null, cont_bb, do_bb)`
(`:199`) : le skip sur pointeur null. La branche ne porte pas `NullCheck`. Le
garde d'overflow, lui, passe par `emit_runtime_guard` (profilé
`RuntimeErrorGuard`, `:220` et `:315`), et l'arête de dernier-drop porte
désormais `attach(RuntimeErrorGuard)` (`:404-411`).

La branche est aujourd'hui **gatée** sur un paramètre `PointerNullability`
(ré-exporté d'`axle_hir`, `refcount/mod.rs:56`) : `NonNull` n'émet **aucune
branche** (`:203`, `:297`). Les producteurs du fait sont
`PointerNullability::of_operand` (`alloc/transitions.rs:139`) et `of_direct_type`
(`closures/mod.rs:86`, `:212`). Un `Shared<T>` prouvé non-null ne paie donc plus
rien ; le résidu `MaybeNull` est ce qui reste non pondéré.

- **Problème.** Chaque `Shared<T>::clone` / drop *sur un pointeur `MaybeNull`*
  insère un branchement null que LLVM juge équiprobable, alors que le cas
  non-null reste le plus courant ; le `do_bb` (atomicrmw + garde) reste inline
  sur le chemin chaud.
- **Pourquoi.** Le refcount inc/dec est posé en masse (capture de closure,
  aliasing partagé) ; c'est exactement le cas `NullCheck` (true=null=froid) →
  `attach_flipped(NullCheck)`.
- **Correction.** Attacher `branch_weights::attach_flipped(cg.context, br,
  NullCheck)` sur le `cond_br(is_null, …)`, comme `mem/field.rs:171` et
  `expr/control.rs:85` le font déjà pour le même prédicat. Aucun fait neuf.
- **Réf.** `alloc/refcount/mod.rs:199`, `:293` vs `mem/field.rs:170-171`.

### [S3] — Les `switch` de dispatch (drop enum / trait) n'ont pas de `!prof`
**`stmt/drop_enum.rs:203` ; `expr/trait_dispatch.rs:116`**

Les deux vrais `switch` LLVM émis (`cg.ir().switch(tag, default_bb, &cases)`) ne
portent aucun poids. Un `switch` accepte `!prof` (une entrée par cas + défaut).
Le `default_bb` d'un drop enum est souvent le cas « aucune variante à libérer »
ou une cible morte ; le marquer froid guiderait le layout.

- **Problème.** Sur un enum à variante dominante (un `Option`-like où `Some` est
  quasi toujours pris), le défaut/les cas rares ne sont pas dépriorisés.
- **Pourquoi.** Gain modéré, limité aux dispatch enum/trait chauds.
- **Correction.** Étendre `branch_weights` d'un helper `attach_switch(profile
  par cas)` ; requiert une fréquence par variante (fait sema à créer) ou, a
  minima, un poids bas sur le `default_bb` quand sema le sait inatteignable.
- **Réf.** `stmt/drop_enum.rs:203`, `expr/trait_dispatch.rs:116` ; kernel
  `builder/ops.rs:456`. Aucun `attach_switch` n'existe dans `crates/3-codegen/`.

### [S4] — `LoopContinuation` : back-edge marqué, mais pas la sortie anticipée
**`loops/mod.rs:167-171, 181-185`**

Les back-edges portent `LoopContinuation`. Les `break` conditionnels
internes (sortie anticipée) restent non profilés : `stmt/break_continue.rs`
n'émet qu'un `br` inconditionnel, et un `break` conditionnel descend par
`stmt/if_stmt.rs:43`, pondéré seulement quand `cold_if_arms` le couvre. Dans un
`while` avec un `break` rare (recherche linéaire trouvant tôt), la branche de
break est traitée équiprobable.

- **Problème.** Layout sous-optimal du corps quand la sortie est rare — mineur.
- **Correction.** Observation ; nécessiterait un fait « fréquence de break » que
  sema ne calcule pas. Différé.
- **Réf.** `loops/mod.rs:160-190`, `stmt/break_continue.rs`, `stmt/if_stmt.rs:43`.

---

## Synthèse priorisée

| # | Sévérité | Site | Branche non profilée | Correction | Fait sema |
|---|---|---|---|---|---|
| 1 | S2 (M/L) | `match_expr.rs:66,75` | bras de `match` (dispatch chaud) | `attach(UserColdArm)` sur bras froids | étendre `cold_if_arms` aux bras (existe pour `if`) |
| 2 | S3 (S) | `alloc/refcount/mod.rs:199,293` | null-skip inc/dec résiduel `MaybeNull` | `attach_flipped(NullCheck)` | aucun (`PointerNullability` élide déjà le cas `NonNull`) |
| 3 | S3 (M) | `drop_enum.rs:203`, `trait_dispatch.rs:116` | `switch` sans poids | helper `attach_switch` + défaut froid | fréquence par variante (à créer) |
| 4 | S4 (L) | `loops/mod.rs` | break rare interne | — | différé |

**Verdict.** L'infra `!prof` est bien conçue et **tous les gardes runtime
d'abort sont correctement froids** — le socle est sain, et il s'est raffiné :
`LoopContinuation` lit le trip count stampé au lieu d'un 1024/1 fixe, et le
null-check de refcount **disparaît entièrement** quand le pointeur est prouvé
`NonNull`. Le gain net le plus large reste [S2] : le `match`, construction de
dispatch la plus chaude, n'obtient aucun poids alors que le canal `cold_if_arms`
alimentant `UserColdArm` existe déjà pour `if`. [S3-2] (le résidu `MaybeNull` du
null-skip refcount) est un fix trivial et sans fait neuf — même prédicat, même
helper que `mem/field.rs` déjà en place. Ces deux-là d'abord ; les `switch`
(S3-3) demandent une analyse de fréquence par variante et attendent.
