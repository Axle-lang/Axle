# Audit — `axle_codegen::hir_codegen::loops`

**Thématique.** Lowering des boucles `while` / `do-while` / `for` C-style / `for-of` sur `Range`, signedness et inclusivité des bornes, variable d'induction, idiomes `memset` / `memcpy`, métadonnées `!llvm.loop`.

**Périmètre exact.** `crates/axle_codegen/src/hir_codegen/loops/{mod.rs, range.rs, metadata.rs, idiom.rs}`. Lecture intégrale + recoupement avec `axle_hir::expr::signedness`, `axle_sema::hir_analyses::index_signedness::stamp`, `axle_sema::hir_analyses::loop_arena_scope`, `axle_sema::hir_checks::range_check`, `axle_sema::hir_builder::stmt::loops`, le dispatcher `stmt::dispatcher`.

**Sévérité dominante.** S1 — un chemin de panic compilateur (range flottant) sans diagnostic ; plus une dérive sema↔codegen S2 (flag arena stampé mais ignoré) avec impact mémoire.

**Risque de régression des corrections proposées.** Faible. Les deux corrections principales sont des gardes ajoutées (un rejet sema `compile_fail`, un câblage codegen du flag déjà calculé par sema). Aucune ne change la sémantique des programmes valides actuels — les samples `compile_pass` n'exercent ni les ranges flottants ni `arena + for-of`, donc aucune ligne verte ne bascule.

---

## Finding 1 — `for x of (lo..hi)` sur des bornes flottantes : panic compilateur, aucun diagnostic (S1)

### Le fait

Sema accepte un `Range<T>` pour **tout `T` numérique**, flottants compris. Le gate de bornes ne vérifie que `is_numeric()` (qui inclut `F32`/`F64`) :

`crates/axle_sema/src/hir_builder/expr/binary/range.rs:22`
```rust
if !lo.ty.is_numeric() { … }      // F64 passe
…
let ty = HirType::Range(Box::new(lo.ty.clone()));   // Range<F64>
```

Le seul check `for-of` côté sema (`hir_checks/range_check.rs:52`) ne vérifie que la *forme* `Range<_>`, jamais que l'élément est entier :

```rust
fn check_for_of_iterable(&mut self, iter: &HirExpr) {
    if !matches!(&iter.ty, HirType::Range(_)) { … }   // Range<F64> accepté
}
```

Le dispatcher route alors vers `for_of_range` (`stmt/dispatcher.rs:87-103`) avec `elem_ty = F64`. Dans `range.rs`, le phi d'induction est bâti au type `ll_elem` (= f64), puis la comparaison de bornes appelle `into_int_value()` sur cette valeur flottante :

`crates/axle_codegen/src/hir_codegen/loops/range.rs:238-243`
```rust
let cond = cg.mcg.builder.build_int_compare(
    pred,
    i_value.into_int_value(),   // i_value est un FloatValue → panic inkwell
    hi_val.into_int_value(),
    labels::LL_LOOP_IND_CMP,
)?;
```

et l'incrément `build_induction_inc` fait pareil (`range.rs:330`, `emit_latch`) : `i_value.into_int_value()`.

`BasicValueEnum::into_int_value()` d'inkwell `panic!`-e quand la valeur n'est pas un `IntValue`. Aucun `Result`, aucun `Span`, aucun E0xxx : c'est un crash sec du compilateur sur une entrée utilisateur parfaitement parseable (`for x of (0.0 .. 2.0) { … }`).

### Pourquoi c'est un risque ou un bug

Violation directe de CONV-023 (zéro `panic!` en production) et du principe « jamais masquer/laisser exploser une erreur » : une entrée source légitime fait paniquer le compilateur au lieu de produire un diagnostic. C'est S1 (crash compilateur). Le bug est **latent** uniquement parce qu'aucun sample n'exerce un range flottant — rien dans le code ne l'interdit, et `is_numeric()` ouvre grand la porte.

### Correction / durcissement proposé (iso-sémantique)

