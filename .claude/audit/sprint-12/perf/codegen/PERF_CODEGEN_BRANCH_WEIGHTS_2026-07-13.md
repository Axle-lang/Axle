# Perf codegen — Poids de branche `!prof` sur les gardes

**Date:** 2026-07-13
**Lens:** perf — quels branchements de garde restent sans profil `!prof`, laissant
le chemin froid inline dans le chemin chaud

Audit lecture seule de l'attache des poids de branche. Périmètre :
`optimization/metadata/branch_weights.rs` (l'infra), tous les sites d'attache
(`git grep branch_weights::`), et les émetteurs de garde qui *devraient*
consommer un profil : `mem/index/gep.rs` (bounds), `ops/const_div.rs` +
`runtime/call_builder.rs` (div/oob), `exceptions/post_call_check.rs` (unwind),
`alloc/refcount.rs` (inc/dec), `expr/match_expr.rs` (bras de match). Sites dont
le gain dépend d'un bench : **(à confirmer)**.

---

## Résumé

L'infra `!prof` est mûre. `BranchProfile` (`branch_weights.rs:22-43`) couvre
cinq patrons : `ExceptionUnwind` (1/2000), `RuntimeErrorGuard` (1/1000),
`LoopContinuation` (1024/1), `NullCheck` (256/1), `UserColdArm` (1/1000), avec
`attach` / `attach_flipped` selon le sens du prédicat physique
(`branch_weights.rs:67-86`). **Tous les gardes runtime funnel** correctement via
`emit_guard_with` → `RuntimeErrorGuard` (`call_builder.rs:270-277`) : bounds
(`gep.rs:281` → `emit_oob_guard`), div-by-zero / INT_MIN (`arith` →
`emit_runtime_guard`), array-size. Les back-edges de boucle (`loops/mod.rs:129`,
`loops/range/compare.rs:73`), le narrowing null-coalesce (`control.rs:117`) et
les champs (`mem/field.rs:160`), et les bras `if` prouvés froids par
`hir_analyses::cold_fn` (`if_stmt.rs:52-55`) sont profilés.

Les manques sont **des branchements froids réels non marqués** — chacun laisse
LLVM traiter le chemin d'abort/rare comme équiprobable, l'inlinant dans la
fenêtre chaude et polluant la prédiction. Aucun profil *incorrect* n'a été
trouvé.

---

## Findings

### [S2] — Les bras de `match` ne portent aucun `!prof`
**`expr/match_expr.rs:59, 68`**

Chaque bras émet `cg.ir().cond_br(matches, on_match_bb, next_bb)` (`:59`) et, si
guardé, un second `cond_br` (`:68`) — **sans aucun poids**. Un `match` à bras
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
  `UserColdArm` sur `if` (`if_stmt.rs:52`) s'étend naturellement aux bras de
  `match` : stamper un bit « bras froid » (un bras qui `throw`/appelle un `cold`
  sur tout chemin) que `match_expr` lirait pour `attach(UserColdArm)`. À défaut,
  marquer le bras de garde de non-exhaustivité (`:116`, `emit_panic_msg`) comme
  froid trivialement.
- **Réf.** `match_expr.rs:37-120` ; `if_stmt.rs:44-56` (patron déjà en place).

### [S3] — Le null-skip de refcount inc/dec n'est pas profilé
**`alloc/refcount.rs:139` (`emit_refcount_inc_ptr`)**

`emit_refcount_inc_ptr` émet `cond_br(is_null, cont_bb, do_bb)` (`:139`) : le
skip sur pointeur null d'un `Nullable<Shared<T>>`. Le pointeur est non-null dans
le cas idiomatique dominant, mais la branche ne porte pas `NullCheck`. Le garde
d'overflow, lui, passe par `emit_runtime_guard` (profilé
`RuntimeErrorGuard`, `refcount.rs:159-166`).

- **Problème.** Chaque `Shared<T>::clone` / drop insère un branchement null que
  LLVM juge équiprobable, alors que la variante non-nullable est de loin la plus
  courante ; le `do_bb` (atomicrmw + garde) reste inline sur le chemin chaud.
- **Pourquoi.** Le refcount inc/dec est posé en masse (capture de closure,
  aliasing partagé) ; c'est exactement le cas `NullCheck` (true=null=froid) →
  `attach_flipped(NullCheck)`.
- **Correction.** Attacher `branch_weights::attach_flipped(cg.context, br,
  NullCheck)` sur le `cond_br(is_null, …)`, comme `mem/field.rs:160` et
  `control.rs:117` le font déjà pour le même prédicat. Aucun fait neuf.
- **Réf.** `refcount.rs:139` vs `mem/field.rs:158-160`.

### [S3] — Les `switch` de dispatch (drop enum / trait) n'ont pas de `!prof`
**`stmt/drop_enum.rs:134` ; `expr/trait_dispatch.rs:113`**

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
- **Réf.** `drop_enum.rs:134`, `trait_dispatch.rs:113` ; kernel `ops.rs:363`.

### [S4] — `LoopContinuation` : back-edge marqué, mais pas la sortie anticipée
**`loops/mod.rs:129, 139`**

Les back-edges portent `LoopContinuation` (1024/1). Les `break` conditionnels
internes (sortie anticipée) restent non profilés : dans un `while` avec un
`break` rare (recherche linéaire trouvant tôt), la branche de break est traitée
équiprobable.

- **Problème.** Layout sous-optimal du corps quand la sortie est rare — mineur.
- **Correction.** Observation ; nécessiterait un fait « fréquence de break » que
  sema ne calcule pas. Différé.
- **Réf.** `loops/mod.rs:120-140`.

---

## Synthèse priorisée

| # | Sévérité | Site | Branche non profilée | Correction | Fait sema |
|---|---|---|---|---|---|
| 1 | S2 (M/L) | `match_expr.rs:59,68` | bras de `match` (dispatch chaud) | `attach(UserColdArm)` sur bras froids | étendre `cold_fn` aux bras (existe pour `if`) |
| 2 | S3 (M) | `refcount.rs:139` | null-skip inc/dec `Shared<T>` | `attach_flipped(NullCheck)` | aucun (déjà fait ailleurs) |
| 3 | S3 (M) | `drop_enum.rs:134`, `trait_dispatch.rs:113` | `switch` sans poids | helper `attach_switch` + défaut froid | fréquence par variante (à créer) |
| 4 | S4 (L) | `loops/mod.rs` | break rare interne | — | différé |

**Verdict.** L'infra `!prof` est bien conçue et **tous les gardes runtime
d'abort sont correctement froids** — le socle est sain. Le gain net le plus
large est [S2] : le `match`, construction de dispatch la plus chaude,
n'obtient aucun poids alors que l'analyse `cold_fn` alimentant `UserColdArm`
existe déjà pour `if`. [S3-2] (null-skip refcount) est un fix trivial et
sans fait neuf — même prédicat, même helper que `mem/field.rs` déjà en place.
Ces deux-là d'abord ; les `switch` (S3-3) demandent une analyse de fréquence
par variante et attendent.
