# Audit sprint-08 — `axle_sema::hir_builder::expr::coerce::type_ops`

**Thématique** : coercions / casts surface (`expr as T`, `expr is T`, `expr !is T`) — classification du `CastKind` stampé pour codegen, gate `unsafe` sur les casts pointeur (E0707), widening signé, et la passerelle `enum as <int>`.

**Sévérité dominante** : S3 (le périmètre est solide côté sûreté mémoire ; les findings sont surtout de la dette structurelle, un état mort représentable, et une lacune de tests unitaire mitigée par les samples).

**Risque de régression** : FAIBLE. Toutes les corrections proposées sont iso-sémantiques ; aucune ne change un `CastKind` produit, ni un diagnostic émis sur une entrée valide/invalide existante. Les suppressions touchent du code mort (param `negated` toujours `false`) ou ajoutent un guard anti-cascade qui ne supprime qu'un *second* diagnostic redondant.

---

## Ce qui est SAIN (pour calibrer — ne pas « corriger »)

Avant les findings, l'audit confirme que les axes les plus dangereux sont corrects, pour éviter une refonte destructrice :

- **Le gate `unsafe` sur les casts pointeur est complet.** `cast()` ligne 106 : `!ctx.in_unsafe() && (matches!(source.ty, HirType::Ptr(_)) || matches!(to, HirType::Ptr(_)))`. Toutes les formes brutes — `array → ptr` (via `is_dynamic_array` → `Reinterpret`), `ptr → ptr`, `i64 → ptr`, `ptr → i64` — produisent un `to`/`from` de type `HirType::Ptr` et déclenchent donc le gate. Aucune fabrication d'adresse ne traverse hors `unsafe`. Confirmé par les samples `compile_fail/unsafe/cast_ptr_to_i64_outside_unsafe.axle` et `compile_pass/unsafe/ptr_arith_roundtrip.axle`.
- **`i64` est le seul côté entier accepté pour les casts ptr↔int** (`classify_cast` lignes 273-274) — `i32 as ptr` tomberait en `None` → `invalid_cast`, évitant une troncature silencieuse d'adresse sur cible 64 bits. Cohérent et documenté.
- **Le widening signé est cohérent avec « le langage n'a que des entiers signés ».** `IntWidening` (lignes 229-231) ne couvre que `i8..i64` → codegen émet `sext` (`casts.rs:23` / `match_int_width` → `build_int_s_extend`). `IntToFloat` → `sitofp`. `bool as iN` est rejeté en sema (Bool absent de la table → `None` → `invalid_cast`), donc le branchement `zext`-pour-`i1` de `match_int_width` n'est jamais atteint par cette voie. Pas d'incohérence signé/non-signé.
- **`is_reinterpretable_ptr` exclut délibérément les tableaux dynamiques** (doc lignes 286-292) : `i8[] as i32[]` et `array as i64` restent inclassables → `invalid_cast`. La seule décay autorisée est `array → ptr`, elle-même `unsafe`-gated. Test de régression présent (`dynamic_array_casts_only_to_ptr`).
- **La récursion hiérarchie est bornée.** `classify_user_cast` appelle deux fois `is_subclass_or_same` → `assignability::is_subclass_of`, dont la boucle est plafonnée par `MAX_INHERITANCE_DEPTH` (`assignability/mod.rs:56`) : pas de boucle infinie sur une chaîne `base` cyclique.
- **`TypeId(0)` n'est jamais fabriqué comme sentinelle.** `type_check` rejette explicitement les cibles non-User via `peel_class_id() == None` (lignes 196-205) au lieu de retomber sur le slot 0 — la doc le souligne et c'est respecté (CONV-025).
- **Pas de `unwrap`/`panic`/`Span::dummy` en prod** dans ce fichier ; tous les retours d'erreur passent par `ctx.err(...) + ctx.make_error(...)` (CONV-021/023/024). Les `panic!` ne sont que dans `#[cfg(test)]`.

---

## Findings

### 1. Le champ `HirTypeCheck.negated` (et le paramètre `negated`) est un état mort toujours `false` — état illégal représentable maintenu de bout en bout