La bonne couche est **sema** (sema décide, codegen transcrit). Ajouter dans `hir_checks/range_check.rs` (ou directement dans `hir_builder/stmt/loops.rs::for_of`, là où l'élément type est connu) un rejet : un `for-of` dont l'élément de `Range` n'est pas un entier déclenche un `SemanticError` neuf (p. ex. `for_of_range_must_be_integer`) portant le `Span` de l'itérable. Cela transforme le crash en `compile_fail` propre. La forme `0.0..2.0` en *expression* standalone (struct `RangeBinary`) reste autorisée — seul l'usage comme itérable de boucle est gaté, donc iso-sémantique pour tout programme qui compile aujourd'hui.

Défense en profondeur côté codegen (optionnelle, à garder même après le gate sema) : en tête de `for_of_range`, si `ll_elem` n'est pas un type entier, retourner `Err(internal_err(msg::FOR_OF_RANGE_ELEM_NOT_INTEGER))` au lieu de laisser `into_int_value()` paniquer — un internal_err à la place d'un crash respecte CONV-023.

**Sévérité : S1.**

---

## Finding 2 — `arena_per_iteration` stampé par sema sur `ForOf`, ignoré par `for_of_range` : dérive sema↔codegen, fuite de footprint arène (S2)

### Le fait

La passe sema `loop_arena_scope::compute` stampe explicitement le flag sur les `for-of` qualifiants :

`crates/axle_sema/src/hir_analyses/loop_arena_scope.rs:82-86`
```rust
HirStmtKind::ForOf(fo) => {
    let body_outer = visible.clone();
    fo.arena_per_iteration = body_qualifies(&fo.body, &body_outer);   // peut devenir true
    annotate_block(&mut fo.body, &body_outer);
}
```

Le contrat (doc en tête du fichier) : quand le flag est `true`, « codegen reads the flag and wraps the body between `axle_arena_mark` and `axle_arena_reset_to_mark` so the per-thread arena's peak footprint stays bounded by one iteration's allocations ».

Or `for_of_range` — le **seul** chemin de lowering d'un `for-of` (le dispatcher rejette tout itérable non-`Range`) — ignore le flag et fixe `arena_mark: None` en l'assumant :

`crates/axle_codegen/src/hir_codegen/loops/range.rs:279-285`
```rust
// Range-driven for-of / for-in lower outside `HirLoopBuilder`
// and carry no per-iteration arena mark: the `arena_per_iteration`
// flag on `HirForOfStmt` / `HirForInStmt` has no effect here.
arena_mark: None,
```

`HirLoopBuilder::build` (while / do-while / for-loop) honore correctement le flag (`mod.rs:163-186`) ; seul le `for-of` range le perd.

### Pourquoi c'est un risque ou un bug

Un fait décidé et stampé par sema n'est pas transcrit par codegen — exactement la dérive que CONV-001/004 existent pour bannir, ici dans le sens « codegen ne transcrit pas ce que sema a décidé ». Conséquence concrète : un corps

```
for i of (0..n) {
    let p = arena Point(i, i);   // ArenaAlloc, ne s'échappe pas → body_qualifies == true
    use(p);
}
```

obtient `arena_per_iteration = true`, mais codegen n'émet **aucun** mark/reset par itération. L'arène bump croît de façon non bornée sur `n` itérations au lieu d'être rembobinée à chaque tour. Ce n'est pas un use-after-free (le `None` est conservateur côté sûreté), mais c'est une **régression de footprint mémoire** silencieuse contredisant la garantie documentée de la passe — un programme prévu pour tourner en O(1) d'arène consomme O(n). S2 (bug logique + impact mémoire), non détecté car aucun sample ne combine `arena` et `for-of`.

### Correction / durcissement proposé (iso-sémantique)

Câbler le flag dans `for_of_range`, en miroir de `HirLoopBuilder::build` :
1. récupérer `fo.arena_per_iteration` (le passer en paramètre à `for_of_range` depuis le dispatcher, à côté de `body_has_outer_continue`) ;
2. si `true`, `emit_arena_mark` avant `emit_range_body`, stocker le mark dans le `LoopContext` (champ `arena_mark`) au lieu de `None`, et émettre `emit_arena_reset_to_mark` sur le chemin fall-through avant le back-edge **et** dans les blocs increment (`emit_range_update` / `emit_range_increment_in_body_tail`), comme `stmt::break_continue` le fait pour break/continue.

C'est iso-sémantique : pour `arena_per_iteration == false` (cas actuel de tous les samples) rien ne change ; pour `true`, on rétablit la garantie que sema promet déjà.

À défaut d'implémenter le wrap maintenant : au minimum, faire en sorte que sema **ne stampe pas** `true` sur `ForOf` (laisser `loop_arena_scope` mettre `false` sur les `for-of` tant que codegen ne sait pas les rembobiner) — ainsi le flag ne ment plus. La première option est préférable (récupère le bénéfice), la seconde supprime la dérive sans risque.

**Sévérité : S2.**

---

## Finding 3 — Range inclusif jusqu'au max du type : incrément `nsw`/`nuw` produit un poison utilisé en branche (S3)

### Le fait

`build_induction_inc` annote l'incrément avec `nsw` **et** `nuw`, en s'appuyant sur l'invariant déclaré « Sema guarantees the induction stays in `[lo, hi)` with `hi` typed and finite » :

`crates/axle_codegen/src/hir_codegen/loops/range.rs:27-46`
```rust
let next = cg.mcg.builder.build_int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
unsafe { LLVMSetNUW(next.as_value_ref(), 1); }   // nsw + nuw
```

Mais pour un range **inclusif** `lo..=hi`, l'induction atteint réellement `hi`, puis `emit_latch` exécute encore une fois `next = hi + 1`. Si `hi` vaut la valeur max du type d'élément (`for i of (0..=2147483647)` en i32, ou un i8 `0..=127`), `hi + 1` déborde. Avec `nsw nuw`, le résultat est `poison`. Ce poison devient l'incoming du phi, puis sert d'opérande à la comparaison de bornes du tour suivant — `icmp` puis `br` sur une condition dérivée d'un poison est UB LLVM. Aucun gate sema ne rejette un range inclusif atteignant le max du type (recherche `inclusive.*max` / `checked_add` dans `hir_analyses` : seul `bind_induction_range` protège son *propre* `hi+1` de calcul de bornes, pas l'incrément runtime). Le commentaire « `[lo, hi)` » est de surcroît inexact pour le cas inclusif (où l'intervalle effectif est `[lo, hi]`).

### Pourquoi c'est un risque ou un bug

Cas limite étroit mais réel : il faut un range inclusif littéral jusqu'au max exact du type. À ce point, la dernière itération est correcte sémantiquement (le corps tourne le bon nombre de fois) mais le post-incrément génère un poison consommé par la branche d'en-tête — UB que les passes LLVM peuvent exploiter (DCE de la sortie, boucle infinie). S3 : la fenêtre de déclenchement est très petite et le résultat observable seulement sous optimisation agressive, mais l'invariant affiché par le commentaire est faux pour l'inclusif.

### Correction / durcissement proposé (iso-sémantique)

Deux options, toutes deux iso-sémantiques pour les ranges qui n'atteignent pas le max :
- **Sema** : refuser (ou ne pas marquer `BothNonNeg` et émettre un diagnostic) un range inclusif littéral dont `hi` == max du type d'élément ; c'est la couche correcte. Pour les bornes non-littérales, le cas est par nature non décidable statiquement.
- **Codegen** : pour un range inclusif, ne pas poser `nuw`/`nsw` sur le tout dernier incrément n'est pas faisable simplement ; alternative robuste — comparer avec une borne *exclusive* synthétique en élargissant l'induction d'un bit (lower `i64` même pour i32) de sorte que `hi+1` ne déborde jamais le type d'induction. Plus lourd ; à réserver si le gate sema ne suffit pas.

Au minimum : corriger le commentaire de `build_induction_inc` pour qu'il dise la vérité (l'intervalle est `[lo, hi]` en inclusif) et y consigner l'hypothèse `hi < TYPE_MAX` comme précondition réelle.

