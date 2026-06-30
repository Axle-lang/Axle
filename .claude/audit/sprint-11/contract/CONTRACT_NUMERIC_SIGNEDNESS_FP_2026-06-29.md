# Contrat sema↔codegen — Signedness/FP/casts

**Date:** 2026-06-29

**Lens:** Contrat numérique signedness / fp-mode / casts. Sema fixe, pour
chaque op arithmétique/comparaison, la *signedness* ; pour chaque fonction,
le *fp-mode* ; pour chaque cast, le *kind* (trunc/zext/sext/fptosi/…).
Codegen doit **lire** ces faits, pas les **re-dériver** (CONV-001). L'audit
CODEGEN_OPS antérieur signalait une signedness scalaire `signed=true`
*codée en dur* (vs *stampée* pour les vecteurs) et un trou de largeur sur
`enum → int`. On vérifie et on généralise : existe-t-il un fait *stampé* de
signedness par-op pour les **scalaires** ? Réponse courte : **non**.

---

## Résumé

Le pipeline numérique d'Axle stampe **deux** des trois faits du contrat, et
en **code un en dur** :

1. **fp-mode — STAMPÉ et lu correctement.** Le `FpMode` de la fonction est
   lu sur `cg.state.bindings.current_fp_mode` et appliqué uniformément aux
   chemins scalaire ET vectoriel (`arith_float`, `arith_vector`,
   `scalar_cmp` float). C'est le modèle exemplaire du contrat : un fait né
   en sema, lu par codegen, jamais recalculé.
   (`ops/arith.rs:141,320` ; `ops/cmp.rs:113`).

2. **cast kind — STAMPÉ et lu correctement.** Le `CastKind` est classifié
   une seule fois en sema (`coerce/type_ops.rs::classify_cast` /
   `classify_user_cast`) et le lowerer codegen route dessus sans
   re-inspecter la forme (`expr/casts.rs:22-56`). Le `float→int` est même
   refusé en code utilisateur côté sema (E…, `type_ops.rs:133-140`).

3. **signedness scalaire — CODÉE EN DUR, jamais stampée.** Pour les
   scalaires entiers :
   - `div`/`mod` : `build_int_op(..., true)` en dur (`arith.rs:206`,
     `arith_int`) ⇒ toujours `sdiv`/`srem` ;
   - comparaisons d'ordre : `SLT/SLE/SGT/SGE` en dur (`cmp.rs:118-125`) ⇒
     toujours signées ;
   - extension de largeur : `sext` (sauf `i1` → `zext`) dérivée de la
     **largeur LLVM runtime**, pas d'un témoin stampé
     (`casts.rs:86-106 match_int_width`, `numeric.rs:80-89 coerce_to_int`) ;
   - `int→float` / `float→int` : `sitofp` / `fptosi.sat` *signés* en dur
     (`casts.rs:110-162`).

   **Asymétrie centrale :** les **vecteurs** portent un champ stampé
   `HirType::Vec { signed }` que codegen lit (`arith.rs:44,127,136,145`) ; le
   modèle d'**index** porte `HirIndex.idx_signedness` stampé par la passe
   `hir_analyses::index_signedness` (lu `dispatcher.rs:90` ; enum
   `IndexSignedness { KnownNonNeg, Signed }`, `signedness.rs:8-18`). Mais
   `HirArithBinary` / `HirCmpBinary` (`payloads.rs:53-75`) ne portent **que**
   `op/lhs/rhs/unified_ty`, aucun témoin de signedness par-op ; `HirLocal` /
   `HirParameter` (`program/binding.rs:35,107`) non plus. La signedness scalaire
   n'est donc « correcte » que parce que **Axle n'a aucun type entier non
   signé** (`docs/sema/transforms/arithmetic-folds.md:55,63` :
   « Axle has no unsigned integer types »).

