# Sema — Coercion & Type-Ops Audit

**Date:** 2026-06-29

**Scope (lus intégralement) :**
- `crates/axle_sema/src/hir_builder/expr/coerce/type_ops.rs` (794 l. dont
  tests à partir de l. 360 → ~358 l. de production)
- `crates/axle_sema/src/hir_builder/expr/coerce/mod.rs` (9 l. wiring)
- `crates/axle_sema/src/hir_builder/expr/coerce/string_concat.rs` (191 l.)
- `crates/axle_sema/src/hir_builder/expr/coerce/unary.rs` (156 l.)
- `crates/axle_sema/src/hir_builder/expr/binary/arith.rs` (384 l.)

Contexte croisé : `arithmetic-folds.md` (confirme « Axle has no unsigned
integer types »), `type-narrowing.md`, `nullable-narrowing.md`.

**Cadre de confiance.** Le sous-système est dans l'ensemble propre et bien
commenté. Point structurel rassurant : **tous les entiers d'Axle sont
signés** (confirmé par `arithmetic-folds.md` §strength_reduce). Donc
`CastKind::IntWidening` ⇒ toujours sign-extend, `IntTruncation` ⇒ toujours
troncation — **il n'existe pas ici de classe de bug sext/zext** (la pire
catégorie de miscompile sur les casts). Les tables de `classify_cast`
(l. 291-337) sont correctes côté signedness/width. Pas de `.unwrap()`,
`panic!`, `Span::dummy()`, ni `{:?}` sur un type en production (CONV-009/021/
023/024 respectés ; les `panic!`/`{:?}` ne sont qu'en `#[cfg(test)]`).

---

## Résumé

| Sévérité | Compte |
|---|---|
| S1 (crash / mémoire / miscompile certain) | 0 |
| S2 (logique / miscompile potentiel / faux-positif / arch) | 3 |
| S3 (convention / dette / découpage / asymétrie) | 3 |
| S4 (naming / idiome / micro-dette) | 3 |
| **Total** | **9** |

Aucun bloquant ferme. Trois points S2 demandent confirmation contre le
corpus `tests/samples/` car ils touchent à la **correction sémantique**
(largeur de cast enum, opérande `void` en arithmétique, division flottante
par zéro).

---

## Findings

### [S2] Cast `enum as <int>` n'aligne pas la largeur backing ↔ cible (miscompile potentiel)

**Fichier:ligne** `type_ops.rs:66-79`

**Problème.** L'arm enum→int accepte **n'importe quelle** cible parmi
`I8 | I16 | I32 | I64` pour **n'importe quel** enum, sans comparer la
largeur du `backing` de l'enum à la largeur de `to` :

```rust
if is_enum_type(ctx, *id)
    && matches!(to, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
{
    return ctx.make_expr(span, to.clone(),
        HirExprKind::Cast(HirCastExpr { expr: …, to, kind: CastKind::EnumToInt }));
}
```

Le nœud est **typé `to`** (p.ex. `i8`) mais le commentaire (l. 63) annonce
que la valeur produite est « the discriminant to the **backing-width**
integer » (p.ex. `i32`). Si `backing = I32` et `to = I8` (ou l'inverse
`backing = I8`, `to = I64`), il y a divergence entre le type stampé sur le
HIR et la largeur réelle produite. `CastKind::EnumToInt` ne porte aucune
information de troncation/extension : codegen doit deviner. Selon ce que
fait codegen (charger en largeur backing puis stocker dans un slot `to`),
c'est soit une troncation/extension silencieuse non vérifiée, soit un
mismatch de largeur → **drift sema↔codegen** (CONV-001 : le fait « largeur
de sortie » n'est pas stampé sans ambiguïté).

**Pourquoi.** Le cas FFI visé (« hand the raw tag to a `native fn` taking
the backing int ») suppose implicitement `to == backing`. Rien ne le
vérifie ; un `Color as i8` (backing `i32`) compile sans diagnostic.

**Correction proposée.** Soit (a) restreindre l'arm à `to == backing` de
l'enum (lookup du `backing` via `HirTypeDef::Enum { backing, .. }`) et
diagnostiquer les autres largeurs ; soit (b) si la troncation/extension
post-unwrap est voulue, enchaîner explicitement un second
`IntWidening`/`IntTruncation` du backing vers `to` pour que la largeur soit
un fait stampé et non re-dérivé en codegen. Ajouter un sample
`compile_*/types/enum_cast_width_*.axle`. **(à confirmer côté lowering
codegen de `EnumToInt`.)** — CONV-001.

---

### [S2] Opérande `void`/`Unit` silencieusement accepté en arithmétique (diagnostic manquant)

**Fichier:ligne** `arith.rs:184-189` (`is_numeric_or_deferred`) + `arith.rs:40`

**Problème.** `is_numeric_or_deferred` traite `HirType::Unit` comme
« déjà diagnostiqué, on saute » :

```rust
ty.is_numeric() || matches!(ty, HirType::Unit | HirType::Error)
```

Or `Unit` n'est pas seulement un marqueur d'erreur : c'est le type de retour
d'un appel sans clause `: T`. Donc `f() + 1` où `f` retourne `void` a
`lhs.ty == Unit` → `is_numeric_or_deferred` vrai → **aucun**
`arithmetic_non_numeric`. Ensuite `promote_numeric(Unit, I32) == None` →
`ty = lhs.ty = Unit` (l. 68), et un `ArithBinary { unified_ty: Unit }` est
stampé. C'est une **acceptation silencieuse** de `void + int`.

Incohérence directe avec `type_ops.rs:46-61` qui, lui, **diagnostique**
explicitement un opérande `Unit` dans un cast (`cast_void_operand` /
`cast_void_call_operand`) en pointant le callee. Les deux chemins devraient
s'accorder.

**Pourquoi.** Conflater « void » et « already-errored » laisse passer un
vrai mismatch de type sans erreur ; le nœud `ArithBinary` typé `Unit`
descend ensuite vers codegen si aucune autre passe ne le rattrape.

**Correction proposée.** Séparer `Error` (deferred, on saute) de `Unit`
(vrai non-numérique → `arithmetic_non_numeric`, idéalement avec le même
pointage callee que le cast). C.-à-d. retirer `Unit` de
`is_numeric_or_deferred` et le laisser tomber dans la branche d'erreur
l. 40-44. **(à confirmer : existe-t-il un sample `compile_fail` couvrant
`void + int` ? sinon en ajouter un.)** — CONV-020 (erreur comme donnée),
cohérence inter-chemins.

---

### [S2] Division/modulo flottant par littéral `0.0` rejeté à tort (faux-positif vs IEEE 754)

**Fichier:ligne** `arith.rs:61-63` + `arith.rs:193-195` (`is_literal_zero`)

**Problème.** La garde div/mod par zéro s'applique à **tout** opérande
numérique, y compris flottant :

```rust
if matches!(op, ArithOp::Div | ArithOp::Mod) && is_literal_zero(&rhs) {
    ctx.err(SemanticError::division_by_zero(span));
}
```
avec `is_literal_zero` qui renvoie `true` pour `FloatLiteral(0.0)` (l. 194).
Donc `3.0 / 0.0` émet `division_by_zero`. Or le **doc-module du fichier
lui-même** (l. 20-21) affirme : « Float overflow follows IEEE 754
(saturates to ±Inf, **never traps**) ». En IEEE 754, `3.0/0.0 == +Inf`,
`0.0/0.0 == NaN` — défini, pas de SIGFPE. Le justificatif du code
(« the alternative is a SIGFPE at runtime », l. 59-60) **ne vaut que pour la
division entière**. Rejeter `x / 0.0` contredit la sémantique flottante
documentée et refuse du code valide.

Note annexe : `*v == 0.0` matche aussi `-0.0` (Rust : `-0.0 == 0.0`), donc
`x / -0.0` est aussi capté — même problème.

**Pourquoi.** Faux-positif : du code flottant légitime (`1.0 / 0.0` pour
produire `Inf` volontairement) est refusé à la compilation.

**Correction proposée.** Restreindre la garde aux cibles **entières** :
ne déclencher `division_by_zero` que si `promote_numeric(lhs,rhs)` (ou
`ty`) est un type entier ; pour les flottants, laisser IEEE 754 opérer.
Soit ajuster `is_literal_zero` pour ne couvrir que l'entier, soit garder
un test de `ty.is_integer()` dans la garde. **(à confirmer : un sample
`compile_pass` autorisant `1.0/0.0`, ou un `compile_fail` qui fige
l'interdiction ? Le contrat de test tranche — ne pas changer sans
vérifier `tests/samples`.)** — CONV-034 (préserver le contrat), correction.

---

### [S3] Asymétrie int→float : perte de précision `i64 → f32` acceptée silencieusement

**Fichier:ligne** `type_ops.rs:298-305` (`IntToFloat`) vs `133-140`
(`FloatToInt` interdit hors stdlib)

**Problème.** `(I64, F32)` (et `(I64,F64)`, `(I32,F32)`) classent en
`IntToFloat` et passent sans diagnostic, alors que le sens inverse
float→int est rigoureusement interdit en code utilisateur (l. 133). Or
`i64 → f32` perd de la précision au-delà de 2^24 — c'est lossy, comme
float→int l'est. L'asymétrie est peut-être intentionnelle (alignée sur C),
mais elle n'est pas documentée comme un choix.

**Pourquoi.** Cohérence de la politique « les conversions lossy doivent
être nommées » : si float→int est nommé obligatoirement, `i64→f32` mérite
au moins une note explicite (ou un warning), sinon la règle paraît
arbitraire.

**Correction proposée.** Documenter explicitement dans le `//!` ou près de
l'arm `IntToFloat` que la perte de précision int→float est **tolérée par
conception** (pas de trap, contrairement à float→int qui a des
out-of-range/rounding indéfinis). Aucun changement de comportement requis
si c'est le choix retenu. **(à confirmer.)** — CONV-029/030 (intent), debt.

---

### [S3] `Nullable<prim>` reinterprétable sans garde `unsafe`

**Fichier:ligne** `type_ops.rs:356-358` (`is_reinterpretable_ptr`) +
`146` (garde unsafe qui ne teste que `Ptr`)

**Problème.** `is_reinterpretable_ptr` inclut `Nullable(_)`. Pour une paire
`Nullable<X> → Nullable<Y>` non-classe (donc `peel_class_id() == None`, ne
passe pas par `classify_user_cast`), `classify_cast` renvoie `Reinterpret`.
La garde unsafe (l. 146) ne teste que `HirType::Ptr(_)` — un `Nullable`
n'est pas `Ptr`, donc un reinterpret nullable↔nullable **ne déclenche pas**
la barrière `unsafe`. Pour les nullables enveloppant des classes c'est
inoffensif (déjà filtré par `classify_user_cast` en amont), mais le cas
limite `Nullable<prim>`/structurel échappe au gate.

**Pourquoi.** Reinterpréter un pointeur enveloppé d'un type vers un autre
sans `unsafe` affaiblit la frontière provenance/bounds que la garde l. 146
cherche à protéger.

**Correction proposée.** Étendre la garde unsafe pour couvrir aussi
`Nullable(_)` lorsque le cast est un `Reinterpret` de pointeur (ou,
mieux, faire dépendre la garde de `is_reinterpretable_ptr(source)/(to)`
plutôt que du seul `Ptr`). **(à confirmer : `Nullable` enveloppe-t-il
jamais un non-pointeur dans ce langage ? si non, impact nul mais le gate
reste imprécis.)** — cohérence sécurité-mémoire.

---

### [S3] Découpage de `type_ops.rs` (cohésion `cast` vs `is`)

**Fichier:ligne** `type_ops.rs` (production ~358 l., **sous** le plafond
CONV-017 de 450 l. hors tests)

**Problème.** Le fichier reste **conforme** à CONV-017 (les tests l. 360-794
sont exclus du plafond). Mais il porte deux responsabilités distinctes :
le chemin `as` (cast + classifieurs `classify_cast`/`classify_user_cast`/
`is_reinterpretable_ptr`) et le chemin `is` (`type_check`). Le `//!` parle
surtout du cast.

**Pourquoi.** Pas une violation — une amélioration de lisibilité possible si
le fichier grossit. À surveiller, pas à forcer.

**Correction proposée.** Optionnel : extraire `type_check` + sa logique de
peel dans un `type_ops/type_check.rs` voisin, laisser `cast` + classifieurs
dans `type_ops/cast.rs`, `mod.rs` re-exporte (CONV-019). À ne faire que si
un ajout futur pousse vers le plafond. — CONV-017/018 (préventif).

---

### [S4] Clone mort `prev_ty` dans `string_concat::ensure_string`

**Fichier:ligne** `string_concat.rs:90` et `100`

**Problème.**
```rust
let prev_ty = arg.ty.clone();   // l.90
… (construction du Cast) …
let _ = prev_ty;                // l.100
```
`prev_ty` est cloné puis jeté sans usage. Clone gratuit + binding mort
(reliquat). Le bloc `else if F32` symétrique (l. 101-111) ne le fait pas,
preuve que c'est résiduel.

**Pourquoi.** Bruit + clone injustifié (G-1 : clone sans raison).

**Correction proposée.** Supprimer les l. 90 et 100. — G-1, dette.

---

### [S4] Duplication du couple `pretty_type(from)/pretty_type(to)`

**Fichier:ligne** `type_ops.rs:90-91`, `110-111`, `134-135`, `146` (zone
voisine), répété ~4×

**Problème.** Le motif
```rust
let from_p = ctx.pretty_type(&source.ty);
let to_p   = ctx.pretty_type(&to);
```
revient à l'identique dans chaque branche de rejet de `cast`.

**Pourquoi.** Petite duplication ; un helper local améliorerait la lecture
sans cacher d'intention.

**Correction proposée.** Helper local `let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);`
ou closure interne. Mineur. — CONV-018 (DRY léger), idiome.

---

### [S4] Nœud de récupération `LogicalNot` invalide porte le type de l'opérande, pas `Bool`

**Fichier:ligne** `unary.rs:29-33`

**Problème.** Après un opérande invalide (`!42`), `check_operand_ty` émet
le diagnostic mais `ty = hir_operand.ty.clone()` (l. 30) → le nœud `Unary`
de récupération est typé `i32` au lieu de `Bool`. Pour `Neg`/`BitNot`
préserver le type de l'opérande est correct, mais `LogicalNot` produit
toujours un `Bool`, même en récupération.

**Pourquoi.** Cohérence du type de récupération (comme `type_check` force
`HirType::Bool` même en erreur). Impact faible (un diagnostic est déjà
émis), mais un type de récupération exact évite des cascades trompeuses.

**Correction proposée.** Pour `UnaryOp::LogicalNot`, stamper `HirType::Bool`
indépendamment de l'opérande. — cohérence récupération, idiome.

---

## Doublons

- **`pretty_type(from)/pretty_type(to)`** répété ~4× dans `type_ops::cast`
  (voir S4 ci-dessus).
- **Tables de largeur entière** : l'échelle widen/truncate de
  `classify_cast` (`type_ops.rs:292-297`) énumère à la main les paires
  `I8/I16/I32/I64`. La même échelle de signedness/largeur est implicitement
  connue de `assignability::promote_numeric` / `numeric_assignable`
  (référencé par `arith.rs:23`). Les deux servent des buts différents
  (sélection de `CastKind` vs assignabilité), donc **pas** un vrai SSOT à
  fusionner, mais à garder synchronisés si un nouveau type entier était
  ajouté (peu probable : pas d'unsigned). Aucune action requise, signalé
  pour traçabilité.
- **Widen i8/i16→i32 et f32→f64 fabriqués à la main** dans
  `string_concat::ensure_string` (l. 89-111) reconstruisent un
  `HirCastExpr { kind: IntWidening/FloatWidening }` au lieu de réutiliser
  `type_ops::cast`/`classify_cast`. Acceptable (contexte interne contrôlé,
  pas de gate unsafe à traverser), mais c'est une 2ᵉ origine de nœuds
  `Cast` de widening. À mentionner si une 3ᵉ apparaît.

---

## Fichiers trop longs / découpage

- `type_ops.rs` : **794 l. brutes**, mais **~358 l. de production** (tests
  l. 360-794). **Conforme CONV-017** (≤450 hors tests). Découpage
  `cast`/`type_check` possible mais **non requis** (voir S3 ci-dessus).
- `arith.rs` (384), `string_concat.rs` (191), `unary.rs` (156),
  `mod.rs` (9) : tous bien en deçà du plafond, une responsabilité chacun
  (CONV-018 respecté).

Aucun fichier en infraction de taille.

---

## Centralisation / SSOT

- **Bon élève** : `string_concat.rs:53` tire les symboles stringify de
  `axle_common::abi::stdlib_text` (CONV-005), pas de littéral inline.
- **Bon élève** : tous les messages passent par `SemanticError::*`
  (factories) — pas de `format!` multi-ligne au site (CONV-008), pas de
  `{:?}` sur un type en prod (CONV-009, `pretty_type` partout).
- **Bon élève** : `arith.rs` utilise `limits::signed_range_of` et délègue
  la règle de forme SIMD à `promote_numeric` (l. 49-57) « pour que message
  et stamp de type ne puissent jamais diverger » — exactement l'esprit
  CONV-001/005.
- **Vigilance** : la garde div/mod par zéro (S2) et l'échelle de cast
  enum (S2) encodent des **politiques** (quels zéros, quelles largeurs)
  qui devraient être uniques et explicites. La largeur backing d'enum
  devrait être lue depuis `HirTypeDef::Enum.backing` (source unique) plutôt
  que présumée égale à `to`.

---

## Synthèse priorisée

1. **[S2] `arith.rs:61-63` — division flottante par `0.0` rejetée à tort.**
   Faux-positif le plus susceptible de refuser du code valide ; correctif
   simple (gater sur type entier). Vérifier d'abord `tests/samples`.
2. **[S2] `type_ops.rs:66-79` — cast enum→int sans alignement de largeur.**
   Miscompile potentiel (type stampé ≠ largeur produite) ; vérifier le
   lowering `EnumToInt` côté codegen, puis restreindre `to == backing` ou
   stamper la troncation/extension.
3. **[S2] `arith.rs:184-189` — `void` traité comme deferred → `void + int`
   silencieux.** Diagnostic manquant ; séparer `Unit` de `Error`.
4. **[S3] Asymétrie int→float lossy non documentée** — documenter le choix.
5. **[S3] Garde `unsafe` n'inclut pas `Nullable`** dans le reinterpret.
6. **[S3] Découpage optionnel de `type_ops.rs`** (préventif, conforme).
7. **[S4] Clone mort `prev_ty`** (`string_concat.rs:90/100`) — suppression triviale.
8. **[S4] Duplication `pretty_type` pair** — helper local.
9. **[S4] Type de récupération `LogicalNot`** — forcer `Bool`.

Tous les correctifs S2 doivent être validés contre
`tests/samples/{compile_pass,compile_fail}` et `invariants.rs` avant
modification (CONV-034). Aucune correction de code n'est appliquée dans le
cadre de cet audit (read-only).
