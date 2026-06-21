# Audit sprint-08 — `axle_sema::hir_builder::expr::binary`

**Périmètre** : `crates/axle_sema/src/hir_builder/expr/binary/` — `arith.rs`,
`bit.rs`, `cmp.rs`, `logic.rs`, `range.rs`, `mod.rs`.
**Thématique** : opérateurs binaires, typage du résultat, promotion numérique,
court-circuit logique, coercion implicite.
**Sévérité dominante** : **S2** (un cas de drift type-résultat sema↔codegen latent ;
plusieurs cascades de diagnostics et lacunes de garde).
**Risque de régression d'une correction** : **faible**. Toutes les corrections
proposées sont iso-sémantiques (filtrage de cascades, alignement du champ stampé,
tests). Aucune ne change le binaire produit pour un programme valide.

Le module est globalement **sain** : la promotion vit dans un seul endroit
(`assignability::promote_numeric`), elle est stampée sur `unified_ty` et lue telle
quelle par codegen (`ops/cmp.rs`, `ops/arith.rs`) — le contrat CONV-001 est
respecté pour arith et cmp. Le constant-folding d'overflow littéral, la garde
`INT_MIN / -1`, le zéro-littéral div/mod, et la garde de décalage hors-largeur
sont tous présents et corrects. Les findings ci-dessous sont des angles morts, pas
un effondrement de l'architecture.

---

## Finding 1 — `bit::check` stampe `ty = lhs.ty` alors que codegen produit la largeur la PLUS LARGE (drift type-résultat)

### Le fait

`bit.rs:41` fixe le type-résultat du nœud `BitBinary` à la largeur du **LHS** :

```rust
// bit.rs:41-50
let ty = lhs.ty.clone();
ctx.make_expr(
    span,
    ty,
    HirExprKind::BitBinary(HirBitBinary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }),
);
```

Or le codegen, pour `&` / `|` / `^`, **élargit l'opérande étroit vers le plus
large** (`reconcile_bitop_widths`, `ops/mod.rs:91-114`) :

```rust
// ops/mod.rs:107-113
if lhs_bits < rhs_bits {
    let l_ext = b.build_int_s_extend(l, r.get_type(), labels::LL_BITOP_LHS_SEXT)?;
    Ok((l_ext, r))          // résultat = largeur RHS
}
```

Donc pour `i8_val & i64_val`, sema stampe `expr.ty = I8` mais codegen produit une
valeur **`i64`**. Le `BitBinary` n'a pas de champ `unified_ty` (contrairement à
`ArithBinary`/`CmpBinary`) : codegen re-dérive la largeur à partir des shapes LLVM
réelles (`l.get_type().get_bit_width()`), ce qui contredit CONV-001 — la décision de
largeur est prise dans codegen et diverge du champ que sema a posé.

### Pourquoi c'est un risque ou un bug

Tant que le résultat est immédiatement re-coercé par le contexte consommateur (un
store dans un slot dont le type HIR est connu, un argument d'appel), le `coerce_numeric`
en aval rattrape la largeur, donc l'observable reste correct **aujourd'hui**. Mais
c'est un canal de drift exactement du type que CONV-001 interdit : un consommateur
futur qui lit `expr.ty` (i8) et fait confiance à la largeur (ex. une métadonnée de
range LLVM, un `into_int_value()` supposant 8 bits) recevra un `i64` — IR invalide ou
valeur mal tronquée, **sans diagnostic**. La règle d'élargissement (« le plus large
gagne ») et le type stampé (« lhs gagne ») sont deux vérités contradictoires.

### Correction / durcissement proposé (iso-sémantique)

Aligner les deux. La voie la plus propre, calquée sur `ArithBinary` :

1. Faire promouvoir le type-résultat par `promote_numeric(&lhs.ty, &rhs.ty)` (qui
   pour deux entiers retourne le plus large — exactement ce que codegen fait), avec
   repli `lhs.ty` sur l'arbre déjà-erroné, et stamper ce type sur le nœud :
   ```rust
   let ty = promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
   ```
