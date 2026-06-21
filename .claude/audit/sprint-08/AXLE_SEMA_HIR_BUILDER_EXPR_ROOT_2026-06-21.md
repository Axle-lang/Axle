# Audit sprint-08 — `axle_sema::hir_builder::expr` (racine du dispatcher d'expressions)

**Thématique** : dispatcher AST→HIR des expressions (`convert_expression`), exhaustivité
`ExpressionKind → HirExprKind`, routage des binaires, lowering des affectations / compound /
inc-dec, null-coalesce, mapping vestigial.

**Périmètre exact** : les fichiers *directs* du dossier `crates/axle_sema/src/hir_builder/expr/`
hors sous-dossiers (déjà couverts ailleurs) :
- `mod.rs` (dispatcher racine + `dispatch_binary` + `route_add` + `check_null_coalesce` + `error_placeholder`)
- `assignment.rs` (`assign` / `compound` / `logical_compound` / `inc_dec` / `lvalue_type` + classifieurs)
- `tests.rs` (tests du dispatcher)

**Sévérité dominante** : S3 (dette / convention). **Aucun bug de sûreté mémoire ni de miscompile
trouvé dans ce périmètre.** Le dispatcher est exhaustif et propre. Les findings sont des
durcissements iso-sémantiques (masquage d'erreur latent, code mort, docs vestigiales).

**Risque de régression des corrections proposées** : très faible. Toutes sont iso-sémantiques
(suppression de code mort, ajout d'un diagnostic sur un chemin actuellement inatteignable,
réécriture de commentaires). Aucune ne touche un chemin de production observé par un sample.

---

## Constat préalable — ce qui est SAIN (calibrage anti-correction destructrice)

Pour éviter toute « correction » qui casserait l'existant, je liste explicitement ce qui est
correct et ne doit PAS être touché :

- **Exhaustivité du dispatcher (`convert_expression`, mod.rs:43-191)** : tous les variants de
  `axle_ast::ExpressionKind` (vérifié contre `crates/axle_ast/src/expression/mod.rs:54-313`,
  43 variants) sont routés, **sans bras `_`**. Conforme CONV-003. Ajouter un variant AST cassera
  la compilation — c'est l'effet voulu. **Ne pas introduire de wildcard.**
- **`dispatch_binary` (mod.rs:194-236)** : `match op` exhaustif sur `AstBinaryOp` (18 variants),
  sans `_`. Sain.
- **Le routage `+` (`route_add`, mod.rs:291-297)** : centralise l'overload arith/concat dans une
  seule fonction comme le veut CONV-018 ; le cas `Error+String` ou `Error+numérique` ne
  double-diagnostique pas car `arith::check` traite `Error`/`Unit` comme « déjà diagnostiqué »
  (`is_numeric_or_deferred`, arith.rs:151-156). Sain.
- **Gardes anti-double-diagnostic** : `assign` (assignment.rs:41-43) et `compound`
  (assignment.rs:112-114) court-circuitent sur `HirLValue::Error` AVANT le gate d'assignabilité,
  évitant un second diagnostic spurieux. Couvert par les tests
  `assign_to_undefined_variable_emits_single_diagnostic` et son pendant compound. Excellent, sain.
- **Le gating du compound logique (`&&=` / `||=` / `??=`) aux cibles pures**
  (`logical_compound` + `lvalue_is_pure`, assignment.rs:201-269) : la justification (un RMW
  réévaluerait une sous-expression à effet de bord deux fois) est correcte et le rejet des cibles
  `Index`/`Deref` est le bon comportement. Sain.
- **`lvalue_type` (assignment.rs:326-346)** : `match` exhaustif sur `HirLValue`, peeling via
  `peel_indexable`/`peel_pointer` (vérifiés dans `axle_hir/src/ty/peel.rs`), fallback `Unit` sur
  ID inconnu (chemin post-erreur déjà diagnostiqué). Pas de `.unwrap()` nu, pas de panic. Sain.
- **`check_null_coalesce` (mod.rs:244-276)** : garde `Error` en tête, peel d'un seul wrapper
  `Nullable`, diagnostic typé sur LHS non-nullable. Pas de panic. Sain.
- **Aucun `panic!`/`unwrap`/`expect`/`unreachable!` en production** dans le périmètre (les
  `panic!()` ne sont que dans les `let-else` des `#[cfg(test)]`). Conforme CONV-021/023.

---

## Finding 1 — `compound` masque silencieusement un opérateur compound non classé (S2)

### Le fait

`compound` (assignment.rs:99-169) classe l'opérateur via `classify_arith` / `classify_bit` /
`classify_logical`, puis tombe sur un placeholder d'erreur **sans aucun diagnostic** :

```rust
// assignment.rs:166-168
// Any operator that isn't arith, bit or logical is not a legal
// compound form; emit an error expression.
ctx.make_error(span, HirType::Unit)
```

Le commentaire affirme « not a legal compound form » mais **aucun `ctx.err(...)` n'est émis** : on
renvoie un `HirExpr::Error` muet. Aujourd'hui ce chemin est inatteignable — le parser ne produit un
`CompoundAssignment` que via `compound_to_binary_op` (`axle_parser/src/operator.rs:76-93`), dont
l'image est exactement {Add, Sub, Mul, Div, Mod, BitAnd, BitOr, BitXor, ShiftLeft, ShiftRight, And,
Or, NullCoalesce} — toutes couvertes par les trois classifieurs.