**Le fait.** L'AST n'a pas de variante négative : `!is` est désucré par le parser en `Unary(LogicalNot, TypeCheck{..})` :

```rust
// axle_parser/src/expressions/infix.rs:97
if negated {
    Ok(self.make_expr(ExpressionKind::Unary { op: UnaryOp::LogicalNot, operand: Box::new(type_check) }, span))
} else {
    Ok(type_check)
}
```

`ExpressionKind::TypeCheck` ne porte donc **aucun** flag négatif. Le seul appelant de la fonction sema passe `false` en dur :

```rust
// axle_sema/src/hir_builder/expr/mod.rs:118
} => type_ops::type_check(ctx, inner, check_type, false, expr.span),
```

Pourtant `type_ops::type_check` propage `negated` dans la HIR (`type_ops.rs:212`) et codegen lit et traite la branche :

```rust
// axle_codegen/src/hir_codegen/expr/dispatcher.rs:138
HirExprKind::TypeCheck(t) => rtti::type_check(cg, &t.expr, t.against, t.negated),
```

Le module-doc l'admet explicitement (`type_ops.rs:12-14`) : *« The `negated` param … is kept for future extensions but only receives `false` from the current parser. »*

**Pourquoi c'est un risque ou un bug.** Trois problèmes cumulés :
1. **État illégal représentable** : `HirTypeCheck.negated == true` est un état que le pipeline sait construire et lowerer mais que la surface ne produit jamais. La branche `negated` de `rtti::type_check` (codegen) est du code mort non couvert — si une régression future la rendait atteignable, son comportement ne serait gardé par aucun test ni sample.
2. **Marqueur temporel/spéculatif** : « kept for future extensions » est précisément le narratif prospectif banni par CONV-031 (les notes vivantes vont dans `roadmap/remaining.md`, pas en commentaire).
3. **Dette de signature** (CONV-015 esprit) : un `bool` positionnel mort traverse trois couches.

**Correction / durcissement proposé (iso-sémantique).** Rendre l'état non-représentable. Deux options, toutes deux sans changement observable (la surface ne produit que `is` positif) :
- *Minimale* : supprimer le paramètre `negated` de `type_ops::type_check`, le champ `HirTypeCheck.negated`, et la branche `negated` de `rtti::type_check`. `!is` continue d'être `LogicalNot(TypeCheck)` — sémantique identique. Réécrire la doc-module en présent intemporel (retirer « kept for future extensions »).
- *Conservatrice* (si on veut garder l'AST extensible) : au minimum supprimer le commentaire spéculatif et ajouter un `debug_assert!(!negated)` documentant l'invariant courant. Préférer l'option minimale.

**Sévérité** : S3.

---

### 2. `cast()` et `type_check()` ne gardent pas une source déjà en erreur → diagnostic en cascade

**Le fait.** `cast()` lowere d'abord l'inner (`type_ops.rs:30`) puis classifie. Si `convert_expression` a échoué, il renvoie un nœud de type `HirType::Error`. Aucun guard ne court-circuite :

```rust
let source = convert_expression(ctx, inner);
let to = resolve_type(ctx, target, span);
// ... aucun `if matches!(source.ty, HirType::Error) { return ... }`
```

`classify_user_cast(Error, to)` → `peel_class_id(Error)` = `None` → `None` ; puis `classify_cast(Error, to)` ne matche rien → `None` → un **second** `invalid_cast` est émis sur une entrée déjà diagnostiquée. Le reste du codebase suit pourtant le pattern inverse, explicitement nommé :

```rust
// axle_sema/src/hir_builder/expr/coerce/unary.rs:42
if matches!(ty, HirType::Unit | HirType::Error) {
    // Already-errored upstream; don't cascade.
```

(idem `pointer_ops.rs:44`, `binary/bit.rs:54`, `mem/allocation.rs:319`, `expr/mod.rs:246`).

**Pourquoi c'est un risque ou un bug.** Cascade de diagnostics : une seule faute utilisateur dans `inner` produit deux erreurs (l'erreur réelle + un `invalid cast: Error as T` parasite). C'est une régression de qualité de diagnostic par rapport à la convention maison anti-cascade, et `invalid_cast(<Error>, <T>)` rend `pretty_type(Error)` dans le message, ce qui est trompeur.