2. Idéalement, ajouter un champ `unified_ty` sur `HirBitBinary` lu par `ops::bit`,
   pour que codegen coerce explicitement les deux opérandes vers ce type (comme
   `ops::arith`) au lieu de re-dériver via `reconcile_bitop_widths`/`match_shift_width`.

L'étape 1 seule est iso-sémantique et déjà bénéfique (le `expr.ty` cesse de mentir) ;
l'étape 2 ferme complètement le canal de drift. Pour les décalages, le type-résultat
**doit** rester `lhs.ty` (le `>>`/`<<` ne promeut pas selon le compteur) — donc ne
promouvoir QUE pour `And|Or|Xor`, garder `lhs.ty` pour `Shl|Shr`.

### Sévérité

**S2** (drift sema↔codegen latent, masqué par la re-coercion aval ; aucun crash
observable connu mais viole CONV-001).

---

## Finding 2 — `logic::check` ne neutralise pas les opérandes déjà-erronés → cascade de diagnostics

### Le fait

`arith.rs`, `bit.rs` et `cmp.rs` acceptent tous explicitement `Unit | Error` comme
« déjà diagnostiqué, ne pas re-tirer » (`arith.rs:155` `is_numeric_or_deferred`,
`bit.rs:54` `is_integer_or_deferred`). `logic.rs` est le **seul** à ne pas le faire :

```rust
// logic.rs:20-27
if !matches!(lhs.ty, HirType::Bool) {
    let found = ctx.pretty_type(&lhs.ty);
    ctx.err(SemanticError::logic_non_bool("left", &found, lhs.span));
}
if !matches!(rhs.ty, HirType::Bool) {
    let found = ctx.pretty_type(&rhs.ty);
    ctx.err(SemanticError::logic_non_bool("right", &found, rhs.span));
}
```

Quand un sous-arbre a déjà échoué et porte `HirType::Error` (produit par
`ctx.make_error(span, HirType::Error)`), `!matches!(lhs.ty, HirType::Bool)` est vrai,
donc `logic_non_bool` est **re-émis**. `ctx.err` ne dédoublonne pas (`lower_ctx.rs:236`
`self.errors.push(e)`). L'utilisateur reçoit alors deux erreurs pour une seule faute :
celle du sous-arbre, puis un `logic_non_bool` parasite sur `<error>`.

### Pourquoi c'est un risque ou un bug

Une cascade de diagnostics dégrade la qualité du retour (la règle des cinq
non-négociables : un message par faute). `pretty_type(&HirType::Error)` rend très
probablement `<error>` / `error`, ce qui produit un message du genre « left operand
of `&&` must be bool, found error » — du bruit pur qui noie la vraie erreur. Le reste
du module a déjà adopté la discipline « deferred » ; `logic` est une omission, pas un
choix.

### Correction / durcissement proposé (iso-sémantique)

Court-circuiter sur les types déjà-erronés, exactement comme les voisins :

```rust
fn is_bool_or_deferred(ty: &HirType) -> bool {
    matches!(ty, HirType::Bool | HirType::Unit | HirType::Error)
}
...
if !is_bool_or_deferred(&lhs.ty) {
    ctx.err(SemanticError::logic_non_bool("left", &ctx.pretty_type(&lhs.ty), lhs.span));
}
if !is_bool_or_deferred(&rhs.ty) {
    ctx.err(SemanticError::logic_non_bool("right", &ctx.pretty_type(&rhs.ty), rhs.span));
}
```

Iso-sémantique : un programme valide a des opérandes `Bool` (inchangé) ; un programme
invalide reçoit un diagnostic en moins (le parasite), jamais un en plus.

### Sévérité

**S3** (qualité de diagnostic / dette de cohérence ; pas de miscompile).

---

## Finding 3 — `range::check` n'a pas la garde « deferred » et peut tirer en cascade

### Le fait

`range.rs:22-29` teste `is_numeric()` brut sur chaque borne, sans accepter
`Unit | Error` :

```rust
// range.rs:22-29
if !lo.ty.is_numeric() {
    ctx.err(SemanticError::range_bound_not_numeric_lo(&found, lo.span));
}
if !hi.ty.is_numeric() {
    ctx.err(SemanticError::range_bound_not_numeric_hi(&found, hi.span));
}
```