### Pourquoi c'est un risque ou un bug

C'est l'analogue exact du danger que CONV-003 interdit pour les dispatchers : un fourre-tout muet
qui transforme une omission future en **bug silencieux** plutôt qu'en erreur. Le jour où un nouvel
opérateur (`**=`, un opérateur d'exponentiation, par ex.) est ajouté à `BinaryOp` ET à
`compound_to_binary_op`, mais oublié dans les classifieurs de `compound`, l'utilisateur recevra un
`HirExpr::Error` de type `Unit` **sans message** — un trou de diagnostic (et l'utilisateur verra au
mieux une cascade incompréhensible en aval). « Il est INCONCEVABLE de masquer une erreur ».

### Correction / durcissement proposé (iso-sémantique)

Émettre un diagnostic interne explicite sur ce chemin (le comportement observable d'aujourd'hui ne
change pas, puisque le chemin est inatteignable depuis le parser, mais le filet de sécurité
devient réel) :

```rust
// Un opérateur compound non classé est une dérive parser↔sema :
// le parser ne devrait produire que des op classés par
// classify_{arith,bit,logical}. Diagnostiquer plutôt que masquer.
ctx.err(SemanticError::invalid_compound_operator(/* found op pretty, */ span));
ctx.make_error(span, HirType::Unit)
```

Variante minimale si l'on ne veut pas créer de variant `SemanticError` : réutiliser un diagnostic
interne existant. L'essentiel est qu'aucun `make_error` ne soit renvoyé sans qu'un diagnostic
correspondant ait été poussé. **Sévérité : S2** (trou de diagnostic latent, masquage d'erreur).

---

## Finding 2 — Code mort dans `logical_compound` : garde `HirLValue::Error` après calcul de type (S3)

### Le fait

`logical_compound` (assignment.rs:201-248) reçoit `lv` *déjà passé* par la garde
`HirLValue::Error` de son unique appelant `compound` (assignment.rs:112-114, le `return` précède
l'appel ligne 163). Or il **recalcule** une garde Error, et pire, **après** avoir déjà appelé
`lvalue_type` sur ce même `lv` :

```rust
// assignment.rs:209-214
let ty = lvalue_type(ctx, &lv);
// Upstream already diagnosed an invalid target — don't stack a
// second error on the same span.
if matches!(lv, HirLValue::Error) {
    return ctx.make_error(span, HirType::Unit);
}
```

Deux problèmes : (a) la branche `if matches!(lv, HirLValue::Error)` est **morte** (l'appelant a déjà
filtré) ; (b) même si elle ne l'était pas, `let ty = lvalue_type(ctx, &lv)` est calculé *avant* la
garde — ordre incohérent avec `compound`/`assign` qui gardent *en premier*.

### Pourquoi c'est un risque ou un bug

Pas de bug observable (le chemin est filtré en amont), mais c'est de la dette : un lecteur croit
que `logical_compound` est défensif sur `Error` alors que c'est inerte, et l'ordre
calcul-puis-garde contredit le pattern des deux autres fonctions sœurs. Du code mort qui ment sur
son intention finit par induire en erreur lors d'un refactor (quelqu'un déplacera la garde de
`compound` en pensant qu'elle est redondante avec celle-ci).

### Correction / durcissement proposé (iso-sémantique)

Supprimer la garde morte de `logical_compound` (l'invariant « `lv` non-Error » est garanti par
l'appelant) ; documenter cet invariant d'entrée dans le `//!`/doc de la fonction :

```rust
// `lv` est garanti non-`Error` ici : `compound` court-circuite sur
// `HirLValue::Error` avant de router vers ce chemin.
let ty = lvalue_type(ctx, &lv);
if !lvalue_is_pure(&lv) { /* … */ }
```

Iso-sémantique strict (suppression de branche morte). **Sévérité : S3.**

---

## Finding 3 — Doc vestigiale sur `error_placeholder` : « not-yet-converted variant » (S3)

### Le fait

`error_placeholder` (mod.rs:278-282) est documenté comme un placeholder pour un variant
**non encore converti** :

```rust
/// Emit a `HirExpr::Error` placeholder for a not-yet-converted
/// expression variant.
pub(super) fn error_placeholder(ctx: &mut LowerCtx, expr: &AstExpression) -> HirExpr {
    ctx.make_error(expr.span, HirType::Unit)
}
```

Or le dispatcher est exhaustif et la *seule* arête qui l'appelle est
`ExpressionKind::Error => error_placeholder(ctx, expr)` (mod.rs:189), c'est-à-dire une **erreur de
parse**, pas un variant « pas encore converti ». Le `//!` du module (mod.rs:5-6) décrit, lui,
correctement le rôle (`ExpressionKind::Error` → `HirExpr::Error`). Le doc de la fonction est resté
en arrière d'une époque où tous les variants n'étaient pas câblés.

### Pourquoi c'est un risque ou un bug

CONV-029/031 : un commentaire doit décrire l'état présent et définitif, pas une narration
historique. « not-yet-converted » est faux aujourd'hui (tout est converti) et trompeur : il suggère
qu'il reste des variants à brancher, ce qui inviterait à laisser un futur variant tomber ici plutôt
qu'à le router — exactement le piège anti-exhaustivité.

### Correction / durcissement proposé (iso-sémantique)

Réécrire la doc en l'alignant sur le `//!` du module :

```rust
/// Lower a parse-level `ExpressionKind::Error` to a `HirExpr::Error`
/// placeholder (type `Unit`), so the rest of the tree still walks.
```

Pur changement de commentaire. **Sévérité : S3.**

---

## Finding 4 — `error_placeholder` renvoie `HirType::Unit` pour une erreur, là où le reste du builder utilise `HirType::Error` (S3, cohérence)

### Le fait

Le placeholder d'erreur de parse type le nœud en `HirType::Unit` (mod.rs:281), alors que les autres
chemins d'erreur du même dossier produisent `HirType::Error` lorsque c'est une vraie taint
(`check_null_coalesce` → `make_error(span, HirType::Error)`, mod.rs:247/258/266 ;
`identifier::check` miss → `Error` d'après le test `identifier_miss_emits_error_and_placeholder`).
`Unit` et `Error` ont des traitements distincts en aval : `arith::is_numeric_or_deferred` accepte
les *deux* comme « déferré », mais d'autres gates (assignabilité) peuvent traiter `Unit` comme un
type concret « void » et `Error` comme une taint silencieuse.

### Pourquoi c'est un risque ou un bug

Représentation d'un état illégal de façon ambiguë : un sous-arbre issu d'un `ExpressionKind::Error`
porte le type `Unit` (un type *légal* du langage), ce qui peut faire échouer un gate
d'assignabilité en aval avec un **second** diagnostic spurieux au lieu d'être reconnu comme une
taint à propager silencieusement. C'est précisément le motif que les gardes `Error` de `assign`/
`compound` s'efforcent d'éviter ailleurs ; ici l'incohérence rouvre la porte. C'est un risque
**latent** (je n'ai pas trouvé de sample qui le déclenche aujourd'hui — un `ExpressionKind::Error`
en position de valeur est rare car le parser récupère souvent au niveau statement), d'où S3 et non
S2.

### Correction / durcissement proposé (iso-sémantique à valider par les tests)

Aligner sur la sémantique de taint :

```rust
ctx.make_error(expr.span, HirType::Error)
```

**Attention** : à valider contre `tests/samples/compile_fail` et `invariants.rs` — un changement de
type d'un nœud d'erreur *peut* déplacer un diagnostic de suivi. Si un test rouge apparaît, conserver
`Unit` et documenter explicitement pourquoi (auquel cas ce finding devient « SAIN, choix
délibéré »). À traiter avec un run `cargo test --workspace` avant de figer. **Sévérité : S3.**

---

## Finding 5 — `inc_dec` ne court-circuite pas sur `HirLValue::Error` comme ses sœurs (S3, cohérence)

### Le fait

`inc_dec` (assignment.rs:271-294) appelle `lvalue::convert`, puis `lvalue_type`, puis teste le type
numérique. Contrairement à `assign` et `compound`, il **ne court-circuite pas** explicitement sur
`HirLValue::Error` ; il s'appuie sur le fait que `lvalue_type(Error)` renvoie `Unit`, et que la
garde `!matches!(ty, HirType::Error)` (assignment.rs:283) laisse passer `Unit` mais que
`Unit.is_numeric()` est faux — donc `inc_dec_non_numeric` **serait émis** :

```rust
// assignment.rs:283-288
if !matches!(ty, HirType::Error) && !ty.is_numeric() {
    let found = ctx.pretty_type(&ty);
    ctx.err(crate::error::SemanticError::inc_dec_non_numeric(&found, span));
}
```

Sur `++undefined`, `lvalue::convert` émet déjà `undefined_variable`, puis `inc_dec` empile
`inc_dec_non_numeric` sur le même span car le type retombe en `Unit` (non-numérique, non-`Error`).

### Pourquoi c'est un risque ou un bug

**Double diagnostic** sur une cible invalide pour `++x`/`x--`, là où `assign`/`compound` ont
explicitement été protégés contre ce stacking (et testés pour). Asymétrie de robustesse :
`inc_dec` est le maillon non durci de la famille affectation. C'est un défaut de qualité de
diagnostic (l'utilisateur voit deux messages pour une seule faute), pas un crash — d'où S3.

> À confirmer : il faut vérifier que `lvalue::convert` sur un identifiant inconnu renvoie bien
> `HirLValue::Error` (et non un type `Error`). Le test
> `assign_to_undefined_variable_emits_single_diagnostic` prouve que c'est le cas pour `assign` via
> le même `lvalue::convert` ; le même raisonnement s'applique ici.

### Correction / durcissement proposé (iso-sémantique pour le cas nominal)

Aligner sur `assign`/`compound` : court-circuiter sur cible Error sans re-diagnostiquer :

```rust
let lv = lvalue::convert(ctx, target);
if matches!(lv, HirLValue::Error) {
    return ctx.make_error(span, HirType::Unit);
}
let ty = lvalue_type(ctx, &lv);
if !matches!(ty, HirType::Error) && !ty.is_numeric() { /* … */ }
```

Le cas nominal (cible valide non-numérique → un seul `inc_dec_non_numeric`) est inchangé ; seul le
cas cible-invalide perd son diagnostic redondant. **Ajouter le test**
`inc_dec_to_undefined_variable_emits_single_diagnostic` (miroir des deux existants).
**Sévérité : S3.**

---

## Finding 6 — Lacunes de tests unitaires sur les chemins d'affectation (S3)

### Le fait

`assignment.rs` couvre bien `assign` nominal, `compound` arith/bit, le double-diagnostic
assign/compound sur cible inconnue, et `inc_dec` nominal. Manquent (CONV-032/033 : chaque unité
doit couvrir le happy path **et** au moins un cas d'erreur) :

- **`logical_compound`** : aucun test. Ni le happy path (`a &&= b` sur un `bool` local → `Assign`
  enveloppant un `LogicBinary`), ni le cas d'erreur (`arr[i] &&= b` → `logical_compound_target_impure`).
  C'est la fonction la plus subtile du fichier (gating de pureté pour éviter une double-évaluation
  à effet de bord) et elle n'a **aucune** couverture directe.
- **`check_null_coalesce`** (mod.rs) : aucun test direct du peel `Nullable<T> ?? T → T`, ni du
  rejet `lhs` non-nullable (`null_coalesce_lhs_not_nullable`), ni du mismatch RHS.
- **`inc_dec` cas d'erreur** : `inc_dec_carries_op_flag` ne teste que le happy path ; aucun test du
  rejet non-numérique (`inc_dec_non_numeric`) ni du cas cible-Error (cf. Finding 5).
- **`compound` famille logique** : `arith_compound_*` et `bit_compound_*` existent, mais aucun test
  ne pousse `op = And/Or/NullCoalesce` à travers `compound` jusqu'à `logical_compound`.

### Pourquoi c'est un risque ou un bug

`logical_compound` encode une garantie de sûreté **observable** (pas de double-évaluation d'une
sous-expression à effet de bord) via `lvalue_is_pure`/`expr_is_pure_chain`. Sans test, une
régression de ce gating (p. ex. accepter par erreur un `Index`) passerait inaperçue jusqu'à un
miscompile à l'exécution. C'est exactement le type d'invariant que CONV-033 veut verrouillé.

### Correction / durcissement proposé (iso-sémantique : ajout de tests, zéro changement de prod)

Ajouter dans le `mod tests` de `assignment.rs` :
- `logical_compound_on_pure_local_lowers_to_assign_of_logic_binary` (happy path `&&=`).
- `logical_compound_on_index_target_rejected_as_impure` (cas d'erreur `??=`/`&&=` sur `arr[i]`).
- `inc_dec_on_non_numeric_emits_diagnostic`.
- `inc_dec_to_undefined_variable_emits_single_diagnostic` (verrouille Finding 5).

Et dans le `mod tests` de `mod.rs` : `null_coalesce_peels_nullable`,
`null_coalesce_on_non_nullable_lhs_emits_diagnostic`. **Sévérité : S3.**

---

## Observations mineures (S4)

- **mod.rs:23-34** : la grappe de `pub use` à plat (`access`, `lvalue`, `arith_binary`, …) est
  documentée et justifiée (stabilité des call-sites). RAS, mais surveiller que ces alias restent
  *utilisés* — un alias mort serait de la dette. (Non vérifié exhaustivement, hors périmètre des
  call-sites.)
- **mod.rs:194-202** : `dispatch_binary` lowère `lhs`/`rhs` *avant* le `match op`, y compris pour
  `And`/`Or` (court-circuit). C'est **correct** (lowering ≠ évaluation ; codegen gère le
  court-circuit), mais une note d'une ligne le rendrait explicite pour un lecteur qui craindrait une
  évaluation eager. Optionnel.
- **assignment.rs** : `classify_arith`/`classify_bit`/`classify_logical` dupliquent la table que
  `axle_parser::operator::compound_to_binary_op` matérialise dans l'autre sens. Pas un défaut SSOT
  strict (un côté `Token→BinaryOp`, l'autre `BinaryOp→{Arith,Bit,Logical}`), mais les deux doivent
  rester synchronisés ; le Finding 1 (diagnostic explicite sur op non classé) est le filet qui
  capture une désynchronisation.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression du fix | Action |
|---|---------|---------------|----------|--------------------------|--------|
| 1 | `compound` masque un op compound non classé (placeholder muet, anti-CONV-003) | `assignment.rs:166-168` | **S2** | Très faible (chemin inatteignable, ajoute un diagnostic) | Émettre un diagnostic interne avant le `make_error` |
| 4 | Nœud d'erreur de parse typé `Unit` au lieu de `Error` (taint ambiguë → 2e diag possible) | `mod.rs:281` | S3 | Faible — **valider via `cargo test`** | `make_error(span, HirType::Error)` si les samples restent verts |
| 5 | `inc_dec` empile un 2e diagnostic sur cible inconnue (asymétrie vs assign/compound) | `assignment.rs:271-294` | S3 | Faible (cas nominal inchangé) | Court-circuit `HirLValue::Error` + test |
| 6 | Lacunes de tests : `logical_compound`, `check_null_coalesce`, `inc_dec` erreur | `assignment.rs` / `mod.rs` (tests) | S3 | Nul (ajout de tests) | Ajouter 6 tests listés |
| 2 | Code mort : garde `Error` inerte dans `logical_compound`, après `lvalue_type` | `assignment.rs:209-214` | S3 | Nul (branche morte) | Supprimer la garde + documenter l'invariant d'entrée |
| 3 | Doc vestigiale « not-yet-converted variant » sur `error_placeholder` | `mod.rs:278-279` | S3 | Nul (commentaire) | Réécrire la doc (état présent) |
| — | Note eager-lowering `dispatch_binary` / duplication tables classify | `mod.rs:194` / `assignment.rs` | S4 | Nul | Optionnel |

**Bilan sûreté mémoire** : RAS dans ce périmètre. Aucun `unsafe`, aucun deref/GEP/cast pointeur,
aucun `unwrap`/`panic` de production, aucun double-diagnostic de sûreté. Le seul vrai durcissement
de fond est le **Finding 1** (masquage d'erreur latent), tout le reste est de la cohérence et de la
couverture de tests.
