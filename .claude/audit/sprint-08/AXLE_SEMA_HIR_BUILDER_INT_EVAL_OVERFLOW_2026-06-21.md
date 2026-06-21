# Audit — `axle_sema::hir_builder::int_eval` (évaluation const i64 signée, ranges, overflow)

**Périmètre :** `crates/axle_sema/src/hir_builder/int_eval/{mod.rs, limits.rs}`
**Thématique :** évaluation const `i64` signée par arithmétique `checked_*`, `signed_range_of` / `fits`, invariant « aucun entier non signé dans le HIR ». Exhaustivité des `match` sur `HirType` / `HirExprKind` / `ArithOp` / `BitOp`, garde des cas limites (overflow, div-by-zero, shift amount), test de garde anti-drift.
**Sévérité dominante :** S3 (convention / dette anti-drift) — un point S2 latent (drift silencieux d'un futur variant), aucun S1.
**Risque de régression de la consolidation proposée :** très faible. Toutes les corrections sont iso-sémantiques (rendre exhaustifs des `match` dont le comportement reste identique sur l'ensemble actuel des variants, plus des tests). Aucun changement de comportement observable, aucun sample ni invariant touché.

---

## Constat général (calibrage honnête)

Ce module est **sain sur le fond** : la sûreté mémoire n'est pas en jeu (aucun `unsafe`, aucun pointeur, aucun cast vers/depuis un pointeur, aucune alloc/free/refcount). L'arithmétique est entièrement `checked_*`, l'overflow et la division/modulo par zéro propagent `None` au lieu de wrapper silencieusement, le shift amount hors `0..64` propage `None`. Les conversions `i8::MIN as i64` … sont des élargissements signés exacts. La doc `//!` de module et la doc de chaque `pub`/`pub(crate)` sont présentes et intemporelles. Les tests couvrent le happy path + des cas d'erreur (overflow, div-by-zero, out-of-range).

Les findings ci-dessous sont donc des **durcissements anti-drift et des lacunes de couverture**, pas des bugs vivants. Le plus important (Finding 1/2) est que ce fichier vit dans `axle_sema`, crate qui **n'opte pas** dans le lint `wildcard_enum_match_arm = "deny"` — donc les `_` qui ferment les `match` sur `HirType` / `HirExprKind` ne sont pas attrapés par le filet mécanique qui protège le crate `axle_hir` voisin.

---

## Finding 1 — `signed_range_of` ferme le `match HirType` par `_ => return None` (drift silencieux d'un futur variant)

### Le fait

`crates/axle_sema/src/hir_builder/int_eval/limits.rs:12-20` :

```rust
pub(crate) fn signed_range_of(ty: &HirType) -> Option<(i64, i64)> {
    Some(match ty {
        HirType::I8 => (i8::MIN as i64, i8::MAX as i64),
        HirType::I16 => (i16::MIN as i64, i16::MAX as i64),
        HirType::I32 => (i32::MIN as i64, i32::MAX as i64),
        HirType::I64 => (i64::MIN, i64::MAX),
        _ => return None,                       // ← bras fourre-tout
    })
}
```

Le crate hôte est `axle_sema`, dont le `Cargo.toml` **ne contient pas** `[lints] workspace = true` (vérifié : `grep -n lints crates/axle_sema/Cargo.toml` → rien). Le lint `wildcard_enum_match_arm = "deny"` défini en `Cargo.toml:189` ne s'applique donc **pas** à ce fichier. À l'inverse, dans `axle_hir` (qui opte dans les lints, `crates/axle_hir/Cargo.toml:15`), exactement le même genre de table type→valeur est écrit **exhaustivement** (voir `axle_hir/src/ty/classify.rs:170-206` `mono_dimension`, `:308-335` `storage_size_bytes`, `:347-377` `int_bit_width`) — précisément parce que le lint y interdit le `_`.

### Pourquoi c'est un risque

Le contrat fondateur « sema décide » repose sur le fait qu'un nouveau type entier ajouté à `HirType` force une mise à jour de **chaque** table type→fait. Avec le `_ => return None`, l'ajout d'un futur variant entier (p. ex. un hypothétique `HirType::ISize`, ou tout variant qui devrait porter une range) serait silencieusement classé « pas de contrainte à vérifier » par `signed_range_of` — donc :

- `fits()` (limits.rs:24) renverrait `true` pour n'importe quelle valeur sur ce type → l'overflow check de `var_decl` / `arith` / `literals` / `const_fold` ne déclencherait **jamais** ;
- l'enum-discriminant check (`enum_.rs:67`) et la garde d'index de lane laisseraient passer des valeurs hors bornes.

C'est exactement la classe de bug que CONV-003/CONV-028 veulent rendre impossible : une omission deviendrait un bug silencieux à l'exécution au lieu d'une erreur de compilation. Le filet est absent ici uniquement parce que le crate n'opte pas dans le lint.

### Correction / durcissement proposé (iso-sémantique)

Remplacer le `_` par l'énumération explicite des variants non-entiers, à l'identique du style de `axle_hir/src/ty/classify.rs`. Comportement strictement inchangé sur l'ensemble actuel (tout ce qui n'est pas `I8/I16/I32/I64` renvoie `None`), mais l'ajout d'un variant casse désormais la compilation de ce `match` :

```rust
pub(crate) fn signed_range_of(ty: &HirType) -> Option<(i64, i64)> {
    match ty {
        HirType::I8 => Some((i8::MIN as i64, i8::MAX as i64)),
        HirType::I16 => Some((i16::MIN as i64, i16::MAX as i64)),
        HirType::I32 => Some((i32::MIN as i64, i32::MAX as i64)),
        HirType::I64 => Some((i64::MIN, i64::MAX)),
        // Non-integer / non-ranged types carry no signed bound.
        // Enumerated (not `_`) so a new HirType variant breaks this
        // table at compile time instead of silently defaulting to
        // "no constraint" — the anti-drift guard CONV-003/028 give
        // for free in axle_hir's classify.rs.
        HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}
```

Renforcement complémentaire recommandé (durcissement structurel, hors fichier mais lié) : **faire opter `axle_sema` dans les lints du workspace** (`[lints] workspace = true` dans `crates/axle_sema/Cargo.toml`) pour que ce filet mécanique couvre l'ensemble du crate sema et pas seulement ce `match` corrigé à la main. À évaluer séparément (peut révéler d'autres `_` à corriger ailleurs dans sema) — à ne pas inclure dans le même changement iso-sémantique que ce module.

