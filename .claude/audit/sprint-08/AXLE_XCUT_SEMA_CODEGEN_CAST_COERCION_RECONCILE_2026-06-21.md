# Audit transversal — Réconciliation cast / coercion / widening (sema ↔ codegen)

**Thématique** : stamping des `CastKind` / coercions numériques / widening côté `axle_sema`
(`hir_builder::expr::coerce`, `assignability`, `hir_passes::return_widening`,
`hir_builder::expr::dispatch::calls::signature`) vs leur lecture côté
`axle_codegen` (`hir_codegen::expr::casts`, `hir_codegen::expr::numeric`,
`hir_codegen::ops::{arith,cmp,mod}`). Recherche d'une bascule signé/non-signé
décidée en codegen et d'un widening recalculé hors du champ stampé.

**Sévérité dominante** : S3 (dette structurelle / drift documentaire) — aucun
miscompile ni faille mémoire avérée sur le système de types actuel ; deux écarts
de cohérence sémantique latents (S2) à arbitrer.

**Risque de régression d'une correction** : MODÉRÉ. Les findings S1-absents et la
plupart des corrections proposées sont purement internes (fusion de helper,
mise à jour de doc, assert de robustesse). Le seul finding touchant un
comportement observable (#2, float→int implicite) est explicitement signalé
comme « décision produit », **non** à appliquer en aveugle sous la contrainte
iso-sémantique.

---

## Contexte — le modèle réellement en place

Deux familles de « décision de forme » coexistent, traitées différemment :

1. **Index / range / bounds** (`axle_hir::expr::signedness`) : `IndexSignedness`,
   `RangeSignedness`, `BoundsCheckPolicy` sont des **témoins stampés par sema**
   (`hir_analyses::index_signedness`, `bounds::check_index_access`) et **lus**
   tels quels par codegen (`mem/index/gep.rs:74`, `loops/range.rs:93`). C'est
   le modèle conforme CONV-001 : la bascule `zext`/`sext` vient d'un champ.

2. **Cast explicite + coercion numérique d'opérande** : sema stampe le
   `CastKind` (cast explicite `x as T`, widening implicite d'argument/retour)
   **et** le type unifié d'un binaire (`unified_ty`), mais **délègue le choix de
   l'instruction de largeur par opérande à codegen**. `coerce_numeric` /
   `coerce_to_int` (`expr/numeric.rs`) et `match_int_width` (`expr/casts.rs`)
   re-dérivent `sext` vs `zext` vs `trunc` à partir de la **largeur LLVM
   runtime** de la valeur, pas d'un champ HIR.

Fait protecteur déterminant : **Axle n'a aucun entier scalaire non signé**
(`axle_hir::ty::mod.rs:130` — « Axle has no unsigned scalar »). Les scalaires
sont `I8..I64` (signés), plus `Bool` (i1) et `Char` (i32, codepoint toujours
≥ 0). `is_integer()` exclut `Char` et `Bool`. La règle codegen « `i1 → zext`,
sinon `sext` » est donc **totale et correcte** sur le système de types réel :
c'est ce qui sauve le modèle #2 d'être un bug. Mais c'est exactement la forme
que le contrat met en garde, dupliquée à deux endroits, et désynchronisée du
modèle #1.

---

## Finding 1 — `coerce_to_int` et `match_int_width` dupliquent la même règle largeur+signe (DRY / drift latent)

### Le fait

Deux fonctions encodent **mot pour mot** la même décision de réconciliation de
largeur entière avec la même bascule de signe.

`crates/axle_codegen/src/hir_codegen/expr/numeric.rs:69-92` :

```rust
fn coerce_to_int(...) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let BasicValueEnum::IntValue(i) = v else { return Ok(v); };
    let src_w = i.get_type().get_bit_width();
    let dst_w = i_target.get_bit_width();
    if src_w == dst_w { Ok(i.into()) }
    else if src_w > dst_w { Ok(b.build_int_truncate(i, i_target, labels::LL_TRUNC)?.into()) }
    else if src_w == 1   { Ok(b.build_int_z_extend(i, i_target, labels::LL_ZEXT)?.into()) }
    else                 { Ok(b.build_int_s_extend(i, i_target, labels::LL_SEXT)?.into()) }
}
```

`crates/axle_codegen/src/hir_codegen/expr/casts.rs:68-88` :

```rust
pub(in crate::hir_codegen) fn match_int_width(...) -> Result<IntValue<'ctx>, CodegenError> {
    let got = iv.get_type().get_bit_width();
    let want = target.get_bit_width();
    if got == want { return Ok(iv); }
    if got < want {
        if got == 1 { Ok(b.build_int_z_extend(iv, target, labels::LL_ZEXT)?) }
        else        { Ok(b.build_int_s_extend(iv, target, labels::LL_SEXT)?) }
    } else { Ok(b.build_int_truncate(iv, target, labels::LL_TRUNC)?) }
}
```

Même invariant (« i1 zext, autres sext, plus large trunc »), deux
implémentations, deux jeux de labels LLVM. Un troisième site — `mem/index/gep.rs`
— exprime la **même** opération mais en lisant le champ stampé `idx_signedness`
plutôt que `got == 1` ; il diverge donc volontairement, ce qui rend la
duplication encore plus trompeuse (trois variantes pour une seule règle
conceptuelle « widen un entier vers une largeur cible »).

### Pourquoi c'est un risque

C'est précisément le canal de drift décrit par CONV-001/§2 : si l'invariant
« seul i1 se zext » évoluait (ajout d'un `u32` natif, traitement de `Char` comme
entier non signé widenable), il faudrait corriger **deux** fonctions au lieu
d'une, et l'oubli de l'une produirait un widening incorrect silencieux
(`zext` d'un négatif → grand positif) — un miscompile sans diagnostic, le coût
le plus élevé en compilateur. La duplication n'est pas un bug aujourd'hui, c'est
une **fragilité** posée sur l'unique hypothèse « pas d'unsigned scalaire ».

### Correction / durcissement proposé (iso-sémantique)

Faire de `coerce_to_int` l'unique implémentation et router `match_int_width`
dessus (ou l'inverse). Les deux sont des méthodes/fns de `ProgramCodegen` dans
le même crate ; `coerce_to_int` accepte un `BasicValueEnum` et `match_int_width`
un `IntValue` — un seul helper `widen_or_trunc_int(iv: IntValue, target: IntType)`
couvre les deux, les appelants existants l'enveloppant. Bit-à-bit identique :
mêmes branches, mêmes labels (choisir un seul jeu). Aucun changement d'IR émise.

**Sévérité : S3.**

---

## Finding 2 — `f64 → i32` interdit en `as` utilisateur mais inséré silencieusement comme widening implicite d'argument / retour (incohérence sémantique)

### Le fait

Le `as` de surface float→int est **rejeté** dans le code utilisateur avec un
diagnostic dédié (`coerce/type_ops.rs:93-100`) :

```rust
if matches!(kind, CastKind::FloatToInt) && !ctx.is_stdlib_module {
    ctx.err(crate::error::SemanticError::float_to_int_cast_forbidden(&from_p, &to_p, span));
    return ctx.make_error(span, to);
}
```

Mais l'assignabilité d'argument d'appel / de retour accepte **toute** paire
numérique↔numérique sans restriction de sens (`assignability/rules.rs:269`) :

```rust
_ => from.is_numeric() && to.is_numeric(),   // CallArgument, Return, …
```

… et `wrap_implicit_widening` (`dispatch/calls/signature.rs:157-158`) stampe
alors un `CastKind::FloatToInt` :

```rust
(F32 | F64, I8 | I16 | I32 | I64) => CastKind::FloatToInt,
```

Conséquence : `fn g(x: i32) {} ; g(3.9)` ou `fn h(): i32 { return 3.9; }` passe
sema, insère un `FloatToInt`, et codegen le lowe via le `fptosi.sat` saturant
(`casts.rs:132`). L'utilisateur obtient une **troncature float→int silencieuse**
là où l'écriture explicite `3.9 as i32` est refusée. La justification du refus
explicite (« la sémantique d'arrondi / out-of-range doit être nommée par
l'utilisateur ») est exactement violée par le chemin implicite.

Symétrique mineur : la même règle accepte aussi le **narrowing entier** implicite
(`i64 → i32` en argument) en stampant `IntTruncation` (`signature.rs:149-153`).
C'est documenté comme « politique sema préexistante », donc moins surprenant que
le float→int, mais relève de la même porte trop large.

### Pourquoi c'est un risque

Incohérence de contrat de langage : deux portes (surface `as` vs coercion
implicite) appliquent des politiques opposées à la même conversion lossy. Un
utilisateur ne peut pas raisonner sur « est-ce que ma valeur fractionnaire
survit » — elle survit ou est tronquée selon qu'elle traverse un `as` ou un
paramètre. Pas de faille mémoire (le `fptosi.sat` est total), mais perte de
donnée silencieuse contredisant une règle explicitement défendue ailleurs.

### Correction / durcissement proposé (iso-sémantique ? — NON, décision produit)

**Ne pas appliquer en aveugle sous la contrainte iso-sémantique** : refuser le
float→int implicite changerait le verdict sema (de « accepté » à « E-xxxx ») et
pourrait rougir un sample / test existant. Deux options à arbitrer :

1. Aligner sur la règle de surface : dans `numeric_assignable` (contexte non
   `VariableInit`), rejeter la paire `(float, int)` (et idéalement la garder
   acceptée seulement `is_stdlib_module`). Cohérent, mais c'est un durcissement
   de comportement → passer par `@tests` pour valider les samples.
2. Si le float→int implicite est volontaire, **documenter** l'asymétrie au même
   endroit que le refus explicite et retirer la prose « doit être nommée par
   l'utilisateur » qui se contredit.

À défaut d'arbitrage, livrer au minimum un sample `compile_pass`/`compile_fail`
figeant le comportement réel (aujourd'hui aucun ne couvre `g(3.9)`), pour qu'un
futur refactor ne flippe pas le verdict en silence.

**Sévérité : S2** (incohérence de spec langage, perte de donnée silencieuse,
pas de crash).

---

## Finding 3 — Doc obsolète de `match_int_width` : prétend des appelants qui n'existent plus (CONV-031 / CONV-035)

### Le fait

`crates/axle_codegen/src/hir_codegen/expr/casts.rs:60-67` :

```rust
/// … Used by every codegen site that needs to reconcile a HIR-side int
/// value against a slot it does not control (return slot, call-arg slot, …) —
/// sema covers the regular call path via `wrap_implicit_widening`,
/// the fuzz harness uncovered every other dispatch flow.
```

Or `match_int_width` n'a plus que **deux appelants**, tous deux dans `casts.rs`
(grep : `casts.rs:34` pour `EnumToInt`, `casts.rs:56` pour `sext`/IntWidening).
Aucun « return slot » ni « call-arg slot » ne l'appelle — ces chemins passent
désormais par le `Cast` stampé en sema (`return_widening`,
`wrap_implicit_widening`) puis par le lowering de cast, pas par un backstop
codegen. La phrase « the fuzz harness uncovered every other dispatch flow »
narre en plus l'historique d'évolution du code, ce que CONV-031 bannit.

### Pourquoi c'est un risque

Une doc qui ment est pire qu'absente (CONV-035) : elle suggère à un lecteur que
des largeurs sont encore réconciliées tardivement « hors HIR » à plusieurs
points, masquant le fait que le modèle a convergé vers « le `Cast` stampé porte
la décision ». Elle freine précisément la consolidation visée par cet axe.

### Correction / durcissement proposé (iso-sémantique)

Réécrire le `//!`/doc en état présent intemporel : décrire la fonction comme
« réconcilie la largeur du tag d'enum et de l'opérande de `IntWidening` vers la
largeur cible (`zext` pour i1, `sext` sinon, `trunc` si plus large) », sans
référence aux appelants disparus ni au fuzz. Si le Finding 1 fusionne les deux
helpers, ce point disparaît mécaniquement.

**Sévérité : S3.**

---

## Finding 4 — Commentaire de clôture trompeur dans `numeric.rs` : « la promotion est lue, pas re-dérivée », alors que l'**opération** de widening EST re-dérivée

### Le fait

`crates/axle_codegen/src/hir_codegen/expr/numeric.rs:115-117` :

```rust
// Numeric promotion is decided in sema: the promoted type is stamped
// on `HirArithBinary::unified_ty` / `HirCmpBinary::unified_ty` at
// lowering time, and codegen reads that field directly.
```

C'est vrai du **type** cible (`unified_ty` est bien lu en `arith.rs:47-48` et
`cmp.rs:62-63`). Mais sema ne wrappe **pas** les opérandes dans des `Cast` : un
`i8 + i64` laisse le LHS typé `I8` dans le HIR (`binary/arith.rs` ne réécrit pas
les enfants), et c'est `coerce_numeric` → `coerce_to_int` qui **choisit
l'instruction** `sext`/`zext`/`trunc` runtime. La bascule de signe (i1→zext)
est donc une décision prise en codegen, à partir de la largeur LLVM, pas d'un
champ. Le commentaire laisse croire que tout est stampé alors que seul le type
join l'est.

### Pourquoi c'est un risque

Le commentaire désamorce la vigilance d'un relecteur qui chercherait justement
la décision de signe re-dérivée que cet audit traque. Sur le système de types
actuel le résultat est correct (cf. contexte), mais la prose surévalue la
conformité CONV-001 du site et masque le couplage à l'hypothèse « pas
d'unsigned ».

### Correction / durcissement proposé (iso-sémantique)

Préciser le commentaire : le **type unifié** est stampé et lu ; le **choix de
l'instruction de largeur par opérande** reste fait ici, total parce qu'Axle n'a
que des scalaires signés + `i1` (seul cas `zext`). Cela documente l'invariant
porteur (et signale au prochain qui ajouterait un type non signé qu'il doit
toucher ce site). Aucun changement de code.

Optionnel (plus ambitieux, hors iso-sémantique strict) : stamper un témoin
`OperandWidening` par enfant de binaire comme pour l'index, pour aligner le
modèle #2 sur le modèle #1. À ne pas faire sous la contrainte actuelle, mais à
noter dans `remaining.md`.

**Sévérité : S4.**

---

## Finding 5 — Asymétrie de robustesse entre le lowering `IntWidening` et `IntTruncation`

### Le fait

Dans `casts.rs:22-28`, `IntWidening` route vers `sext` → `match_int_width`, qui
gère **les trois cas** (identité, extension, troncature) défensivement. En
revanche `IntTruncation` route vers `trunc` (`casts.rs:91-106`) qui appelle
`build_int_truncate` **inconditionnellement** :

```rust
CastKind::IntWidening   => sext(cg, v, target_ty),   // → match_int_width (robuste)
CastKind::IntTruncation => trunc(cg, v, target_ty),  // → build_int_truncate brut
```

`build_int_truncate` exige strictement `src_w > dst_w` ; sur une paire d'égale
largeur ou inversée (régression de classification sema), inkwell/LLVM lèverait
une erreur cryptique plutôt qu'un diagnostic propre.

### Pourquoi c'est un risque

Latent uniquement : aujourd'hui sema ne produit `IntTruncation` que sur des
paires correctement ordonnées (`classify_cast` lignes 232-234,
`wrap_implicit_widening` ligne 149-153 via `int_bit_width` comparée). Donc pas
de bug actuel. Mais l'asymétrie fait que `IntWidening` survit à une régression
sema (il retombe en identité/trunc), tandis que `IntTruncation` casse en LLVM
brut. Le `Reinterpret` voisin, lui, a un `debug_assert_eq!` de largeur
(`casts.rs:212`) — la garde existe pour ce cousin mais pas pour la troncature.

### Correction / durcissement proposé (iso-sémantique)

Router `IntTruncation` aussi via `match_int_width` (qui sur `got > want` fait
exactement `build_int_truncate` — IR identique), ou à défaut ajouter un
`debug_assert!(got > want, …)` symétrique de celui de `reinterpret`. IR de
production inchangée ; seule la voie d'échec d'une régression devient un
diagnostic au lieu d'un crash LLVM. Si Finding 1 unifie les helpers, le point
est résorbé.

**Sévérité : S3.**

---

## Ce qui est SAIN (à ne pas « corriger »)

Calibrage pour éviter une correction destructrice :

- **`classify_cast` (coerce/type_ops.rs:221-278)** est exhaustif et correct : il
  retourne `None` (→ diagnostic `invalid_cast`) pour tout ce qui n'est pas une
  paire supportée, jamais un bitcast silencieux. La couverture int/float est
  complète et l'exclusion de `Char`/`Bool` (non `is_integer`) est cohérente —
  `char as i32` est rejeté côté surface, pas de chemin de widening de codepoint
  signé erroné. Ne pas « ajouter Char » sans spec.
- **Le gate raw-`ptr` (type_ops.rs:106-112) et la décantation `array → ptr`
  seulement** (lignes 261, `is_reinterpretable_ptr` excluant les arrays) sont des
  gardes mémoire correctes, testées (`dynamic_array_casts_only_to_ptr`,
  `static_array_does_not_decay_to_ptr`). Aucune faille d'aliasing/OOB introduite
  par le cast ici.
- **`fptosi` saturant (casts.rs:132-161)** : conversion totale (clamp + NaN→0),
  pas de poison, `unwrap_or_else` (pas de `.unwrap()`), largeur float inconnue →
  `internal_err` propagé, pas de panic. Conforme CONV-021/023. RAS.
- **`Downcast` refusé (casts.rs:45)** et **`Reinterpret` cross-catégorie →
  `internal_err`** : échecs fort, pas de no-op silencieux. RAS.
- **`EnumToInt`** : extract tag + `match_int_width` ; tags discriminants ≥ 0,
  `sext` correct. RAS.
- **Bascule signée des comparaisons (cmp.rs:89-96, SLT/SLE/SGT/SGE)** : correcte
  car tous les scalaires Axle sont signés ; `Char` (codepoints ≤ 0x10FFFF, bit de
  signe jamais posé) donne le même résultat en signé qu'en non signé. Pas de bug.
- **Le modèle index/range/bounds** (`signedness.rs` + lectures en
  `gep.rs`/`range.rs`) est la référence conforme CONV-001 ; les `Default`
  conservateurs (`Signed`/`Checked`/`MixedSigned`) sont verrouillés par test
  (`signedness.rs:59-79`). Exemplaire, à imiter (cf. Finding 4 optionnel).
- **`reconcile_bitop_widths` / `match_shift_width` (ops/mod.rs)** : `sext` pour
  and/or/xor (préserve tout bit représentable au widening), `zext` pour le
  compte de shift (toujours ≥ 0) — choix corrects et bien justifiés en doc. RAS.

---

## Lacunes de tests constatées (CONV-032/033)

- **Aucun sample/test** ne couvre le float→int implicite d'argument/retour
  (`g(3.9)` / `return 3.9` vers `i32`) — le comportement réel (Finding 2) n'est
  figé nulle part. À ajouter quel que soit l'arbitrage.
- **`match_int_width`** : pas de test unitaire direct du cas `got > want`
  (troncature) ni de l'identité `got == want` ; seuls les chemins `IntWidening`
  i32→i64 (sext) et `FloatTruncation` sont couverts dans `casts.rs` tests.
  Ajouter `i64 → i32` via `IntTruncation` (croise Finding 5) et un i1→i64 (zext)
  qui vérifie l'extension zéro.
- **`coerce_to_int`** : aucun test unitaire de la branche `src_w == 1` (zext de
  bool) ni de la branche trunc ; seul `float_bits` est testé dans `numeric.rs`.
  Un test ciblant la bascule i1→zext verrouillerait l'invariant porteur.
- **`wrap_implicit_widening`** : couvert indirectement, mais pas de test unitaire
  dédié sur la sélection `IntTruncation` (narrowing argument) ni `IntToFloat`.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque de régression de la correction |
|---|---------|---------------|----------|----------------------------------------|
| 2 | float→int implicite (arg/retour) vs `as` interdit — perte de donnée silencieuse | `assignability/rules.rs:269` + `dispatch/calls/signature.rs:157` + `coerce/type_ops.rs:93` | **S2** | ÉLEVÉ — change le verdict sema ; arbitrage produit + samples requis, NE PAS appliquer en aveugle |
| 1 | `coerce_to_int` et `match_int_width` dupliquent la règle largeur+signe | `expr/numeric.rs:69-92` + `expr/casts.rs:68-88` | S3 | Faible — fusion interne, IR identique |
| 5 | `IntTruncation` non défensif vs `IntWidening` robuste | `expr/casts.rs:22-28,91-106` | S3 | Faible — IR inchangée, garde de régression seulement |
| 3 | doc obsolète de `match_int_width` (appelants disparus, narration fuzz) | `expr/casts.rs:60-67` | S3 | Nul — commentaire |
| 4 | commentaire « promotion lue, pas re-dérivée » masque la re-dérivation de l'op de widening | `expr/numeric.rs:115-117` | S4 | Nul — commentaire |
| — | lacunes de tests (float→int implicite, i1→zext, trunc) | cf. section dédiée | S3 | Nul — ajouts de tests |

**Conclusion** : aucun S1 (sûreté mémoire / crash) sur cet axe — le `fptosi`
saturant, les gardes raw-ptr/array et l'absence d'unsigned scalaire ferment les
trous mémoire. Le cœur du finding réclamé par l'axe (« bascule signé/non-signé
décidée en codegen, widening recalculé ») **existe** mais est bénin sur le
système de types actuel (Findings 1 & 4) : c'est de la dette structurelle
adossée à un invariant non explicité, pas un miscompile. Le seul écart de
comportement réel est l'incohérence float→int implicite (Finding 2), à arbitrer
hors contrainte iso-sémantique.