**Verdict :** pas de miscompile présent (l'invariant « scalaires signés
uniquement » tient aujourd'hui), mais un **trou de contrat latent** (S2) :
le jour où un scalaire non signé (`u8`/`usize`/…) entre dans le système de
types, ~5 sites codés en dur produisent silencieusement un mauvais opcode
(`sdiv` au lieu de `udiv`, `SLT` au lieu de `ULT`, `sext` au lieu de
`zext`, `sitofp` au lieu de `uitofp`) **sans aucun garde-fou compile-time**
qui force à les revisiter — seuls ~5 commentaires en prose l'annoncent.

---

## Matrice de couverture

Légende source du fait : **STAMP** = champ HIR stampé par sema lu par
codegen · **TYPE** = déduit du `HirType` (donc implicitement de la
signedness du type) · **DUR** = codé en dur côté codegen.

| Op / cast kind | Signedness importe ? | Source du fait | Consommateur codegen | Verdict |
|---|---|---|---|---|
| scalaire `+ - *` (add/sub/mul) | non (2-complément) | n/a (`signed` ignoré) | `build_int_op` `signed=true` `arith.rs:206` | OK (sans objet) |
| scalaire `/ %` (sdiv/srem) | **oui** | **DUR** `true` `arith.rs:201-206` | `build_int_op` | trou latent (F1) |
| **vecteur** `/ %` | oui | **STAMP** `Vec.signed` `arith.rs:44,127` | `arith_vector`→`build_int_op` `arith.rs:136,145` | OK (stampé) |
| scalaire `< <= > >=` | **oui** | **DUR** `SLT/SLE/SGT/SGE` `cmp.rs:118-125` | `scalar_cmp` | trou latent (F2) |
| scalaire `== !=` | non | **DUR** `EQ/NE` `cmp.rs:119-120` | `scalar_cmp` | OK (sans objet) |
| float cmp (toutes) | n/a | predicat O*/UNE `cmp.rs:95-104` | `scalar_cmp` float | OK |
| coercion largeur entier (sext/zext/trunc) | **oui** (sext vs zext) | **DUR** « i1→zext sinon sext » via largeur LLVM `casts.rs:97-105` ; `numeric.rs:80-89` | `match_int_width` | trou latent (F3) |
| coercion vers float (sitofp) | **oui** (sitofp vs uitofp) | **DUR** signé `numeric.rs:57-59` ; `casts.rs:118` | `coerce_to_float`/`sitofp` | trou latent (F4) |
| Cast `IntWidening` | oui | **STAMP** `CastKind` `type_ops.rs:292-294` ; extension **DUR** sext | `casts.rs:23`→`match_int_width` | kind OK, extension DUR (F3) |
| Cast `IntTruncation` | non | **STAMP** `CastKind` `type_ops.rs:295` | `match_int_width`→`trunc` | OK |
| Cast `IntToFloat` | **oui** | **STAMP** kind ; conv **DUR** signée | `sitofp` `casts.rs:25,110-124` | kind OK, conv DUR (F4) |
| Cast `FloatToInt` | **oui** | **STAMP** kind ; conv **DUR** `fptosi.sat` signée | `fptosi` `casts.rs:26,133-162` | kind OK, conv DUR (F4) |
| Cast `FloatWidening`/`Truncation` | n/a | **STAMP** kind | `fpext`/`fptrunc` `casts.rs:27,28` | OK |
| Cast `Reinterpret` | n/a | **STAMP** kind | `bitcast`/`ptrtoint`/`inttoptr` `casts.rs:29,202-244` | OK |
| Cast `EnumToInt` | **oui** (largeur tag) | **STAMP** kind ; reconciliation **DUR** sext | `casts.rs:32-36`→`match_int_width` | trou largeur (F5) |
| Cast `Upcast`/`Downcast` | n/a | **STAMP** kind (`Downcast` refusé) | `casts.rs:39-45` | OK |
| Cast `NullableWrap`/`Unwrap` | n/a | **STAMP** kind | `nullable::*` `casts.rs:48-55` | OK |
| `unified_ty` (type promu) | n/a (porteur) | **STAMP** `HirArithBinary/CmpBinary.unified_ty` `payloads.rs:53-75`, `arith.rs:121` | `dispatcher.rs:39-40` | OK (exemplaire) |
| fp-mode (fast-math) | n/a | **CHAMP** `HirFunction.fp_mode` (`function.rs:215`) → `current_fp_mode` (`emit_body.rs:65`) | `fast_math::apply_*` `arith.rs:141,320` ; `cmp.rs:113` | OK (lu, cf. P2) |
| intrinsics libm (`sqrt`/`fabs`/…) | n/a | **STAMP** `IntrinsicLowering` `float_intrinsic.rs:18,25` | `float_intrinsic::lower` | OK (mais f64-only, F-cov) |

---

## Findings

### F1 — (S2) `div`/`mod` scalaire : signedness codée en dur, jamais stampée
`ops/arith.rs:195-207` `arith_int` appelle `build_int_op(&…, op, l, r, true)`
avec le littéral `true`. Le commentaire `arith.rs:204-205` est explicite :
« Axle scalars are always signed; only the unsigned vector lanes take the
`udiv`/`urem` path. » Il n'existe donc **aucun fait stampé** de signedness
pour les scalaires : c'est une constante codée dans le lowerer. Le seul
garde est l'invariant du système de types (pas de scalaire non signé). Tant
qu'il tient, le binaire est correct ; sinon, `x / y` sur un `u32`
émettrait `sdiv` (résultat faux pour `x ≥ 2^31`). Pas de watchdog ;
détectable seulement en lisant le commentaire.

### F2 — (S2) Comparaisons d'ordre scalaires : prédicats signés en dur
`ops/cmp.rs:117-136` `scalar_cmp` sélectionne `IntPredicate::{SLT,SLE,SGT,SGE}`
inconditionnellement pour les entiers. Contrairement à `arith`, **aucun
paramètre `signed` n'est même fileté** : la signedness est dupliquée
inline. Même dépendance à l'invariant que F1. Une comparaison `<` sur un
hypothétique non signé donnerait l'ordre signé (faux au-delà du bit de
signe). Note connexe : `scalar_cmp` n'a **aucun chemin vectoriel** — les
comparaisons SIMD ne passent pas par ici (couverture à vérifier ailleurs).

