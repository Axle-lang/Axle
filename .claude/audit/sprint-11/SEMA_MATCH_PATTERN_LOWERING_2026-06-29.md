# Sema — Match & Pattern Lowering Audit

**Date:** 2026-06-29
**Auditeur:** consolidation audit (read-only ; aucune édition de code)
**Sprint:** sprint-11

## Scope

Lowering des expressions `match` et des patterns côté sema (AST → HIR) :

- `crates/axle_sema/src/hir_builder/expr/ctrl/match_expr/mod.rs` (orchestrateur + exhaustivité + reachability)
- `crates/axle_sema/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs` (lowering par forme de pattern)
- `crates/axle_sema/src/hir_builder/expr/ctrl/match_type.rs` (type-switch compile-time, hors codegen)
- Contexte lu : `crates/axle_hir/src/pattern.rs` (déf. `HirPattern`), `crates/axle_parser/src/patterns.rs` (parsing), `.claude/docs/sema/typing/type-narrowing.md`

Axe : chaque forme de pattern est gérée sans défaut silencieux ; les bindings reçoivent le bon type ; l'extraction discriminant + payload d'enum est saine ; pas de drift sema↔codegen ; pas de mess mémoire sur l'extraction de payload.

---

## Résumé

| Sévérité | Compte | Nature |
|---|---|---|
| **S1** (crash / mémoire / miscompile) | 0 ferme, **1 latent** (F1, escalade S1 selon le type du payload) | — |
| **S2** (logique / arch / soundness) | **3** (F1, F2, F3) | or-pattern à binding partiel ; variant nu = binding catch-all ; type du match figé sur le 1er arm |
| **S3** (convention / dette / oversized) | **5** (F4, F5, F6, F7, F8) | docs périmées (×3 sites) ; lookup enum dupliqué ; index brut |
| **S4** (naming / idiome) | **3** (F9, F10, F11) | split par taxonomie ; helper « declare local » dupliqué ; commentaire « tag-only » périmé |

**Production hygiene : propre.** Aucun `.unwrap()` / `panic!` / `unreachable!` / `todo!` / `Span::dummy()` / `TypeId::new(0)` hors `#[cfg(test)]` sur tout le périmètre (les occurrences trouvées — `mod.rs:280/350/367/406`, `catch_expr.rs:243/257`, `lambda.rs:143…`, `match_type.rs` — sont toutes dans des modules de test, vérifié par comparaison aux offsets `mod tests`). Diagnostics centralisés via `SemanticError::*` et `error::msg::pattern::*` (CONV-008 respecté). Discriminant / `variant_index` / index de champ **stampés** sur `HirPattern::EnumVariant` et lus par codegen → contrat CONV-001 respecté côté sema.

**Verdict :** NEEDS WORK — 3 S2 dont une (F1) à soundness/mémoire latente qui doit être corrigée avant tout élargissement des or-patterns.

---

## Findings

### F1 — [S2, escalade S1] Or-pattern à branche liante accepté → binding partiellement initialisé
**Fichier :** `pattern_lower.rs:322-337` (`convert_or_pattern`)

Le garde-fou anti-binding d'une or-pattern n'inspecte que le **niveau racine** de chaque branche :

```rust
let sub = convert_pattern(ctx, alt, scrutinee_ty, span);
if matches!(sub, HirPattern::Binding(_)) {
    return HirPattern::Unsupported(pat_msg::OR_BINDING.to_string());
}
```

Il rejette `0 | x` (branche = `HirPattern::Binding`), mais **laisse passer** une branche dont les bindings sont imbriqués dans un `EnumVariant` ou un `Struct` :

- `Some(x) | None` → la branche `Some(x)` passe par `convert_variant_pattern` → `bind_payload_locals` (`pattern_lower.rs:227, 239-269`) qui **déclare `x` dans le scope et pousse un `HirLocal`**, puis renvoie `HirPattern::EnumVariant { bindings: [(0, local)] }`. Ce n'est pas `HirPattern::Binding(_)` → la branche est acceptée.
- Idem `Point { x: v } | Other { ... }` via `convert_struct_pattern` (`pattern_lower.rs:300-311`) dont les sous-patterns lient.

Conséquence : `x` (ou `v`) est en scope dans le corps de l'arm, mais n'est **affecté que sur le chemin où la branche `Some`/`Point` matche**. Si la valeur matche l'autre branche (`None`), le local n'est jamais écrit → lecture d'un slot non initialisé dans le corps. Si le payload est un pointeur (chaîne, objet `HeapOwned`, arène), c'est un **use-of-uninitialized / pointeur garbage** → segfault ou corruption → **S1**. Si c'est un scalaire, c'est une **miscompilation silencieuse** (valeur indéterminée) → S2.