**Correction / durcissement proposé (iso-sémantique).** Ajouter, juste après le lowering de la source, le même guard que `unary.rs` :

```rust
let source = convert_expression(ctx, inner);
let to = resolve_type(ctx, target, span);
if matches!(source.ty, HirType::Error) {
    // Already-errored upstream; don't cascade a spurious `invalid cast`.
    return ctx.make_error(span, to);
}
```

Idem dans `type_check()` après `convert_expression` (retourner `ctx.make_error(span, HirType::Bool)` si la source est `Error`). Iso-sémantique : sur une entrée valide rien ne change ; sur une entrée déjà fautive on supprime uniquement le diagnostic redondant.

**Sévérité** : S3.

---

### 3. `is_enum_type` re-scanne linéairement la table des types au lieu d'utiliser l'accès O(1) canonique

**Le fait.**

```rust
// type_ops.rs:125
fn is_enum_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    ctx.program.types
        .iter()
        .find(|(tid, _)| *tid == id)        // O(N) scan
        .map(|(_, def)| matches!(def, axle_hir::HirTypeDef::Enum { .. }))
        .unwrap_or(false)
}
```

Or `TypeId.0` **est** l'index dans `types`, invariant exploité partout ailleurs :

```rust
// axle_hir/src/program/queries.rs:91
pub fn type_def(&self, id: TypeId) -> &HirTypeDef { &self.types[id.0 as usize].1 }
// assignability/mod.rs:60
let Some(def) = types.get(cur.0 as usize).map(|(_, d)| d) else { ... };
```

`assignability/mod.rs:57-59` documente même explicitement *« TypeId is the index into `types`, so a direct `[i].1` is O(1) — no need for the linear `find` »*.

**Pourquoi c'est un risque ou un bug.** Recomputation/complexité évitable : sur chaque `enum as int`, un balayage O(N) de toute la table des types là où le reste du compilateur fait du O(1). Sur un programme à beaucoup de types, c'est une régression algorithmique silencieuse. C'est aussi une incohérence : deux conventions d'accès à la même table cohabitent, et la voie lente contredit la doc de la voie rapide.

**Correction / durcissement proposé (iso-sémantique).** Utiliser l'accès indexé borné, idéalement via l'accesseur existant :

```rust
fn is_enum_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(axle_hir::HirTypeDef::Enum { .. })
    )
}
```

