# Perf codegen — Émission du `switch` de match (jump table vs cascade `br`)

**Date:** 2026-07-13
**Lens:** perf — un `match` dense sur entiers/tags enum devient-il un `switch`
LLVM (jump table) ou une cascade de comparaisons `icmp eq + br`

Audit lecture seule. Périmètre : `expr/match_expr.rs` + `expr/match_enum.rs`
(match producteur de valeur), `stmt/drop_enum.rs` et `expr/trait_dispatch.rs`
(les deux seuls consommateurs du `switch` kernel), et le primitif
`FnBuilder::switch` (`axle_codegen_kernel/src/builder/ops.rs:456`). Sites dont
le gain dépend d'un bench : **(à confirmer)**.

---

## Résumé

Axle possède **deux régimes de dispatch incohérents** :

1. **Un vrai `switch` LLVM** est émis exactement à deux endroits :
   - `stmt/drop_enum.rs:203` — dispatch de destruction par tag d'enum ;
   - `expr/trait_dispatch.rs:116` — dispatch de méthode par `__type_id` (RTTI).
   Les deux appellent `cg.ir().switch(tag, default_bb, &cases)` — le backend en
   fait une jump table ou un arbre binaire selon la densité, gratuitement.

2. **Une cascade `icmp eq + cond_br`** pour le `match` **producteur de valeur**
   (le `match` que l'utilisateur écrit). `pattern_matches` (`match_expr.rs:151`)
   renvoie un `i1` par bras, et `match_expr` chaîne
   `cond_br(matches, arm, next)` (`:66`) bras après bras. Un `match` sur N
   littéraux entiers ou N tags d'enum → **N comparaisons séquentielles**, jamais
   une jump table.

C'est l'asymétrie centrale : le chemin de dispatch le plus chaud d'un
compilateur (interpréteur d'opcodes, walk d'AST, lexer) est en O(n) branches,
alors que l'outil O(1) — `cg.ir().switch` — existe déjà et est utilisé pour le
drop.

---

## Findings

### [S1] — `match` sur littéraux/tags denses lowerisé en cascade O(n), pas en `switch`
**`expr/match_expr.rs:44-131, 151` ; `expr/match_enum.rs:25-43`**

`match_expr` boucle sur les bras et émet, pour chacun, un `icmp eq` (via
`match_int_eq` `:315` pour un littéral, `match_enum_variant`
`match_enum.rs:43` pour un tag d'enum) suivi d'un `cond_br` (`:66`). Pour
`match op { 0 => …, 1 => …, …, 31 => … }` (32 opcodes), l'IR contient 32
`icmp`/`br` en chaîne : le bras 31 coûte 32 comparaisons.

- **Problème.** O(n) comparaisons + n branchements mal prédits au lieu d'un
  saut indirect O(1) par jump table. `SimplifyCFG` de LLVM sait *parfois*
  reconstruire un `switch` à partir d'une chaîne d'`icmp-eq-contre-constante sur
  la même valeur` (« switch formation »), mais **seulement** si les bras n'ont ni
  binder, ni garde, ni pattern composite — or `match_expr` matérialise un binder
  en alloca (`match_expr.rs:166`), gère les gardes (`:71-77`), les or-patterns
  (`match_or`, `:275`), les ranges (`match_int_range`, `:363`) et les structs
  (`match_struct`, `:219`), plus `match_null_literal` (`:296`),
  `match_string_literal` (`:342`) et `match_const_eq` (`:411`).
  Ces formes **bloquent** la reformation ; la cascade reste.
- **Pourquoi.** Le dispatch par tag est la boucle chaude d'un
  interpréteur/tokenizer ; passer de O(n) à O(1) par jump table est le gain
  structurel le plus large de tout l'audit codegen.
- **Correction (côté sema).** Sema connaît la forme de chaque bras. Stamper sur
  le nœud `Match` un fait « dispatch dense » : *tous* les bras sont des patterns
  à discriminant unique (littéral entier / bool / char / tag d'enum sans
  binder-hors-payload) sans garde, avec discriminants distincts. Codegen lit ce
  bit et émet `cg.ir().switch(scrutinee_ou_tag, default, &cases)` — **le même
  primitif que `drop_enum` déjà** — avec un bloc par bras, laissant le backend
  bâtir la jump table. Les bras avec payload/binding restent gérés dans chaque
  bloc de cas (le `switch` route, le bloc destructure). Aucun stamp de ce genre
  n'existe aujourd'hui : rien dans `crates/2-sema/axle_sema/src` ne nomme un
  dispatch dense ou une jump table.
- **Réf.** `match_expr.rs:151-273` (dispatcher cascade) ; contraste
  `stmt/drop_enum.rs:203` et `expr/trait_dispatch.rs:116` (switch déjà en
  place) ; kernel `builder/ops.rs:456-462` (le primitif, avec sa garde contre le
  double terminateur).

### [S3] — Le match d'enum ne partage pas le `switch` du drop d'enum
**`expr/match_enum.rs:25-43` vs `stmt/drop_enum.rs:203`**

`match_enum_variant` (`:25`) fait un
`int_compare(IntPredicate::EQ, tag, disc, LL_MATCH_EQ)` par bras (`:43`) — la
même cascade — alors que le **drop** du même enum, sur le même tag, utilise un
`switch` (`drop_enum.rs:203`). Deux chemins pour le même `{ tag, storage }`.

- **Problème.** Incohérence : un `match e { Variant0 => …, … }` sur enum à
  discriminants denses est O(n) tags comparés, alors que sa destruction est O(1).
- **Correction.** Le fait « dispatch dense » de [S1] couvre directement le cas
  enum : extraire le tag une fois (`unwrap_enum_tag`) et `switch` dessus, chaque
  cas faisant le `bind_enum_payload` existant.
- **Réf.** `expr/match_enum.rs:25-43` ; `stmt/drop_enum.rs:203`.

### [S3] — Cascade + slot de merge : double coût mémoire sur le `match` chaud
**`expr/match_expr.rs:42, 95, 131`**

Au-delà de la cascade, chaque `match` alloue un `merge_alloca` (`:42`) et stocke
le résultat par bras avant de recharger (`:95`, `:131` — cf. fiche
ALLOCA_PROMOTION [S3]). En régime `switch`, la structure jump-table +
bloc-par-cas se scelle naturellement en `phi`, supprimant à la fois la cascade
**et** le merge mémoire.

- **Correction.** Le passage à `switch` de [S1] rend le merge phi-able ; traiter
  les deux ensemble.
- **Réf.** `match_expr.rs:42-131`.

### [S4] — `switch` de dispatch sans indice de densité (délégué à LLVM, OK)
**`stmt/drop_enum.rs:203` ; `expr/trait_dispatch.rs:116`**

Les `switch` existants ne portent pas d'info de densité ; c'est **correct** —
LLVM choisit jump table vs arbre binaire vs lookup table selon la densité des
cas lui-même. Aucune action, noté pour complétude (ne pas croire à un manque).

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Fait sema |
|---|---|---|---|---|---|
| 1 | S1 (L) | `match_expr.rs:151-273` | `match` dense en cascade O(n) `icmp/br` | émettre `cg.ir().switch` (primitif déjà là) | stamp « dispatch dense » sur `Match` |
| 2 | S3 (M) | `match_enum.rs:25-43` | match enum en cascade ≠ drop enum en switch | même stamp, `switch` sur tag | idem #1 |
| 3 | S3 (M) | `match_expr.rs:42-131` | merge mémoire en plus de la cascade | phi via la structure switch | idem #1 |
| 4 | S4 (—) | `drop_enum.rs:203` | switch sans densité | rien (LLVM décide) | — |

**Verdict.** Le finding [S1] est le **plus rentable de la campagne codegen** :
le `match` producteur de valeur — dispatch le plus chaud d'un compilateur — est
lowerisé en cascade O(n) que `SimplifyCFG` ne peut pas reformer dès qu'un bras a
binder/garde/pattern composite, alors que le primitif `switch` qui produit une
jump table O(1) **existe déjà** et sert le drop d'enum et le dispatch de trait.
Il ne manque qu'un fait sema « tous les bras sont des discriminants distincts
sans garde » pour router codegen vers `cg.ir().switch`. Les findings 2 et 3
tombent avec le même stamp. À attaquer en premier ; mesurer sur un dispatch
d'opcodes (`axle bench`) avant/après.