### F3 — (S2) Extension de largeur : sext/zext dérivés de la largeur LLVM, pas stampés
`expr/casts.rs:86-106` `match_int_width` et `expr/numeric.rs:80-89`
`coerce_to_int` choisissent l'extension à partir de la **largeur runtime
LLVM** (`got < want` → `i1`?`zext`:`sext`), pas d'un témoin stampé. Le
commentaire `numeric.rs:112-121` l'admet noir sur blanc : « The *per-operand
width instruction* (`sext`/`zext`/`trunc`/`sitofp`) is still chosen here
from the runtime LLVM width, since sema does not wrap binary operands in
`Cast` nodes. That choice is total only because Axle has solely signed
scalars plus `i1`. » C'est précisément la re-dérivation que CONV-001
interdit en esprit, tolérée seulement parce que totale aujourd'hui. Un
`u16 → u32` exigerait `zext` ; le code émettrait `sext` (corruption de
valeur pour le bit de poids fort). Point positif : `coerce_to_int` délègue à
`match_int_width` (`numeric.rs:88`) — un seul foyer pour la règle entière.

### F4 — (S2) `int↔float` : `sitofp` / `fptosi.sat` signés en dur
`expr/casts.rs:110-124` `sitofp` émet `build_signed_int_to_float` ;
`expr/numeric.rs:57-59` `coerce_to_float` idem ; `expr/casts.rs:133-162`
`fptosi` émet l'intrinsèque saturant **signé** `@llvm.fptosi.sat`. Le
`CastKind` (IntToFloat/FloatToInt) est stampé, mais la *signedness* de la
conversion est codée en dur. `uitofp` / `fptoui.sat` n'existent nulle part.
Même invariant que F1-F3.

### F5 — (S3) `enum → int` : reconciliation de largeur par sext, trou de largeur
`expr/casts.rs:32-36` `EnumToInt` déballe le tag (`iN` = largeur du backing
de l'enum, cf. `docs/codegen/types/type-mapping.md:77-78`) puis réconcilie
via `match_int_width` ⇒ **sext** si élargissement. Côté sema
`coerce/type_ops.rs:66-79` accepte **n'importe quelle** cible `I8..I64`
quel que soit le backing, sans vérifier que le discriminant tient. Deux
sous-cas :
- backing étroit → cible large : sext du tag. Comme les discriminants
  d'enum sont signés (backing `iN` signé, valeurs signées),
  **sext est cohérent** — pas un bug présent, mais la *largeur* d'origine
  n'est pas un fait stampé sur le cast (recalculée de la largeur LLVM du
  tag).
