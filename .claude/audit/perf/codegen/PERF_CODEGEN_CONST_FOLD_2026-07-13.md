# Perf codegen — Repli constant à l'émission (const-fold)

**Date:** 2026-07-13
**Lens:** perf — ce qui reste constant-foldable à l'émission mais est émis
dynamiquement (littéraux, tailles `sizeof`, offsets/GEP constants)

Audit lecture seule. Périmètre : `expr/leaves/literals.rs` (feuilles scalaires),
`ops/arith.rs` + `ops/const_div.rs` (arith), `aggregates/array/{fill,alloc}.rs`
et `alloc/transitions.rs` (tailles), `mem/index/gep.rs` + `mem/field.rs` (GEP).
Contexte pipeline : le spec sous `-O2` est
`always-inline,mem2reg,sroa,early-cse,simplifycfg` (`config.rs:192`) — **pas de
passe de const-fold dédiée** au-delà de ce `simplifycfg`/`early-cse` et de
l'`instcombine` implicite du builder.

---

## Résumé

Le repli constant est couvert par **trois lignes de défense**, ce qui rend les
manques à l'émission étroits :

1. **Sema `const_fold` (HIR)** replie l'arithmétique constante *avant* codegen —
   `2 + 3` n'arrive jamais comme un `add` (catalogue d'optimisations HIR).
2. **Le builder inkwell/LLVM** replie tout instruction à opérandes constantes à
   la volée : `build_int_add(const, const)` renvoie une constante repliée. Donc
   même un `add i32 2, 3` résiduel ne devient pas une instruction.
3. **Les feuilles** émettent directement des constantes : `lower_int` (`:20`),
   `lower_float` (`:31`), `lower_bool` (`:45`), `lower_char` (`:53`),
   `lower_null` (`:64`) → `const_of_kind` / `const_float` / `const_int_of` /
   `const_null` ; les indices de GEP de champ sont des `const_int`, que LLVM
   plie dans l'offset.

Le seul canal résiduel est le **constexpr `sizeof`** (`st.size_of()` →
`ptrtoint (getelementptr … null)`). Il est neutralisé sur les deux chemins
chauds — remplissage (`array/fill.rs`) **et** allocation de tableau
(`array/alloc.rs`) — et ne survit plus qu'aux transitions `Share`/`Own`. La
fiche est donc de faible sévérité — le socle est sain.

---

## Findings

### [S3] — Constexpr `sizeof` émis sur les transitions `Share`/`Own`
**`alloc/transitions.rs:66-68, 95` et `:121, 164`**

Le court-circuit const est en place sur les deux chemins tableau. `fill.rs`
l'applique (`emit_memset_fill`, `:59` ; test const-pair `:87` ; extent littéral
`:99-100`) et `array/alloc.rs` aussi (`malloc_array_buffer`, `:159` : paire
const `:168`, `checked_mul` `:175`, `i64` littéral remis à l'allocateur
`:185-190` / `:196-200` ; même le repli dynamique évite `BasicType::size_of()`
en passant une taille d'élément littérale `:235`). La raison est documentée
`array/alloc.rs:217-222` et `array/layout.rs:29-38` : `size_of()` rend un
`ptrtoint getelementptr` **constant expression** qui survit dans l'IR sous
`-O1` et que le chemin bitcode refuse.

`alloc/transitions.rs` est le site qui ne l'applique **pas** : `emit_share_owned`
prend `st.size_of()` tel quel (`:66-68`) et le passe à `axle_shared_alloc` puis
au `memcpy` (`:95`) ; `emit_try_unwrap` fait de même (`:121`, `:164`).

- **Problème.** Un `own<T>` → `shared<T>` à taille compile-time connue passe un
  `ptrtoint sizeof` à `axle_shared_alloc`/`memcpy` au lieu d'un `i64` littéral,
  gonflant l'IR. `instcombine` le plie, donc l'impact runtime est nul après
  passes ; le coût est en taille d'IR + temps de passe.
- **Pourquoi.** Cohérence : le court-circuit const des deux chemins tableau
  mérite d'être appliqué partout où une taille compile-time est calculée.
- **Correction.** Réutiliser l'oracle `aggregates::array::layout::elem_size_bytes`
  (`array/layout.rs:39`) aux sites de `shared_alloc`/`memcpy` pour émettre un
  littéral quand la taille est statique.
- **Réf.** `array/fill.rs:87-100` et `array/alloc.rs:168-200` (le patron
  correct) ; `alloc/transitions.rs:66-68, 95, 121, 164` (le site ouvert).

### [S4] — Match sur bornes/valeurs constantes : repli délégué au builder (OK)
**`expr/match_expr.rs:315, 363, 411`**

`match_int_eq` / `match_int_range` / `match_const_eq` lowerisent la borne via
`lower_int`/`lower_expr` → `const_int`, puis `int_compare(scrutinee, const)`.
Quand le scrutinee est lui aussi constant, le builder replie le compare ; quand
il est runtime (le cas normal), le compare est nécessaire.

- **Constat.** Pas de gap : la forme est déjà minimale. Noté pour écarter un
  faux positif.
- **Réf.** `match_expr.rs:315-430`.

### [S4] — Arith : repli assuré par sema + builder, pas de folding codegen requis
**`ops/arith.rs:66, 170-196`**

`arith` lowerise les deux opérandes puis appelle `build_int_op`/`build_float_op` ;
aucun repli manuel. C'est **correct** : sema `const_fold` a déjà plié les
constantes, et le builder plie tout résidu. Le cache CSE per-bloc
(`lookup_int_arith_cache`, défini `:170`, consommé `:66` ; enregistrement
`:182`, clé `:196` ; explicitement sauté pour l'arith vectorielle `:136-139`)
couvre les recomputations répétées de sous-expressions non constantes (ex.
`(row-1)*50` du voisinage Game-of-Life). La strength-reduction diviseur-constant
(`const_int_div_strength_reduce`, `ops/const_div.rs:39`, shifts pour les
puissances de deux + magic-multiply via `ops/magic_div.rs`) couvre le `/`/`%`
par constante dès `-O0`.

- **Constat.** Aucun gap ; défense en profondeur adéquate. Noté pour complétude.
- **Réf.** `ops/arith.rs:66, 136-139, 170-196`, `ops/const_div.rs:39`.

---

## Synthèse priorisée

| # | Sévérité | Site | Constat | Correction | Note |
|---|---|---|---|---|---|
| 1 | S3 (M, taille IR) | `alloc/transitions.rs:66-68,95,121,164` | constexpr `sizeof` émis sur les transitions Share/Own | réutiliser `array::layout::elem_size_bytes` | — |
| 2 | S4 (—) | `match_expr.rs:315-430` | compare borne/valeur | rien (builder plie) | pas de gap |
| 3 | S4 (—) | `ops/arith.rs:66-196` | arith non repliée en codegen | rien (sema + builder plient) | pas de gap |

**Verdict.** Le const-fold à l'émission est **bien couvert** par la triade sema
`const_fold` + repli à la volée du builder inkwell + feuilles émises en
constantes ; il n'y a quasiment rien de constant-foldable émis dynamiquement. Le
seul résidu réel est le constexpr `sizeof` sur les transitions `Share`/`Own`
([S3]), un problème de **taille d'IR / temps de passe** (l'`instcombine` le
plie, impact runtime nul) : les deux chemins tableau ont déjà le court-circuit,
c'est le troisième site qui manque. Fiche à faible enjeu — utile surtout comme
confirmation que ce vecteur est fermé.