Le garde-fou doit rejeter *toute* branche qui introduit un binding (récursivement : `Binding`, `EnumVariant{bindings non vide}`, `Struct` contenant un binding), pas seulement le `Binding` racine — exactement la limite que le doc-comment de `HirPattern::Or` (`pattern.rs:59-64`) prétend déjà tenir (« each branch would need to bind the same names »).

**Fix proposé :** un prédicat `pattern_binds(&HirPattern) -> bool` (récursif sur `EnumVariant.bindings`, `Struct.fields`, `Or`, `Binding`) ; si une branche d'or lie quoi que ce soit, renvoyer `Unsupported(OR_BINDING)` **avant** que `bind_payload_locals` ait pollué le scope (sinon le `HirLocal` reste poussé même sur le chemin Unsupported — fuite de slot, à vérifier).
**Vérif test :** ajouter un `compile_fail` `Some(x) | None => x` (E-or-binding) et `Some(x) | Other(y) => …`.

---

### F2 — [S2] Nom de variant nu en position pattern → binding catch-all silencieux *(à confirmer impact runtime)*
**Fichiers :** `parser/patterns.rs:81-84` + `pattern_lower.rs:41-68` (`convert_pattern` branche `Binding`)

Le parseur ne produit `Pattern::Variant` que pour la forme qualifiée `Enum::Variant` (`scoped`, ligne 73-80) ou la forme à parenthèses `Variant(x)` (ligne 32-45). Un **identifiant nu** `Red` (sans `::`, sans `()`) tombe en `Pattern::Binding("Red")` (ligne 83).

Côté sema, `convert_pattern` Binding appelle `const_value_ref(ctx, "Red", span)` (`pattern_lower.rs:41`). Les variants d'enum **ne sont pas enregistrés comme globals/consts** — ils sont résolus uniquement via le chemin scoped (`expr/leaves/scoped_path.rs`, vérifié). `const_value_ref` renvoie donc `None` → `Red` devient un **binding frais irréfutable** (`HirPattern::Binding`).

Donc `match c { Red => 1, Green => 2 }` (enum `Color`) :
- `Red` matche **tout** (catch-all) → comportement runtime faux pour cet arm ;
- `check_arm_reachability` (`mod.rs:129-139`) considère le match exhaustif dès `Red` et **flague `Green` en `unreachable_match_arm`** — l'utilisateur reçoit un diagnostic déroutant au lieu de « variant matching ».

Le doc-comment de `convert_variant_pattern` (`pattern_lower.rs:155-156`) annonce pourtant explicitement le support du « bare `Red` inferred from the scrutinee » — **ce chemin est mort** : un `Red` nu n'atteint jamais `convert_variant_pattern`.