`HirType::Error` n'est pas numérique → si une borne provient d'un sous-arbre déjà
erroné, `range_bound_not_numeric_*` est tiré en doublon de l'erreur d'origine. Même
schéma exact que le Finding 2.

### Pourquoi c'est un risque ou un bug

Même cause (cascade), même nuisance. De plus, le test de mismatch de bornes
`lo.ty != hi.ty` (range.rs:30) est gardé par `lo.ty.is_numeric() && hi.ty.is_numeric()`,
donc il ne re-tire pas sur Error — mais les deux tests `not_numeric` au-dessus, eux,
le font.

### Correction / durcissement proposé (iso-sémantique)

Introduire le même prédicat « deferred » :

```rust
fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
}
```

et l'utiliser pour les deux gardes `not_numeric`. Le type-résultat reste
`Range(lo.ty)` (sur Error, ce sera `Range(Error)`, déjà poison — acceptable).

### Sévérité

**S3** (cascade de diagnostics ; cohérence avec arith/bit/cmp).

---

## Finding 4 — Coercion implicite : `cmp::equality` accepte toute paire numérique↔numérique et stampe `unified_ty` sur la base de `lhs.ty` en repli

### Le fait

`cmp.rs:51-68` — pour l'égalité, la compatibilité passe par
`is_assignable_in(..., AssignContext::MatchArm)`, et le contexte `MatchArm` accepte
**toute** paire `from.is_numeric() && to.is_numeric()` (`rules.rs:269`). Le type commun
est ensuite :

```rust
// cmp.rs:67-68
let unified_ty =
    crate::assignability::promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
```

Pour une paire numérique, `promote_numeric` réussit toujours et donne le plus large —
correct (`i32 == f64` ⇒ `F64`, les deux côtés convertis en `f64` par codegen, compare
flottant). **La coercion implicite est ici saine.** Le point de vigilance est le
**repli `lhs.ty`** : il ne se déclenche que pour les paires non-numériques (User,
Nullable, Bool, Char, pointeur). Dans ces cas codegen ne lit `unified_ty` que pour
les branches `String` et `User(enum)` (cmp.rs:35, :54), et route le reste vers
`cmp_pointers`. Donc le repli `lhs.ty` est **inerte** pour les cas non-numériques sauf
deux : si `lhs.ty` est `String` (chaîne == quelque chose d'assignable) ou un enum.

J'ai cherché une coercion implicite *erronée* (signedness, troncation silencieuse,
char↔int) : **je n'en ai pas trouvé**. Détail vérifié :

- `char == char` / `char < char` : `Char` mappe sur `i32` (codegen `types.rs:141`),
  `coerce_numeric(Char)` est un passthrough (Char n'est ni I8..I64 ni float,
  `numeric.rs:36` `_ => Ok(v)`), compare entier **signé** (`SLT`). Les scalaires
  Unicode sont toujours ≥ 0, donc signé ≡ non-signé : pas de bug observable.
- `bool == i32` / `char == i32` : rejetés (Bool/Char non `is_numeric`), pas de
  coercion silencieuse.
- L'élargissement entier en compare est `sext` (`numeric.rs:90`) sauf `i1`→zext
  (`numeric.rs:84`) — correct, les entiers Axle sont signés.

### Pourquoi c'est un risque (latent, pas un bug)

Le repli `unwrap_or_else(|| lhs.ty.clone())` est un **état illégal partiellement
représentable** : sur une paire non-numérique, `unified_ty` peut prendre une valeur
qui n'est ni String, ni enum, ni utilisée — un futur ajout de branche dans `ops::cmp`
qui lirait `unified_ty` sans savoir qu'il peut être asymétrique (lhs vs rhs) hériterait
d'un biais silencieux. Ce n'est pas un bug aujourd'hui ; c'est une fragilité du
modèle de données.

### Correction / durcissement proposé (iso-sémantique)