- backing large → cible étroite (`enum E : i64` → `i8`) : **trunc
  silencieux** des bits hauts du discriminant, sans diagnostic. C'est le
  « enum-as-int width gap » signalé par l'audit antérieur : sema laisse
  passer toute paire, codegen tronque/étend sans témoin. À confirmer si un
  sample `compile_pass` exerce un backing > cible.

### P1 — (positif) `unified_ty` est le fait stampé exemplaire de promotion
`hir_builder/expr/binary/arith.rs:68,121` calcule la promotion **une fois**
via `promote_numeric` et la stampe sur `HirArithBinary.unified_ty` ;
`dispatcher.rs:39-40` la relit (`expr.ty` pour arith — identique au type
promu, cf. `arith.rs:117-121` ; `b.unified_ty` pour cmp). `ops/cmp.rs:19-25`
documente explicitement « codegen reads it directly instead of re-running
the promotion rule ». Aucune re-dérivation de la règle de promotion en
codegen. C'est le contrat respecté à la lettre — et le gabarit qu'un
éventuel `ScalarSignedness` stampé devrait suivre.

### P2 — (positif) fp-mode stampé et lu, scalaire + vecteur
Le `FpMode` est lu sur `cg.state.bindings.current_fp_mode` et appliqué via
`fast_math::apply_to_float` (`arith.rs:320`),
`fast_math::apply_to_instruction` (`arith.rs:141` vecteur, `cmp.rs:113`
float-cmp). Uniformité scalaire/vecteur garantie par construction (un seul
champ source : `HirFunction.fp_mode`, `program/function.rs:215`, recopié
dans `current_fp_mode` à l'entrée du corps, `emit_body.rs:65`). La lecture
côté codegen est bien un **champ**, pas une re-dérivation — conforme
CONV-001. *Nuance (S4) :* `FpMode` (`Strict`/`Contract`[défaut]/`Fast`,
`function.rs:26-38`) n'est **pas encore stampé par une passe `hir_analyses`*
— toute fonction porte `Contract` par défaut, les annotations
`@fast`/`@strict`/`@nnan`/`@ninf` le piloteront côté parse dans un
follow-up (`function.rs:22-24`). Le *canal* de lecture est donc déjà
correct ; seule la *source* qui le peuple reste à brancher. À surveiller :
quand le pilotage arrivera, vérifier que `current_fp_mode` est bien rafraîchi
par fonction (il l'est, `emit_body.rs:65`) et que les chemins scalaire ET
vecteur continuent de l'appliquer (P2 actuel).

### P3 — (positif) `CastKind` stampé, lu sans re-inspection de forme
`expr/casts.rs:14-57` route uniquement sur `kind: CastKind` ; la
classification vit en sema (`type_ops.rs:284-341 classify_cast`,
`:219-234 classify_user_cast`). `match_int_width` (`casts.rs:64-65`) dégrade
même une mauvaise classification (`IntTruncation` sur paire de largeur
égale) en identité défensive plutôt qu'un crash du vérifieur LLVM — bonne
robustesse face au drift.

### F-cov — (S4) Intrinsics libm câblés `f64` uniquement
`ops/float_intrinsic.rs:54-58` exige `arg.into_float_value().get_type() ==
f64` et émet `@llvm.<op>.f64`. Conforme CONV-001 (lit `IntrinsicLowering`
stampé, n'inspecte pas le nom du symbole — `float_intrinsic.rs:12-13`), mais
un binding libm `f32` (`sqrtf`) tomberait en `internal_err`. Couverture, pas
correction — à noter si la stdlib expose des intrinsics `f32`.

---

## Canaux de drift

### D1 — (S4) Le paramètre `signed` de `build_int_op` est un leurre côté scalaire
`build_int_op(b, op, l, r, signed)` (`arith.rs:94-110`) est correctement
paramétré et alimenté par le champ stampé pour les **vecteurs**
(`arith.rs:136,145`), mais reçoit le littéral `true` côté **scalaire**
(`arith.rs:206`). La signature *suggère* que la signedness scalaire transite
par ce paramètre ; elle n'en fait rien. Un mainteneur futur pourrait croire
qu'alimenter ce paramètre suffit pour un type non signé — il manquerait F2
(cmp), F3 (extensions), F4 (conversions).

### D2 — (S3) Deux formes différentes pour « sélection d'opcode entier signé »
`arith` filète un paramètre `signed` (extensible) ; `cmp` code les prédicats
signés inline sans paramètre (`cmp.rs:118-125`). La connaissance « entier ⇒
signé » est donc dupliquée sous deux formes. Une généralisation future au
non-signé devrait toucher les deux indépendamment — risque de n'en corriger
qu'une.

### D3 — (S3) `int→float` / `float→float` réimplémentés en deux foyers
La logique de coercion de largeur **flottante** existe en double :
`numeric.rs:50-69 coerce_to_float` (sitofp/fpext/fptrunc) et
`casts.rs:110-196 sitofp/fpext/fptrunc`. La logique entière, elle, est
consolidée (les deux passent par `match_int_width`). Un correctif côté float
(p.ex. introduire `uitofp`) appliqué à un seul foyer divergerait
silencieusement de l'autre.

### D4 — (S2) L'invariant « signés uniquement » n'a ni témoin unique ni watchdog
L'hypothèse qui rend F1-F4 totales est répétée dans ~5 commentaires
(`arith.rs:17,204-205` ; `casts.rs:83-85` ; `numeric.rs:36,112-121`) mais
n'est matérialisée par **aucun** type ni gate mécanique. Si un scalaire non
signé est ajouté, rien ne casse à la compilation du compilateur : la
détection repose sur la lecture humaine de ces prose-notes. Le précédent
existe pourtant côté codegen : `idx_signedness` (passe
`hir_analyses/index_signedness`, lue `dispatcher.rs:90`) et `Vec.signed`
montrent qu'un témoin stampé par-op est faisable.

---

## Synthèse priorisée

**S2 — trou de contrat / miscompile latent (à traiter si un scalaire non
signé est envisagé) :**
- **F1** `div`/`mod` scalaire signé en dur (`arith.rs:206`).
- **F2** comparaisons d'ordre scalaires signées en dur (`cmp.rs:118-125`).
- **F3** extension de largeur sext/zext dérivée de la largeur LLVM, non
  stampée (`casts.rs:86-106`, `numeric.rs:80-121`).
- **F4** `int↔float` signés en dur (`casts.rs:110-162`, `numeric.rs:57-59`).
- **D4** invariant « signés uniquement » non enforcé (ni témoin, ni
  watchdog).
- *Remède cohérent avec le contrat :* stamper un témoin de signedness par-op
  (`ScalarSignedness`) sur `HirArithBinary`/`HirCmpBinary` et un témoin
  d'extension sur les casts entiers, à l'image de `idx_signedness` /
  `Vec.signed` ; codegen lirait le champ. Tant que le type-system reste
  signé-only, alternative minimale : un watchdog OU un `match` exhaustif sur
  une enum de scalaires qui casse la compilation à l'ajout d'un non-signé.

**S3 — dette / cohérence :**
- **F5** `enum → int` : trunc silencieux backing>cible + largeur non
  stampée (`casts.rs:32-36`, `type_ops.rs:66-79`).
- **D2** signedness entière sous deux formes (param `arith` vs inline `cmp`).
- **D3** coercion float réimplémentée en deux foyers (`numeric.rs` vs
  `casts.rs`).

**S4 — idiome / couverture :**
- **D1** paramètre `signed` leurre côté scalaire (`arith.rs:206`).
- **F-cov** intrinsics libm `f64`-only (`float_intrinsic.rs:54-58`).

**Faits déjà conformes (à préserver, ne pas régresser) :** `unified_ty`
(P1), fp-mode (P2), `CastKind` (P3), `IntrinsicLowering` — tous stampés en
sema et lus en codegen sans re-dérivation.
</content>
</invoke>