**Sévérité :** S2 (bug logique latent — drift silencieux d'un fait que sema doit décider) ; le risque vit, sa réalisation est différée à l'ajout d'un variant.

---

## Finding 2 — `try_eval` ferme le `match &expr.kind` par `_ => None` (même drift, côté expression)

### Le fait

`crates/axle_sema/src/hir_builder/int_eval/mod.rs:29-47` :

```rust
pub(crate) fn try_eval(expr: &HirExpr) -> Option<i64> {
    match &expr.kind {
        HirExprKind::IntLiteral(v) => Some(*v),
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            try_eval(&u.operand).and_then(i64::checked_neg)
        }
        HirExprKind::ArithBinary(ab) => { /* … */ }
        HirExprKind::BitBinary(bb) => { /* … */ }
        _ => None,                              // ← bras fourre-tout
    }
}
```

Ici le `_ => None` est **sémantiquement correct et difficilement évitable** : `try_eval` ne sait évaluer que des constantes littérales pures, et la grande majorité des variants de `HirExprKind` (appels, accès champ, `Local`, `This`, `New`, …) ne sont pas const-foldables et doivent légitimement renvoyer `None`. Énumérer ~50 variants juste pour fermer ce `match` serait du bruit, contrairement au cas type→range de `signed_range_of` où l'ensemble est petit et toute valeur a un sens.

Le risque résiduel est néanmoins réel : si un **nouveau variant const-évaluable** est ajouté à `HirExprKind` (p. ex. un futur `HirExprKind::ConstRef` pointant vers une const globale connue, ou un `UnaryOp::BitNot` const), il sera silencieusement traité comme non-évaluable. La conséquence est conservatrice (on rate une opportunité de fold / un overflow check) — pas une corruption — mais c'est une dette à documenter, pas à ignorer.

### Pourquoi c'est un risque

Contrairement à Finding 1, l'effet d'un oubli est **conservateur** (perte de précision, pas miscompile) : un overflow non détecté serait rattrapé en aval (codegen, ou l'autre site d'overflow). Mais la chaîne « `try_eval` est la SSOT de la const-évaluation » (cf. doc de `const_fold.rs:5`, `lane.rs:10`, `enum_.rs:166`) est affaiblie : un variant const-foldable oublié ici fait diverger silencieusement la const-évaluation HIR de la const-évaluation AST de `enum_.rs`.

À noter aussi : le bras `Unary` ne gère **que** `UnaryOp::Neg`. `UnaryOp::BitNot` (`~x`, présent dans `axle_hir/src/ops.rs:61`) sur un littéral entier const est mathématiquement const-évaluable (`!v` en i64) mais tombe dans le `_ => None`. Ce n'est pas un bug (le résultat reste correct, juste non-folded), mais c'est une asymétrie avec `apply_bit` qui, lui, gère les opérations bit binaires.

### Correction / durcissement proposé (iso-sémantique)

Deux options, l'une suffit :

1. **Minimal, iso-sémantique strict** : garder le `_ => None` mais ajouter au-dessus un commentaire intemporel nommant l'invariant (« tout variant non listé est non-const-évaluable par construction ; ajouter un variant const-foldable se fait ici »), et **ajouter un test de garde** (cf. Finding 5) qui vérifie qu'un échantillon de variants non-const (`Local`, `Call`) renvoie `None`. Cela documente le contrat sans l'imposer mécaniquement.

2. **Plus strict (recommandé si l'on veut le filet mécanique)** : remplacer le `_ => None` par une énumération explicite des familles non-évaluables. C'est verbeux mais aligne le module sur la discipline CONV-003 et casse la compilation à l'ajout d'un variant — laissant l'auteur décider explicitement « const-évaluable ou non ». Étant donné le grand nombre de variants, l'option 1 est le meilleur rapport signal/bruit ; l'option 2 n'a de sens que si `axle_sema` opte dans `wildcard_enum_match_arm` (Finding 1) et l'impose partout.

Indépendamment, si `~constant` doit folder (décision produit, **pas** iso-sémantique seule — change le HIR émis), ajouter un bras `UnaryOp::BitNot => try_eval(&u.operand).map(|v| !v)`. À **ne pas** inclure dans une consolidation iso-sémantique : c'est un changement de comportement observable (l'IR émise change). Mentionné ici uniquement pour traçabilité.

**Sévérité :** S3 (dette anti-drift, effet conservateur).

---

## Finding 3 — `apply_arith` : le guard `Div/Mod if rhs != 0` retombe dans un `_ => None` qui masque le cas « op non géré »

### Le fait

`mod.rs:54-63` :

```rust
fn apply_arith(op: ArithOp, lhs: i64, rhs: i64) -> Option<i64> {
    match op {
        ArithOp::Add => lhs.checked_add(rhs),
        ArithOp::Sub => lhs.checked_sub(rhs),
        ArithOp::Mul => lhs.checked_mul(rhs),
        ArithOp::Div if rhs != 0 => lhs.checked_div(rhs),
        ArithOp::Mod if rhs != 0 => lhs.checked_rem(rhs),
        _ => None,                              // ← couvre 2 choses
    }
}
```

`ArithOp` n'a que 5 variants (`Add/Sub/Mul/Div/Mod`, `axle_hir/src/ops.rs:16-22`). Le `_ => None` ici recouvre **deux** intentions distinctes : (a) `Div`/`Mod` avec `rhs == 0` (division par zéro → `None`, volontaire et correct), et (b) un éventuel futur `ArithOp` non géré. La (a) est juste ; la (b) est le même drift silencieux que Finding 1/2 — un nouvel `ArithOp` (p. ex. `Pow`) serait silencieusement non-évalué.

### Pourquoi c'est un risque

L'ensemble `ArithOp` est petit et **tout** opérateur arithmétique est en principe const-évaluable. Masquer un futur variant derrière le même `_` que le cas « diviseur zéro » empêche le compilateur de signaler l'omission. Comme pour `signed_range_of`, le filet est absent (crate n'opte pas dans le lint).

### Correction / durcissement proposé (iso-sémantique)

Séparer le cas « diviseur zéro » du cas « op » en rendant les deux arms `Div`/`Mod` totaux et en énumérant tous les variants — comportement identique :

```rust
fn apply_arith(op: ArithOp, lhs: i64, rhs: i64) -> Option<i64> {
    match op {
        ArithOp::Add => lhs.checked_add(rhs),
        ArithOp::Sub => lhs.checked_sub(rhs),
        ArithOp::Mul => lhs.checked_mul(rhs),
        // `rhs == 0` → None (caller's E0019 path diagnoses literal
        // zero divisors at the right span); checked_* also guards
        // the i64::MIN / -1 poison pair.
        ArithOp::Div => (rhs != 0).then(|| lhs.checked_div(rhs)).flatten(),
        ArithOp::Mod => (rhs != 0).then(|| lhs.checked_rem(rhs)).flatten(),
    }
}
```

Plus de `_` : un nouvel `ArithOp` casse la compilation. `apply_bit` (mod.rs:69-77) est déjà exhaustif sans `_` — c'est le bon modèle, `apply_arith` doit s'y aligner.

**Sévérité :** S3.

---

## Finding 4 — `limits::fits` repose sur `signed_range_of` mais ne teste pas son propre invariant « pass-through » au-delà de `Bool`

### Le fait

`limits.rs:24-26` :

```rust
pub(crate) fn fits(value: i64, ty: &HirType) -> bool {
    signed_range_of(ty).is_none_or(|(lo, hi)| value >= lo && value <= hi)
}
```

La logique est correcte et concise (`is_none_or` est l'idiome propre ici). Mais le test `fits_passes_through_non_int` (limits.rs:51-54) ne couvre que `HirType::Bool`. Le contrat de pass-through (« non-integer → true ») est en réalité très large (tous les variants pointeur, composites, `User`, …). Si un futur variant entier non listé tombait dans le `_` de `signed_range_of` (le scénario de Finding 1), `fits` renverrait `true` à tort et **aucun test ne le verrait**.

### Pourquoi c'est un risque

C'est la lacune de test miroir de Finding 1 : la garde fonctionnelle (`fits` doit déclencher pour tout type entier) n'est verrouillée par aucun test paramétré sur l'ensemble des types entiers. Une régression de `signed_range_of` (un `I16` accidentellement classé `None`) passerait verte.

### Correction / durcissement proposé (iso-sémantique)

Ajouter un test qui itère sur les quatre types entiers et vérifie que `signed_range_of(t).is_some()` ET que `fits` rejette une valeur hors borne pour chacun (pas seulement `i8`) :

```rust
#[test]
fn every_signed_int_type_has_a_range() {
    for t in [HirType::I8, HirType::I16, HirType::I32, HirType::I64] {
        assert!(
            signed_range_of(&t).is_some(),
            "signed integer {t:?} must carry a range — a None here is the \
             silent-drift bug the enumerated match guards against"
        );
    }
}

#[test]
fn fits_rejects_overflow_for_each_width() {
    assert!(!fits(i16::MAX as i64 + 1, &HirType::I16));
    assert!(!fits(i32::MAX as i64 + 1, &HirType::I32));
    // i64 is the widest — checked at the i64::MAX boundary via fold tests.
}
```

**Sévérité :** S3 (lacune de couverture).

---

## Finding 5 — `try_eval` : pas de test de garde sur le contrat « non-const → None » ni sur le shift / overflow de neg

### Le fait

Les tests de `mod.rs:79-145` couvrent : littéral, add, neg, overflow-fold, div-by-zero. **Manquent** :

- **Garde « non-const »** : aucun test ne vérifie qu'un `HirExprKind::Local(_)` / un appel renvoie `None`. C'est pourtant le contrat central cité par la doc (« Returns `None` for anything that depends on a binding »). L'invariant `invariants.rs:148` y fait référence en commentaire mais ne teste pas l'unité `try_eval` directement.
- **`apply_bit` shift hors borne** : `mod.rs:74-75` renvoie `None` pour un shift `>= 64` ou négatif (`u32::try_from(rhs).ok()` rejette le négatif, `checked_shl` rejette `>= 64`). Aucun test ne couvre `1 << 64` → `None` ni `1 << -1` → `None`.
- **`checked_neg` sur `i64::MIN`** : `try_eval` de `-(i64::MIN)` doit renvoyer `None` (négation overflow). Non testé.
- **Bit ops** (`And/Or/Xor/Shl/Shr`) : `apply_bit` n'a **aucun** test.

### Pourquoi c'est un risque

CONV-032/033 exigent happy path + au moins un cas d'erreur par unité testée. `apply_bit` est une unité entière sans test ; les gardes les plus subtiles (shift amount, neg overflow) — celles qui protègent du comportement indéfini / platform-dependent évoqué dans la doc — ne sont vérifiées par rien. Une régression (p. ex. quelqu'un « simplifie » `u32::try_from(rhs).ok().and_then(...)` en `lhs << rhs as u32`) passerait verte et réintroduirait un UB de shift.

### Correction / durcissement proposé (iso-sémantique)

Ajouter les tests manquants (extrait) :

```rust
#[test]
fn non_const_subtree_returns_none() {
    let local = HirExpr::new(
        HirNodeId::new(0), Span::dummy(), HirType::I32,
        HirExprKind::Local(axle_hir::LocalId::new(0)),
    );
    assert_eq!(try_eval(&local), None);
}

#[test]
fn neg_of_i64_min_overflows_to_none() {
    let neg = /* Unary Neg over IntLiteral(i64::MIN) */;
    assert_eq!(try_eval(&neg), None);
}

#[test]
fn shift_amount_out_of_range_returns_none() {
    assert_eq!(apply_bit(BitOp::Shl, 1, 64), None);
    assert_eq!(apply_bit(BitOp::Shl, 1, -1), None);
    assert_eq!(apply_bit(BitOp::Shr, 256, 1), Some(128));
}

#[test]
fn bit_ops_fold() {
    assert_eq!(apply_bit(BitOp::And, 0b1100, 0b1010), Some(0b1000));
    assert_eq!(apply_bit(BitOp::Or, 0b1100, 0b1010), Some(0b1110));
    assert_eq!(apply_bit(BitOp::Xor, 0b1100, 0b1010), Some(0b0110));
}
```

**Sévérité :** S3 (lacune de couverture, dont une garde anti-UB de shift non verrouillée).

---

## Finding 6 — Doc de module : le `//!` décrit `signed_range_of` mais omet `fits` (devenu le point d'entrée réel des appelants)

### Le fait

Le `//!` de `mod.rs:1-17` annonce deux pièces : `try_eval` et `limits::signed_range_of`. Or les appelants utilisent majoritairement `limits::fits` (var_decl.rs:205, const_fold.rs:105/125, enum_.rs:67), qui est le wrapper « valeur-dans-range » construit au-dessus de `signed_range_of`. `fits` n'est pas mentionné dans la doc de module ; `signed_range_of` est cité comme l'API publique alors que `fits` est l'API de consommation dominante.

### Pourquoi c'est un risque

CONV-030/036 : la doc d'aire doit retourner la vérité. Un lecteur (humain ou agent) cherchant « comment un appelant valide qu'une valeur tient dans le type » est dirigé vers `signed_range_of` (qui rend la range brute) et doit re-déduire le test `lo <= v <= hi`, alors que `fits` l'encapsule déjà. Drift mineur doc↔code.

### Correction / durcissement proposé (iso-sémantique)

Compléter le `//!` pour citer les trois pièces et nommer `fits` comme le helper de validation utilisé par les sites d'overflow (var_decl / const_fold / enum). Aucun changement de code.

**Sévérité :** S4 (doc).

---

## Axes audités sans finding (calibrage anti-« correction destructrice »)

- **Sûreté mémoire / pointeurs :** néant à signaler. Module purement arithmétique sur `i64`, aucun `unsafe`, aucun deref/cast/GEP/alloc/free/refcount. Rien à durcir ici — ne pas inventer de garde mémoire.
- **Invariant « pas d'entier non signé » :** **structurellement garanti** par `HirType` (aucun variant `U8/U16/…` n'existe, cf. `axle_hir/src/ty/mod.rs:62-167`). `signed_range_of` n'a donc jamais à gérer d'unsigned ; l'évaluation tout-`i64`-signé est cohérente avec ce fait. Sain.
- **Overflow / checked arithmetic :** correct et complet sur les arms présents (`checked_add/sub/mul/div/rem/neg/shl/shr`). Le cas poison `i64::MIN / -1` est couvert par `checked_div`/`checked_rem`. Ne pas « simplifier » vers des opérateurs natifs.
- **`is_none_or` dans `fits` :** idiome propre et correct, à conserver tel quel.
- **Span / diagnostics :** ce module ne produit pas de diagnostic (il renvoie `Option`) ; les diagnostics sont émis par les appelants via les factories `SemanticError::*` (`int_literal_out_of_range`, `division_overflow`, `vector_lane_index_*`). Conforme CONV-008. Les `Span::dummy()` présents sont **dans les `#[cfg(test)]`** uniquement (CONV-024 respecté).
- **Taille fichiers :** `mod.rs` 145 lignes, `limits.rs` 55 lignes — bien sous le cap de 450 (CONV-017). Pas de split nécessaire.
- **Duplication :** la const-évaluation AST de `enum_.rs:166+` est volontairement séparée (opère sur l'AST, pas le HIR) ; la doc l'explique. Pas une duplication à fusionner.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Type | Effort |
|---|---------|---------------|----------|------|--------|
| 1 | `signed_range_of` ferme par `_ => return None` → drift silencieux d'un futur type entier (crate n'opte pas dans `wildcard_enum_match_arm`) | `limits.rs:18` | **S2** | anti-drift / exhaustivité | faible |
| 2 | `try_eval` ferme par `_ => None` → drift d'un futur variant const-évaluable (effet conservateur) | `mod.rs:45` | S3 | anti-drift | faible (doc+test) / moyen (exhaustif) |
| 3 | `apply_arith` : `_ => None` mêle « diviseur zéro » et « op non géré » | `mod.rs:61` | S3 | exhaustivité | faible |
| 4 | `fits` : pas de test verrouillant le pass-through au-delà de `Bool` ni le rejet par largeur | `limits.rs:24` | S3 | couverture | faible |
| 5 | `try_eval`/`apply_bit` : tests manquants (non-const→None, neg overflow, shift hors borne, bit ops) | `mod.rs:79` | S3 | couverture (dont garde anti-UB shift) | faible |
| 6 | `//!` omet `fits`, l'API de consommation dominante | `mod.rs:1-17` | S4 | doc | trivial |

**Action prioritaire :** Finding 1 (rendre `signed_range_of` exhaustif), puis Finding 3 (idem `apply_arith`), puis les tests de garde (4 & 5). Finding 1 vaut aussi d'être renforcé structurellement en faisant opter `axle_sema` dans `[lints] workspace = true` — à traiter dans un changement séparé car il peut révéler d'autres `_` ailleurs dans le crate.

**Tout est iso-sémantique** : aucun comportement observable ne change, aucun sample ni invariant n'est touché.