**Sévérité : S3.**

---

## Finding 4 — Commentaire `unsafe { LLVMSetNUW }` : justification partiellement spéculative (S4)

### Le fait

`crates/axle_codegen/src/hir_codegen/loops/range.rs:36-45`
```rust
// SAFETY: `next` is a fresh add instruction we own; setting
// additional flags is a pure annotation that doesn't change
// result types or ABI. `LLVMSetNUW` on a non-add silently
// no-ops — but inkwell's `build_int_nsw_add` always returns an
// add instruction.
unsafe { … LLVMSetNUW(next.as_value_ref(), 1); }
```

Le bloc `unsafe` est correct sur le fond (poser un flag sur une instruction qu'on vient de créer ne casse pas la mémoire). La note `// SAFETY:` est concrète et conforme à CONV-030. Rien à corriger sur la sûreté mémoire ici — c'est sain.

### Pourquoi c'est un risque ou un bug

Pas un bug. Le point d'attention : la phrase « `LLVMSetNUW` on a non-add silently no-ops » est une affirmation sur le comportement de LLVM dont on ne dépend pas (on a déjà l'invariant « toujours un add »). Elle ne nuit pas mais introduit une justification qui n'est pas la vraie raison de sûreté.

### Correction / durcissement proposé (iso-sémantique)

Aucune action requise. Si on veut resserrer : retirer la phrase spéculative sur le no-op et garder uniquement l'argument réel (instruction fraîche, possédée, add garanti). Cosmétique.