Aucun changement de comportement requis. Durcissement documentaire : préciser dans
le `//!` de `cmp.rs` (et/ou un commentaire sur la ligne du repli) que `unified_ty`
n'est **lu** par codegen que pour String et enum, et qu'il est délibérément
non-signifiant pour les autres paires non-numériques (le repli `lhs.ty` est arbitraire
et inerte). Cela évite qu'un futur lecteur prenne `unified_ty` pour une vérité
symétrique sur la paire entière des cas. Optionnellement, rendre l'intention
non-ambiguë en posant `HirType::Error` au lieu de `lhs.ty` sur les paires
non-numériques NON-String/NON-enum — mais cela risque de surprendre les deux branches
lectrices, donc à ne faire qu'avec un test ciblé. **Recommandation : documenter,
ne pas modifier.**

### Sévérité

**S4** (info / durcissement de modèle ; pas de défaut observable).

---

## Finding 5 — Le check d'overflow littéral arith ne couvre pas les types flottants ni l'overflow `Mul`/`Add` qui dépasse `i64`

### Le fait

`arith.rs:104-112` plie la constante et vérifie le débordement **uniquement** si
`signed_range_of(&ty)` est `Some` — c.-à-d. quand `ty` est un entier
(`limits.rs:12-20` retourne `None` pour F32/F64). C'est volontaire (un littéral float
sature, ne déborde pas). Mais `eval_const_arith` (arith.rs:134-143) calcule en `i64`
avec `checked_*` : si l'opération **elle-même** dépasse `i64` (ex. `i64::MAX * 2`),
`checked_mul` retourne `None`, donc **aucun** diagnostic n'est émis :

```rust
// arith.rs:104
if let Some(result) = eval_const_arith(op, *l, *r) {  // None si overflow i64 → skip
```

Le commentaire (arith.rs:9-21) annonce « Compile-time literal overflow IS rejected »,
mais un overflow au-delà de `i64` (sur un résultat typé `i64`) passe au travers et
**wrappe silencieusement** au runtime.

### Pourquoi c'est un risque ou un bug