C'est un **piège de langage** : le pattern-matching d'enum n'est correct qu'avec la forme qualifiée `Color::Red`. À trancher : (a) le parser devrait-il, pour un identifiant nu, différer la décision binding/variant à sema (le scrutinee fixe l'enum) ? ou (b) sema, dans la branche `Binding`, doit-il tenter une résolution variant contre l'enum du scrutinee avant de retomber en binding ? L'option (b) colle au doc déjà écrit. *(à confirmer : comportement exact selon que `Green` est aussi nu — émet probablement E-unreachable, donc pas totalement silencieux, mais sémantiquement faux.)*
**Fix proposé :** dans `convert_pattern` Binding, si `peel_user_id(scrutinee_ty)` est un enum **et** que `name` (dernier segment) est un de ses variants, router vers `convert_variant_pattern` au lieu d'allouer un binding. Sinon binding comme aujourd'hui.

---

### F3 — [S2] Type du `match` figé sur le premier arm ; pas de LUB, poison par Error
**Fichier :** `mod.rs:66-79`

```rust
let ty = hir_arms.first().map(|a| a.body.ty.clone()).unwrap_or(HirType::Unit);
for arm in hir_arms.iter().skip(1) {
    if !ctx.is_assignable_in(&arm.body.ty, &ty, AssignContext::MatchArm) { … }
}
```

Trois conséquences :
1. **Ordre-dépendance** : `match x { _ => 0, _ => sub }` accepte `sub` assignable à `i32`, mais l'inverse peut échouer — le programme accepté dépend de l'ordre des arms (pas de plus-petit-sur-type / LUB calculé). Pour des sous/super-classes c'est asymétrique.
2. **Poison par Error** : si `arms[0].body.ty == HirType::Error` (diagnostic amont), tout le `match` devient `Error` et tous les arms suivants sont comparés contre `Error` — cascade de faux positifs ou suppression. Idéalement le type devrait être pris du premier arm **non-Error**.
3. `unwrap_or(HirType::Unit)` sur zéro arm : OK pour le cas vide (testé `match_with_zero_arms_defaults_to_unit`), mais un `match` sans arm est par ailleurs non-exhaustif — non signalé ici (le scrutinee non-enum tombe en generic non-exhaustive ; à vérifier sur enum vide).

Dette MVP documentée implicitement, mais à tracer dans `remaining.md` car c'est un trou de soundness de typage (ordre-dépendance) plus qu'une simple limite.
**Fix proposé :** choisir `ty` comme premier arm non-`Error` ; à terme calculer un LUB via `assignability`.

---

### F4 — [S3] Doc de module `match_expr/mod.rs` périmée et contradictoire (CONV-035/036)
**Fichier :** `mod.rs:2-10`

```
//! `HirMatchArm` carries the AST `Pattern` verbatim: there is no
//! dedicated `HirPattern` node, so pattern semantics are evaluated
//! against the AST shape downstream. … the pattern itself is forwarded
//! untouched.
```

**Faux.** `HirMatchArm.pattern` est un `HirPattern` (cf. `pattern.rs:22`), produit par `convert_pattern` qui lowerise chaque forme (variant → `EnumVariant`, or → `Or`, range → `IntRange`, etc.). Rien n'est « forwarded untouched » et il existe bel et bien un `HirPattern` dédié. Cette doc induit en erreur tout lecteur (humain ou agent) sur le contrat sema/codegen. CONV-035 (doc à jour dans le même commit), CONV-031 (description intemporelle et vraie).
**Fix :** réécrire — « Chaque arm porte un `HirPattern` lowerisé par `pattern_lower::convert_pattern` ; le discriminant/variant_index/index de champ sont stampés ici et lus tels quels par codegen (CONV-001). »

---

### F5 — [S3] Doc de `HirPattern` (axle_hir) périmée : variant/or/range listés « Unsupported »
**Fichier :** `crates/axle_hir/src/pattern.rs:5-9` et `89-94`

> « Patterns that codegen cannot yet match (variant, or, range, string literals) land as `HirPattern::Unsupported` »

Or `EnumVariant`, `Or`, `IntRange` sont des variants **first-class** de `HirPattern` aujourd'hui matchés par codegen ; seuls float/string-literal et binding-dans-or restent `Unsupported`. La doc sur-liste les formes non supportées et brouille le périmètre réel. (Hors crate nommée mais directement structurant pour le scope.)
**Fix :** ne garder dans la liste « Unsupported » que float/string literal + binding-in-or (+ ce que F1 ajoutera).

---

### F6 — [S3] Lookup de définition d'enum dupliqué (deux sites, même motif)
**Fichiers :** `mod.rs:194-205` (`missing_enum_variants`) et `pattern_lower.rs:174-194` (`convert_variant_pattern`)

Les deux font la même séquence :
```rust
ctx.program.types.iter().find(|(tid, _)| *tid == id)
    .and_then(|(_, def)| match def { HirTypeDef::Enum { .. } => Some(...), _ => None })
```
en extrayant des projections proches (noms de variants d'un côté ; `(name, discriminant, fields)` de l'autre). Drift potentiel si la résolution d'enum change (ex. enums imbriqués, alias). À factoriser dans un helper unique (p.ex. `fn enum_def<'a>(ctx, ty) -> Option<&'a [HirEnumVariant]>` + `peel_user_id`), chaque site projetant ensuite ce qu'il veut.
**Fix :** helper partagé (peut vivre à côté de `peel_user_id`, déjà partagé entre les deux modules).

---

### F7 — [S3] Recherche linéaire O(n) par TypeId via `iter().find(== id)`
**Fichiers :** `mod.rs:198`, `pattern_lower.rs:175-177`

`ctx.program.types.iter().find(|(id,_)| *id == enum_id)` est un scan linéaire de la table des types à chaque variant pattern / check d'exhaustivité. Sur un programme à beaucoup de types et de `match`, c'est quadratique. S'il existe un accès indexé (`program.type_def(id)` / table `HashMap<TypeId, _>`), l'utiliser ; sinon documenter pourquoi le scan. À traiter avec F6 (le helper unique centralise aussi la stratégie d'accès).

---

### F8 — [S3] `bind_payload_locals` indexe `field_tys[i]` en brut
**Fichier :** `pattern_lower.rs:249` (`let field_ty = field_tys[i].clone();`)

Pas de panic aujourd'hui : l'appelant (`convert_variant_pattern:217-226`) garantit `bindings.len() == field_tys.len()` (sinon arity-error + retour anticipé) et `bindings.is_empty()` court-circuite la boucle. Mais l'invariant est **non-local** : un futur appelant de `bind_payload_locals` (ou un changement du garde d'arité) ferait paniquer par index hors-borne — exactement le genre de `.unwrap()` implicite que CONV-021 proscrit. Robustifier en `.get(i)` avec fallback `Error`/skip.
**Fix :** `let Some(field_ty) = field_tys.get(i) else { continue; }` ou faire de `bind_payload_locals` un `zip(bindings, field_tys)` (rend l'arité structurellement sûre).

---

### F9 — [S4] Logique d'exhaustivité scindée + descente bool/enum dupliquée
**Fichier :** `mod.rs:96-251`

`is_match_exhaustive` (96-183) ne traite **que** irréfutable + bool ; le cas « enum entièrement couvert » est résolu **ailleurs**, dans `check_exhaustiveness` via `missing_enum_variants` (`Some(missing) if missing.is_empty()`). Le flot est en escalier : `is_match_exhaustive` renvoie `false` pour un enum pourtant complet, et c'est l'appelant qui rattrape. Trois walkers récursifs quasi identiques coexistent : `pattern_is_irrefutable` (descente `Or`), `collect_covered_variants` (descente `Or`), `collect_bool_literals` (descente `Or`). Le motif « plier une or-pattern et agréger » est répété trois fois. Lisibilité/arch : envisager un seul `fold_or<T>` ou regrouper toute la décision d'exhaustivité dans une fonction qui renvoie un verdict typé (`Exhaustive | MissingEnum(Vec) | Unknown`).

---

### F10 — [S4] Fichiers sous le cap production mais multi-responsabilité (CONV-017/018)
**Fichiers :** `pattern_lower.rs` (501 total / ~364 prod, tests dès 367), `mod.rs` (409 total / ~252 prod, tests dès 254)

Les deux respectent le cap CONV-017 (≤450 lignes **de production**, tests exclus) — pas de violation dure. Mais `pattern_lower.rs` agrège cinq responsabilités distinctes (binding/const-eq, littéraux, variant + payload, struct, or, range). Par taxonomie du langage (CONV-018) un découpage `pattern_lower/{variant.rs, struct.rs, or.rs, range.rs, literal.rs}` + un `mod.rs` de wiring rendrait chaque forme autonome et faciliterait F1/F2. Non bloquant ; à planifier si le module continue de croître (les payloads d'enum, F1, vont l'alourdir).

---

### F11 — [S4] Commentaire « Stage 1 is tag-only » contredit le code juste en dessous
**Fichier :** `pattern_lower.rs:159`

> « Stage 1 is tag-only: a payload-binding variant pattern is rejected. »

Faux dans l'état courant : `convert_variant_pattern` **supporte** les payload-bindings via `bind_payload_locals` (227, 239-269) et renvoie un `EnumVariant { bindings }` non vide. Marqueur temporel/process implicite (« Stage 1 ») proscrit par CONV-031, et description fausse de l'état courant. Idem la doublure « declare Symbol + push HirLocal » entre la branche `Binding` (`50-66`) et `bind_payload_locals` (`251-266`) mériterait un helper `declare_local(ctx, name, ty, span) -> LocalId` (dédup CONV — voir Doublons).
**Fix :** supprimer la phrase « Stage 1 is tag-only » ; décrire le support payload réel.

---

## Doublons

| # | Motif dupliqué | Sites | Action |
|---|---|---|---|
| D1 | Lookup `program.types.iter().find(== id).and_then(Enum)` | `mod.rs:194-205`, `pattern_lower.rs:174-194` | helper `enum_def(ctx, ty) -> Option<&[HirEnumVariant]>` (F6) |
| D2 | « `alloc_local_id` + `scope.declare(Symbol{Local,…})` + `current_locals.push(HirLocal{…,..Default})` » | branche `Binding` `pattern_lower.rs:50-66` **et** `bind_payload_locals` `251-266` | helper `declare_local(ctx, name, ty, mutability, span) -> LocalId` |
| D3 | Descente récursive sur `HirPattern::Or` (agrégation) | `pattern_is_irrefutable:146-149`, `collect_covered_variants:229-233`, `collect_bool_literals:244-248` | `fold_or` générique ou centralisation du verdict (F9) |
| D4 | `Unsupported(pat_msg::VARIANT)` renvoyé sur 4 chemins d'échec distincts | `convert_variant_pattern` (169, 198, 213, 225) | acceptable (placeholder codegen, le vrai diagnostic est émis via `ctx.err` spécifique) — pas d'action, noté pour traçabilité |

---

## Fichiers trop longs / découpage

| Fichier | Total | Prod (hors tests) | Cap CONV-017 | Verdict |
|---|---|---|---|---|
| `match_expr/pattern_lower.rs` | 501 | ~364 | ≤450 prod | **OK** (sous le cap) — mais multi-responsabilité, candidat à split par taxonomie (F10) |
| `match_expr/mod.rs` | 409 | ~252 | ≤450 prod | **OK** — orchestrateur + exhaustivité cohérents, pas de split nécessaire |
| `match_type.rs` | 185 | ~108 | ≤450 prod | OK |
| `catch_expr.rs` | 308 | ~210 | ≤450 prod | OK |
| `lambda.rs` | 238 | ~120 | ≤450 prod | OK |

La consigne « pattern_lower 501 / mod 409 → split » comptait les **lignes totales** ; en lignes de production (tests exclus, conformément à CONV-017) **aucun fichier ne viole le cap**. Le split de `pattern_lower.rs` reste recommandé pour la *cohésion* (CONV-018, soft), pas pour la taille.

---

## Centralisation / SSOT

- **Messages de diagnostic : conforme.** Tous via `error::msg::pattern::*` (constantes `NULL_ON_NON_NULLABLE`, `FLOAT_LITERAL`, `STRING_LITERAL`, `VARIANT`, `STRUCT_*`, `OR_BINDING`, `RANGE_*`) et `SemanticError::*` factories. Aucun `format!` multi-ligne au site (CONV-008 OK), aucun `{:?}` de type dans un message (CONV-009 OK ; les `pretty_type` sont utilisés partout : `mod.rs:75/110/119`, `pattern_lower.rs:81/196/293`).
- **`peel_user_id`** est déjà partagé (`pub(super)`, réutilisé par `mod.rs`) — bon. À étendre en helper de **résolution d'enum** (D1/F6) pour fermer le dernier point de duplication structurelle.
- **Contrat « sema decides »** : discriminant (`v.discriminant`), `variant_index`, et indices de champ (`(u32, LocalId)`) sont **stampés** dans `HirPattern::EnumVariant` / `Struct` — codegen lit, ne re-dérive pas. Aucune fonction `fn(&HirExpr)->fact` ici. CONV-001 respecté.
- **Pas de hardcoding de seuils / labels / symboles ABI** dans le périmètre (sema pur, pas de surface codegen).

---

## Synthèse priorisée

1. **F1 (S2→S1) — or-pattern à binding imbriqué accepté.** Trou de soundness/mémoire : `Some(x) | None` lie `x` partiellement → lecture non initialisée (pointeur garbage = segfault potentiel). Garde-fou `convert_or_pattern` trop superficiel (`pattern_lower.rs:322-337`). **À corriger en priorité** avant tout élargissement des or-patterns ; ajouter un `compile_fail`.
2. **F2 (S2) — variant d'enum nu = binding catch-all.** `match c { Red => …, Green => … }` traite `Red` comme un binding irréfutable et flague `Green` unreachable ; le chemin « bare Red » documenté (`pattern_lower.rs:155-156`) est mort. Décider parser-vs-sema et router vers `convert_variant_pattern`.
3. **F3 (S2) — type du match figé sur arm[0].** Ordre-dépendance du typage + poison par `Error`. Choisir le premier arm non-`Error`, viser un LUB ; tracer dans `remaining.md`.
4. **F4/F5/F11 (S3-S4) — docs périmées (3 sites).** `mod.rs:2-10` (« AST verbatim, no HirPattern » — faux), `pattern.rs:5-9/89-94` (variant/or/range « Unsupported » — faux), `pattern_lower.rs:159` (« Stage 1 tag-only » — faux). Corriger dans le même commit que tout changement de comportement (CONV-035/031).
5. **F6/F7/D1/D2 (S3) — factorisations.** Helper `enum_def` (dédup + accès indexé) et helper `declare_local` (dédup binding/payload).
6. **F8 (S3) — `field_tys[i]` brut.** Robustifier en `zip`/`.get(i)` (panic latent si l'invariant d'arité bouge).
7. **F9/F10 (S4) — exhaustivité scindée + split par taxonomie.** Cosmétique/lisibilité ; non bloquant.

**Aucune régression du contrat de tests :** les samples et invariants doivent rester verts ; les fixes F1/F2 ajoutent des `compile_fail`/changements de classification à valider explicitement (CONV-034).