**Sévérité : S4.**

---

## Ce qui est SAIN (calibrage anti-correction destructrice)

Pour éviter toute « correction » qui casserait du code correct :

- **Signedness des bornes** (`emit_range_compare:232-237`). Le `match (inclusive, both_bounds_nonneg)` est exhaustif (CONV-003) et correct : `BothNonNeg` n'est stampé par sema (`index_signedness/stamp.rs:31-37`) que lorsque `lo` ET `hi` sont des littéraux ≥ 0, donc l'usage de prédicats non-signés (ULT/ULE) est sûr — l'induction reste dans `[lo, hi]` non négatif. Pas d'off-by-one : `<` (exclusif) vs `<=` (inclusif) est correctement mappé.
- **`inclusive` est bien un champ typé**, pas un `bool` positionnel anonyme au call-site — il voyage dans `HirRangeBinary.inclusive` et est lu nommément. CONV-015 respecté côté donnée. (Le paramètre `inclusive: bool` / `both_bounds_nonneg: bool` de `emit_range_compare` reste un `bool` positionnel — voir note ci-dessous, mineure.)
- **Idiome `memset`/`memcpy` reversed-range** (`idiom.rs:195-266`). Le `clamp_count_nonneg` (select `count s>= 0 ? count : 0`) + le gate const-fold `count_const > 0` ferment correctement la faille « range inversé → count négatif → span exabyte → OOB ». Le test `array_fill_dynamic_range_clamps_count_to_nonneg` verrouille le `select` au niveau IR. Le garde `is_same_buffer` (memcpy overlapping = UB) est présent. C'est du travail solide, ne pas y toucher.
- **`emit_range_increment_in_body_tail`** : le `get_insert_block().unwrap_or(body_bb)` (range.rs:376) est un `unwrap_or`, pas un `unwrap` — pas de panic (CONV-021 ok). La gestion du corps auto-terminé (bloc mort + phi avec prédécesseur unreachable) est correcte et bien documentée.
- **Métadonnées `!llvm.loop`** (`metadata.rs`). Le match sur `VectorizeHint` est exhaustif (CONV-003), le patch self-reference du slot 0 est documenté et nécessaire, `set_metadata` propage son erreur en `internal_err` (pas de panic). Sain.
- **`HirLoopBuilder`** (`mod.rs`) : honore `arena_per_iteration` sur les chemins fall-through, gère `latch_br` pour les métadonnées, `DoWhile` sans condition surfacé en `internal_err` (pas de `unwrap`). Sain.

**Note mineure (S4, non listée comme finding séparé).** `emit_range_compare` prend `inclusive: bool` et `both_bounds_nonneg: bool` en positionnels adjacents (range.rs:225-228) : deux `bool` côte à côte = risque d'inversion au call-site (CONV-015). Iso-sémantique : remplacer par des enums dédiés (`Inclusive::{Yes,No}`, réutiliser `RangeSignedness`) ou les regrouper. Le call-site unique (range.rs:147-156) limite le risque réel.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression du fix | Action |
|---|---------|---------------|----------|--------------------------|--------|
| 1 | `for-of` sur range flottant → `into_int_value()` panic, aucun diagnostic | `loops/range.rs:238,330` + `sema/hir_checks/range_check.rs:52` | **S1** | Faible (gate sema + `compile_fail`) | Rejeter en sema un `for-of` à élément non entier ; défense `internal_err` en codegen |
| 2 | `arena_per_iteration` stampé sur `ForOf` mais ignoré par `for_of_range` → footprint arène non borné | `loops/range.rs:279-285` vs `sema/.../loop_arena_scope.rs:82-86` | **S2** | Faible (flag déjà calculé) | Câbler mark/reset par itération comme `HirLoopBuilder::build`, ou ne pas stamper `true` tant que non câblé |
| 3 | Range inclusif jusqu'au max du type → incrément `nsw nuw` poison utilisé en branche (UB) | `loops/range.rs:27-46` | **S3** | Faible | Gate sema sur `hi == TYPE_MAX` inclusif ; corriger le commentaire `[lo,hi)`→`[lo,hi]` |
| 4 | Note `// SAFETY:` avec justification spéculative (no-op LLVMSetNUW) | `loops/range.rs:36-45` | **S4** | Nul | Cosmétique : garder l'argument réel uniquement |
| — | Deux `bool` positionnels adjacents dans `emit_range_compare` | `loops/range.rs:225-228` | S4 | Faible | Enums dédiés / regroupement (CONV-015) |