Pour un résultat typé `i64`, `2 * i64::MAX` écrit dans une const `i64` devrait être
diagnostiqué (E0001) au même titre que `i8 100+100`. Aujourd'hui il ne l'est pas : le
`checked_mul` qui déborde `i64` est interprété comme « pas analysable » (cohérent avec
le commentaire interne d'`eval_const_arith`) et non comme « overflow ». Le contrat du
module (rejeter l'overflow littéral) n'est donc pas tenu pour la frontière `i64`. C'est
un trou de couverture, pas un crash.

### Correction / durcissement proposé (iso-sémantique pour les programmes valides)

Distinguer « divisor zéro » (déjà diagnostiqué ailleurs) de « overflow de l'opération »
dans `eval_const_arith`. Quand `ty == I64` et que `checked_*` retourne `None` pour une
raison d'overflow (pas de zéro-div), émettre `int_literal_out_of_range` avec la borne
`i64`. Concrètement : faire retourner à `eval_const_arith` un `enum {Ok(i64),
Overflow, NotFoldable}` au lieu d'`Option`, et router `Overflow` vers le diagnostic.
Iso-sémantique : un programme valide (pas d'overflow littéral) est inchangé ; seul un
littéral qui aurait wrappé reçoit désormais l'erreur attendue. **Attention** : à
n'appliquer qu'après vérification qu'aucun `compile_pass` ne s'appuie sur un wrap
littéral `i64` (improbable mais à confirmer côté `tests/samples/`).

### Sévérité

**S3** (trou de couverture d'un check existant ; le commentaire promet plus que le
code ne tient — CONV-035).

---

## Finding 6 — `arith.rs` duplique la détection de mismatch de shape SIMD déjà portée par `promote_numeric`

### Le fait

`arith.rs:47-71` re-teste manuellement l'égalité de shape vectorielle
(`la != lb || ea != eb || sa != sb`, plus le rejet scalaire↔vecteur), alors que
`promote_numeric` (`assignability/mod.rs:238-255`) porte **exactement** la même règle
(`la == lb && ea == eb && sa == sb` ⇒ Some, sinon None). La logique de compatibilité
de shape SIMD existe donc en deux endroits.

### Pourquoi c'est un risque ou un bug

Ce n'est pas une violation CONV-001 (les deux copies sont en sema, pas en codegen),
mais c'est de la **duplication** : un changement de la règle de broadcast/shape devra
toucher deux sites cohérents, sinon le diagnostic (arith.rs) et le type-résultat
(promote_numeric → `unwrap_or_else(lhs.ty)`) divergeront. Le repli `lhs.ty` quand
`promote_numeric` rend `None` sur shape SIMD incompatible (arith.rs:82) donne déjà un
`Vec` poison après diagnostic — acceptable, mais fragile si une seule des deux copies
évolue.

### Correction / durcissement proposé (iso-sémantique)

Dériver le diagnostic du résultat de `promote_numeric` plutôt que de re-tester :
appeler `promote_numeric(&lhs.ty, &rhs.ty)` une fois ; si `None` **et** que les deux
côtés sont (ou contiennent) un `Vec`, émettre `arithmetic_non_numeric`. Cela fait de
`promote_numeric` l'unique source de vérité sur « ces deux types arith sont-ils
compatibles ». Garder le test scalaire↔vecteur explicite si le message doit rester
spécifique. Réduction de surface, zéro changement d'observable.

### Sévérité

**S3** (duplication / SSOT de la règle de shape — CONV-005 esprit, ici intra-sema).

---

## Finding 7 — Doc de module `arith.rs` : narration prospective (`-fno-wrap-int` « not landed »)

### Le fait

`arith.rs:18-21` :

```rust
//! A future opt-in `-fno-wrap-int` flag would
//! emit `nsw` instead and let LLVM treat overflow as UB to unlock
//! more aggressive optimisations; not landed.
```

### Pourquoi c'est un risque ou un bug

CONV-031 bannit toute narration temporelle/prospective dans le code (« a future PR
will », « not landed »). Le `//!` doit décrire l'état présent comme définitif. Les
notes de travail vont dans `.claude/roadmap/remaining.md`, pas dans le module. Le
watchdog `check_no_temporal_marker.sh` pourrait ne pas attraper « not landed » /
« A future … flag would » selon ses motifs, mais `reviewer` le rejette.

### Correction / durcissement proposé (iso-sémantique)

Supprimer les lignes 18-21 (ou les réduire à l'état présent : « L'arithmétique
entière wrappe : codegen émet `add`/`sub`/`mul` sans `nsw`/`nuw`. »). Déplacer
l'idée du flag futur vers `remaining.md` si elle a de la valeur.

### Sévérité

**S4** (commentaire temporel/prospectif — CONV-031).

---

## Finding 8 — Lacunes de tests unitaires (CONV-032/033)

### Le fait

Les modules ont chacun un happy path, mais la couverture des **cas d'erreur** est
inégale :

- `bit.rs` : **aucun** test d'erreur. Manquent : `f64 & 1` (bitwise_non_integer),
  `1 << 64` / `1 << 32` sur i32 (shift_count_too_wide), `1 << -1` (compteur négatif).
- `logic.rs` : **aucun** cas non-bool (`1 && true` ⇒ logic_non_bool).
- `cmp.rs` : pas de cas `comparison_unordered` (`String < String`), pas de cas
  `equality_incompatible` (`Bool == i32`), pas de test `int_plus_float` côté compare
  (`i32 == f64` ⇒ unified_ty F64).
- `range.rs` : pas de cas `range_bound_not_numeric` (`"a"..10`), pas de cas
  `range_bounds_type_mismatch` (`0_i8 .. 10_i64`).
- `arith.rs` : a un bon socle (overflow E0001, widening), mais manque `division_by_zero`
  (`x / 0`), `division_overflow` (`i32::MIN / -1` littéral), et le rejet non-numérique
  (`"s" * 2`).

CONV-033 exige « happy path **et** au moins un cas d'erreur par unité ». Trois des cinq
modules (`bit`, `logic`, `range`) n'ont aucun cas d'erreur.

### Pourquoi c'est un risque ou un bug

Sans cas d'erreur, une régression de diagnostic (ex. le Finding 2 transformant une
faute en cascade, ou un check de shift supprimé par mégarde) passe les tests verts.
Ces gardes (shift hors-largeur, div par zéro littérale, INT_MIN/-1) sont précisément
des protections de sûreté/UB ; elles doivent avoir un test qui rougit si on les
retire.

### Correction / durcissement proposé (iso-sémantique)

Ajouter, par module, au moins un test `test_<unit>_<scenario>_emits_<code>` pour
chaque branche `ctx.err(...)`. Prioriser les gardes de sûreté :
`shift_count_too_wide`, `division_by_zero`, `division_overflow`. Réutiliser le helper
de test `literals::*` déjà présent.

### Sévérité

**S3** (dette de test sur des gardes de sûreté).

---

## Ce qui est SAIN (pour calibrer — ne pas « corriger »)

- **Contrat sema→codegen pour arith/cmp** : `unified_ty` est stampé en sema et lu
  tel quel par `ops::arith`/`ops::cmp` (CONV-001 respecté). Ne pas y toucher.
- **Gardes UB** : zéro-littéral div/mod (`is_literal_zero`, arith.rs:75), INT_MIN/-1
  littéral (arith.rs:97-103), compteur de décalage hors-largeur (bit.rs:31-40) — toutes
  présentes et correctes. Le runtime double ces gardes côté codegen (signed div guard,
  shift width reconcile) — défense en profondeur saine, pas une redondance à amputer.
- **Float div/mod** : `±0.0` capté par `OEQ`, `NaN` laissé passer (correct), saturation
  IEEE assumée — sain.
- **`promote_numeric`** : rang `F64>F32>I64>I32>I16>I8`, tie→`a` (lhs), SIMD shape-exact
  sans broadcast — cohérent et testé.
- **Aucun `unwrap`/`panic`/`unreachable` de production** dans le périmètre ; les
  `unwrap` ne sont que dans `#[cfg(test)]`. Aucun `Span::dummy()` de prod. Aucun
  `match &kind` hors dispatcher. Aucun `TypeId::new(0)`.
- **`coerce_numeric`** (codegen) : `i1`→zext, autres entiers→sext, int→float sitofp —
  signedness correcte pour des entiers signés. Pas de troncation silencieuse erronée.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | `BitBinary` stampe `lhs.ty` mais codegen produit la largeur la plus large (drift CONV-001 latent) | `bit.rs:41` ↔ `ops/mod.rs:91-114` | **S2** | Promouvoir `ty` via `promote_numeric` pour And/Or/Xor ; garder `lhs.ty` pour Shl/Shr ; idéalement champ `unified_ty` |
| 2 | `logic::check` ne neutralise pas `Unit\|Error` → cascade de diagnostics | `logic.rs:20-27` | **S3** | Ajouter `is_bool_or_deferred` (calque arith/bit) |
| 3 | `range::check` sans garde « deferred » → cascade | `range.rs:22-29` | **S3** | Ajouter `is_numeric_or_deferred` aux deux gardes |
| 4 | `cmp` : repli `unified_ty = lhs.ty` inerte mais ambigu sur paires non-num. | `cmp.rs:67-68` | **S4** | Documenter (lu seulement pour String/enum) ; ne pas modifier |
| 5 | Overflow littéral arith dépassant `i64` non diagnostiqué (contrat partiel) | `arith.rs:104` / `eval_const_arith:134` | **S3** | `enum {Ok/Overflow/NotFoldable}` → router Overflow vers E0001 |
| 6 | Détection shape SIMD dupliquée entre `arith.rs` et `promote_numeric` | `arith.rs:47-71` / `assignability/mod.rs:238-255` | **S3** | Dériver le diagnostic du `None` de `promote_numeric` |
| 7 | `//!` arith : narration prospective `-fno-wrap-int` « not landed » | `arith.rs:18-21` | **S4** | Supprimer / réduire à l'état présent (CONV-031) |
| 8 | Lacunes de tests : `bit`/`logic`/`range` sans cas d'erreur | tout le périmètre | **S3** | Un test par branche `ctx.err`, prioriser les gardes UB |

**Priorité d'exécution recommandée** : 1 (drift, à confirmer puis aligner) → 2 et 3
(cascades, fix trivial) → 8 (tests, verrouille les gardes) → 5 → 6 → 7 → 4 (doc).