(Le `.get()` reste safe : `id` hors borne → `None` → `false`, exactement comme `unwrap_or(false)` aujourd'hui.) Strictement iso-sémantique pour tout `id` valide, et même résultat `false` pour un `id` invalide.

**Sévérité** : S3 (perf/cohérence) — pas de risque mémoire.

---

### 4. Lacune de tests unitaires sur les chemins de sûreté les plus sensibles (mitigée par les samples)

**Le fait.** Le module `#[cfg(test)]` couvre : float→int (user/stdlib), `i32→i64`, `i32→f64`, `int→bool` rejet, ptr→ptr, décay tableau dynamique, non-décay tableau statique, et `type_check` (bool / negated-flag / cible primitive rejetée). **Ne sont pas testés en unitaire** :
- `EnumToInt` (la passerelle FFI `enum as <int>`, lignes 36-50) ;
- `classify_user_cast` : upcast accepté (`Reinterpret`), downcast rejeté (`downcast_without_is_proof`), classes non-apparentées rejetées (`cast_unrelated_classes`) ;
- le gate `unsafe` lui-même (`raw_ptr_op_outside_unsafe`) — qu'un `ptr` cast hors `unsafe` est bien refusé ;
- ptr↔`i64` (`p as i64`, `i as ptr`) classés `Reinterpret`, et `i32 as ptr` refusé.

Ces chemins existent en samples end-to-end (`compile_pass/unsafe/ptr_arith_roundtrip.axle`, `compile_fail/unsafe/cast_ptr_to_i64_outside_unsafe.axle`, `compile_fail/types/array_cast_to_int_rejected.axle`), ce qui réduit le risque.

**Pourquoi c'est un risque ou un bug.** CONV-033 : chaque unité doit couvrir happy path + au moins un cas d'erreur. Les chemins les plus dangereux du fichier (gate `unsafe`, classification hiérarchie) reposent uniquement sur des samples e2e ; une régression locale dans `classify_user_cast` ou dans l'ordre du gate ne serait pas attrapée par un test ciblé rapide, seulement par la suite intégration la plus lente.

**Correction / durcissement proposé (iso-sémantique).** Ajouter des tests unitaires (aucun changement de prod) :
- `cast_enum_to_int_is_enum_to_int` : enregistrer un `HirTypeDef::Enum`, vérifier `CastKind::EnumToInt`.
- `cast_child_to_parent_is_reinterpret` et `cast_parent_to_child_rejected` / `cast_unrelated_classes_rejected` : construire deux/​trois classes via la table `types` + chaîne `base`, asserter le verdict.
- `ptr_cast_outside_unsafe_is_rejected` (ctx `in_unsafe()==false`) et son dual sous `with_unsafe`.
- `ptr_to_i64_roundtrip_is_reinterpret` + `i32_to_ptr_is_rejected`.

**Sévérité** : S4 (couverture e2e existante).

---

### 5. Commentaires verbeux à recentrer sur l'invariant (mineur)

**Le fait.** Plusieurs blocs de commentaire décrivent l'historique/justification de façon longue et partiellement narrative — outre le « future extensions » du finding #1, le bloc lignes 51-58 (`User↔User goes through a hierarchy-aware classifier first …`) et lignes 253-260 mélangent le *quoi* détaillé et le *pourquoi*. Le contenu est exact et intemporel (pas de marqueur process), donc à la limite de CONV-029.

**Pourquoi c'est un risque ou un bug.** Faible — purement lisibilité. Aucun marqueur temporel/audit interdit n'est présent hormis le « future extensions » déjà traité en #1.

**Correction / durcissement proposé (iso-sémantique).** Optionnel : condenser au *pourquoi* (l'invariant), déléguer le détail du *quoi* à la doc de `classify_user_cast` / `is_reinterpretable_ptr` qui le porte déjà. Ne rien supprimer qui documente un invariant de sûreté (le bloc 253-260 sur l'exclusion `array → array`/`array → i64` est load-bearing, à garder).

**Sévérité** : S4.

---

## Tableau de synthèse priorisé

| # | Finding | Axe | Sévérité | Risque régression | Action |
|---|---------|-----|----------|-------------------|--------|
| 1 | `HirTypeCheck.negated` / param `negated` toujours `false` — état mort représentable + commentaire spéculatif (CONV-031) | État illégal représentable / dette | **S3** | Faible | Supprimer param + champ + branche codegen morte ; réécrire la doc en présent |
| 2 | Pas de guard `HirType::Error` dans `cast()`/`type_check()` → diagnostic `invalid cast` en cascade | Qualité diagnostic / cohérence pattern maison | **S3** | Très faible | Ajouter le guard anti-cascade (cf. `unary.rs:42`) |
| 3 | `is_enum_type` fait un `find` O(N) au lieu de l'accès indexé O(1) canonique | Complexité / cohérence accès table | **S3** | Aucun | Remplacer `iter().find` par `types.get(id.0 as usize)` |
| 4 | Tests unitaires absents sur `EnumToInt`, `classify_user_cast`, gate `unsafe`, ptr↔i64 | Couverture (CONV-033) | **S4** | Aucun (samples e2e existants) | Ajouter ~6 tests unitaires ciblés |
| 5 | Commentaires verbeux à recentrer sur l'invariant | Lisibilité (CONV-029) | **S4** | Aucun | Condenser (optionnel) ; garder les blocs load-bearing |

**Conclusion sûreté mémoire** : aucun finding S1/S2. Le gate `unsafe` sur les casts pointeur, l'exclusion des tableaux dynamiques de la réinterprétation brute, la restriction à `i64` pour ptr↔int, et le widening signé sont tous corrects et cohérents avec un langage à entiers signés sans GC. Le périmètre est sain côté pointeurs/GEP/alloc ; les corrections proposées sont de la consolidation pure (état mort, cascade de diagnostic, complexité, tests).
