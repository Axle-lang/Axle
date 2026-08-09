# Perf codegen — Repli constant à l'émission (const-fold)

**Date:** 2026-07-13
**Lens:** perf — ce qui reste constant-foldable à l'émission mais est émis
dynamiquement (littéraux, tailles `sizeof`, offsets/GEP constants)

Audit lecture seule. Périmètre : `expr/leaves/literals.rs` (feuilles scalaires),
`ops/arith.rs` + `ops/const_div.rs` (arith), `aggregates/array/{fill,alloc}.rs`
et `alloc/transitions.rs` (tailles), `mem/index/gep.rs` + `mem/field.rs` (GEP).
Contexte pipeline : le spec `-O0` est `always-inline,mem2reg,sroa,simplifycfg`
(`config.rs:103`) — **pas de passe de const-fold dédiée** au-delà de ce
`simplifycfg`/`instcombine` implicite du builder. Sites incertains : **(à
confirmer)**.

---

## Résumé

Le repli constant est couvert par **trois lignes de défense**, ce qui rend les
manques à l'émission étroits :

1. **Sema `const_fold` (HIR)** replie l'arithmétique constante *avant* codegen —
   `2 + 3` n'arrive jamais comme un `add` (catalogue d'optimisations HIR).
2. **Le builder inkwell/LLVM** replie tout instruction à opérandes constantes à
   la volée : `build_int_add(const, const)` renvoie une constante repliée. Donc
   même un `add i32 2, 3` résiduel ne devient pas une instruction.
3. **Les feuilles** émettent directement des constantes : `lower_int`/`float`/
   `bool`/`char`/`null` → `const_int`/`const_float`/`const_null`
   (`literals.rs:13-62`) ; les indices de GEP de champ sont des `const_int`
   (`match_expr.rs`, `field_gep.rs`), que LLVM plie dans l'offset.

Le seul canal résiduel est le **constexpr `sizeof`** (`elem_ty.size_of()` →
`ptrtoint (getelementptr … null)`), déjà neutralisé au site le plus chaud
(remplissage) mais potentiellement vivant ailleurs. La fiche est donc de faible
sévérité — le socle est sain.

---

## Findings

### [S3] — Constexpr `sizeof` émis hors du chemin fill (alloc / transitions)
**`aggregates/array/fill.rs:65-108` (traité) ; `array/alloc.rs`, `alloc/transitions.rs` (à confirmer)**

`fill.rs` documente et évite explicitement le constexpr : quand `count` et la
taille d'élément sont constants, il émet `i64 N` directement
(`fill.rs:90-108`), sinon il tombe sur `count * size_of()`. Le commentaire
(`fill.rs:71-79`) explique que `size_of()` renvoie un `ptrtoint sizeof`
constexpr qui « pollue l'IR à chaque niveau sous -O1 ». Les autres sites
consommant `size_of()` (calcul de taille de malloc dans `array/alloc.rs`, taille
du `memcpy` Share/Own dans `transitions.rs:108,164`) n'ont **pas
nécessairement** le même court-circuit const.

- **Problème.** Un `own<T>` / `T[N]` à taille compile-time constante peut passer
  un `mul (ptrtoint sizeof …), N` à `malloc`/`memcpy` au lieu d'un `i64` littéral,
  gonflant l'IR `-O0`. `instcombine` (présent dans le spec `-O0`) le plie, donc
  l'impact runtime est nul après passes ; le coût est en taille d'IR + temps de
  passe.
- **Pourquoi.** Cohérence : le court-circuit const de `fill.rs` mérite d'être
  factorisé et appliqué partout où une taille compile-time est calculée.
- **Correction.** Extraire l'helper `static_size_bytes`-based (déjà dans
  `array/alloc.rs`) et l'appeler aux sites de malloc/memcpy pour émettre un
  littéral quand la taille est statique. **(à confirmer)** que ces sites ne le
  font pas déjà.
- **Réf.** `fill.rs:71-108` (le patron correct) ; `array/alloc.rs:404` (table
  `static_size_bytes`), `transitions.rs:100-165`.

### [S4] — Match sur bornes/valeurs constantes : repli délégué au builder (OK)
**`expr/match_expr.rs:305-378`**

`match_int_eq` / `match_int_range` / `match_const_eq` lowerisent la borne via
`lower_int`/`lower_expr` → `const_int`, puis `int_compare(scrutinee, const)`.
Quand le scrutinee est lui aussi constant, le builder replie le compare ; quand
il est runtime (le cas normal), le compare est nécessaire.

- **Constat.** Pas de gap : la forme est déjà minimale. Noté pour écarter un
  faux positif.
- **Réf.** `match_expr.rs:301-398`.

### [S4] — Arith : repli assuré par sema + builder, pas de folding codegen requis
**`ops/arith.rs:46-87`**

`arith` lowerise les deux opérandes puis appelle `build_int_op`/`build_float_op` ;
aucun repli manuel. C'est **correct** : sema `const_fold` a déjà plié les
constantes, et le builder plie tout résidu. Le cache CSE per-bloc
(`lookup_int_arith_cache`, `:73`) couvre les recomputations répétées de
sous-expressions non constantes (ex. `(row-1)*50` du voisinage Game-of-Life).
La strength-reduction diviseur-constant (`const_div.rs`) couvre le `/`/`%` par
constante à `-O0`.

- **Constat.** Aucun gap ; défense en profondeur adéquate. Noté pour complétude.
- **Réf.** `arith.rs:38-87`, `const_div.rs:35-101`.

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Note |
|---|---|---|---|---|---|
| 1 | S3 (M, taille IR) | `array/alloc.rs`, `transitions.rs:108,164` | constexpr `sizeof` possiblement émis hors fill | factoriser le court-circuit const de `fill.rs` | à confirmer par site |
| 2 | S4 (—) | `match_expr.rs:305-378` | compare borne/valeur | rien (builder plie) | pas de gap |
| 3 | S4 (—) | `arith.rs:46-87` | arith non repliée en codegen | rien (sema + builder plient) | pas de gap |

**Verdict.** Le const-fold à l'émission est **bien couvert** par la triade sema
`const_fold` + repli à la volée du builder inkwell + feuilles émises en
constantes ; il n'y a quasiment rien de constant-foldable émis dynamiquement. Le
seul résidu réel est le constexpr `sizeof` hors du chemin de remplissage
([S3]), un problème de **taille d'IR / temps de passe** (l'`instcombine` du
spec `-O0` le plie, impact runtime nul), à régler par factorisation du patron
déjà correct de `fill.rs`. Fiche à faible enjeu — utile surtout comme
confirmation que ce vecteur est fermé.
