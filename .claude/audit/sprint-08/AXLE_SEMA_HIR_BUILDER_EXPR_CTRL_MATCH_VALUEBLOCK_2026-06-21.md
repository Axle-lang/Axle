# Audit sprint-08 — `axle_sema::hir_builder::expr::ctrl` (+ `ctrl/match_expr`)

> **Re-vérification 2026-07-04 (HEAD ad2658d1).** Les 5 findings sont **RÉSOLUS**.
> Statut détaillé + preuves fichier:ligne sous chaque finding. Seul complément
> apporté ce jour : les deux tests d'erreur `convert_struct_pattern` encore
> manquants (reliquat du Finding 4), ajoutés dans `pattern_lower.rs`.

**Thématique** : lowering AST→HIR des expressions de contrôle de flot —
block-expr / ternary / async-block (`ctrl/mod.rs`), inline-catch
(`ctrl/catch_expr.rs`), lambda (`ctrl/lambda.rs`), match-expr et
pattern-lowering (`ctrl/match_expr/{mod,pattern_lower}.rs`). Focus
demandé : blocs en **position valeur** (corps d'arm de match, corps de
lambda, block-expr), nettoyage mémoire dans les bras, recherche d'une
fuite / double-décrément dans un bras et d'un `If` vestigial jamais
produit.

**Sévérité dominante** : S3/S4 — aucun défaut de sûreté mémoire dans le
périmètre. Le périmètre est globalement **sain** : la gestion mémoire
(refcount / drop) n'est pas faite ici mais par les passes
`hir_checks::ownership` + codegen ; ces fichiers ne font que construire
la forme HIR et déclarer les locaux liés. La discipline de scope
(`with_scope` par bras / par lambda) est correcte et le court-circuit
`HirType::Error` empêche les cascades de diagnostics.

**Risque de régression des corrections proposées** : très faible. Tout
ce qui suit est iso-sémantique (documentation, exhaustivité de match
côté analyse, centralisation de littéraux, durcissement d'asserts de
test). Aucun changement de comportement observable du compilateur.

---

## Constat préalable — sûreté mémoire dans les bras : RAS, et pourquoi

Le prompt demande de traquer fuite / double-décrément / use-after-free
dans un bras de match ou de catch. **Ces fichiers ne contiennent aucune
opération mémoire** : pas de `unsafe`, pas de deref, pas de cast de
pointeur, pas d'alloc/free, pas de refcount. Le lowering :

- construit des nœuds HIR (`HirExprKind::Match/Ternary/Block/Lambda`) ;
- déclare des locaux liés (`AstPattern::Binding`, payload de variant,
  `__catch_tmp`, `__catch_exc`) en les poussant dans
  `ctx.fn_ctx.current_locals` — **non scopés volontairement** : codegen
  alloue un slot par local sur toute la fonction, c'est l'invariant
  attendu (`match_expr/mod.rs:41-46`, `pattern_lower.rs:49-55` /
  `210-216`, `catch_expr.rs:126-133`).

Le drop / dec de fin de portée des bras est inséré en aval (ownership +
codegen). Une fuite ou un double-dec se manifesterait là, pas ici. La
seule chose que ces fichiers doivent garantir pour la sûreté aval, c'est
que **chaque binder est bien enregistré exactement une fois** dans
`current_locals` — ce qui est le cas, sur chaque chemin, via un
`alloc_local_id()` frais suivi d'un unique `push`. Pas de double-push,
pas de push manquant. **Sain.**

`catch_expr` mérite une mention : il désugare `body catch e { h }` en
`{ let __catch_tmp:T; try {__catch_tmp=body} catch e {__catch_tmp=h}; __catch_tmp }`
(`catch_expr.rs:36-121`). Le temp est `init: None` et assigné sur les
deux bras. La sûreté mémoire de ce motif (zero-init du slot, dec de fin
de portée d'un `T` possédé non encore assigné si `body` jette avant
l'assignation) **dépend entièrement de la machinerie try/catch +
var-decl réutilisée**, pas de code propre à `catch_expr`. C'est le
design revendiqué (« no new HIR variant and no codegen »). Si le motif
manuel équivalent est sûr, le désugarage l'est aussi. Aucun défaut
introduit ici — juste une dépendance à signaler (voir Finding 5).

---

## Findings

### 1. `HirExprKind::If` est un variant d'expression vestigial — jamais produit en production (S3) — **RÉSOLU (2026-07-04)**

> **Résolution (option préférée : suppression du variant).** `HirExprKind::If`
> n'existe plus : `grep HirExprKind::If` sur tout `crates/` = 0 occurrence
> (retiré par le refactor « flat `HirExprKind` + per-family projection views »,
> commit `b396dabb`). Le `//!` de `ctrl/mod.rs:7-10` documente le contrat
> (« there is no expression-level `If` variant ; every conditional value is a
> `Ternary` ») et le test `test_ternary_lowers_to_ternary_variant_not_if`
> (`ctrl/mod.rs:187-191`) le verrouille. Texte d'origine conservé ci-dessous.

**Le fait.** Le ternary lowering produit toujours `HirExprKind::Ternary`
(`ctrl/mod.rs:75-83`) :

```rust
ctx.make_expr(span, ty, HirExprKind::Ternary(HirConditional { … }))
```

Une recherche exhaustive sur tout le dépôt montre que
`HirExprKind::If(…)` **n'est construit nulle part en code de
production** — ni dans le hir_builder, ni ailleurs dans `axle_sema`. Les
seules constructions sont :
- `axle_codegen/src/hir_codegen/expr/control.rs:222` — dans un `#[test]`
  (`if_as_expression_returns_phi`) ;
et les seuls usages restants sont des bras de walker / dispatcher /
predicate qui le traitent comme un alias de `Ternary` :
`axle_codegen/.../expr/dispatcher.rs:58` (`HirExprKind::If(c) => lower_diamond(...)`,
identique au bras `Ternary` ligne 55), `visit.rs:305`,
`visit_mut.rs:288`, `control_flow.rs:186`, `predicates.rs:142/227/298`,
`family.rs:105`, `project.rs:93`, plus les analyses sema
(`index_signedness/nonneg.rs:194`, `loop_unroll/random_access.rs:176`,
`double_await.rs:166`, `ownership/flow/walk/expr.rs:140`).

L'`if` *statement* utilise `HirStmtKind::If`, et l'`if` en position
expression passe par le ternary → `HirExprKind::Ternary`. Le variant
*expression* `If` n'a donc aucun producteur.

**Pourquoi c'est un risque ou un bug.** Un variant d'enum jamais produit
mais matché partout est une **dette d'état illégal représentable** : il
double la surface de `Ternary` sans la justifier, force chaque nouveau
walker/predicate à se souvenir d'écrire `If(c) | Ternary(c)` (oublier la
moitié = bug silencieux d'analyse), et son unique couverture de test vit
côté codegen avec un `Span::dummy()` — c.-à-d. qu'on teste un chemin que
le front-end ne génère jamais. Ce n'est pas un crash, mais c'est
exactement le genre de « fait dérivé / forme au mauvais endroit » que la
constitution cherche à éliminer.

**Correction/durcissement proposé (iso-sémantique).** Hors de mon
périmètre d'écriture (le variant vit dans `axle_hir`, le dispatcher dans
`axle_codegen`), donc à porter par `@architect` + `@dev`. Deux options
iso-sémantiques :
- (préféré) **Supprimer `HirExprKind::If`** : fusionner son unique bras
  de dispatch dans `Ternary`, retirer le test codegen redondant, et
  laisser l'exhaustivité Rust prouver mécaniquement qu'aucun chemin ne
  le construisait. Réduit la surface d'un variant et supprime ~10 bras
  `If(c) | Ternary(c)`.
- (a minima) **Documenter** dans le `//!` de `ctrl/mod.rs` que le
  lowering n'émet jamais `If` (le `if`-expr passe par `Ternary`), pour
  qu'un futur lecteur ne croie pas à un oubli de producteur.

Le `ctrl/mod.rs` étant le site naturel de la décision, j'y ajoute (si
souhaité) la note de doc ; la suppression du variant est un ticket
`@architect` distinct.

---

### 2. Or-pattern avec branche wildcard non reconnu comme irréfutable → exhaustivité sur-stricte (S4) — **RÉSOLU (2026-07-04)**

> **Résolution.** Le helper proposé a été implémenté tel quel :
> `pattern_is_irrefutable` (`match_expr/mod.rs:146-149`) descend dans les `Or`,
> et il est employé dans **les deux** consommateurs — `check_arm_reachability`
> (`match_expr/mod.rs:135`) et `is_match_exhaustive` (`match_expr/mod.rs:166-167`).
> Verrouillé par le test `or_pattern_with_wildcard_branch_is_irrefutable`
> (`match_expr/mod.rs:372-395` : `1 | _` irréfutable + exhaustif, or-pattern de
> littéraux resté réfutable). Le sample `compile_pass/match_or_wildcard_total.axle`
> suggéré n'a pas été créé — le comportement est verrouillé au niveau unitaire ;
> reliquat optionnel pour `@tests`. Texte d'origine conservé ci-dessous.

**Le fait.** `convert_or_pattern` (`pattern_lower.rs:273-288`) rejette une
branche `Binding` mais accepte une branche `Wildcard`. Un motif
`1 | _` lowering donne `HirPattern::Or([IntLiteral(1), Wildcard])`.
Côté exhaustivité (`match_expr/mod.rs:155-159`),
`is_match_exhaustive` teste l'irréfutabilité via
`arm.pattern.matches_any()`, qui (`axle_hir/pattern.rs:90-92`) ne
reconnaît que `Wildcard | Binding(_)` **au niveau racine** — pas un `Or`
contenant un `Wildcard`.

```rust
pub fn matches_any(&self) -> bool {
    matches!(self, HirPattern::Wildcard | HirPattern::Binding(_))
}
```

Conséquence : `match x { 1 | _ => … }` est jugé **non exhaustif** et
émet `match_not_exhaustive` alors qu'il couvre tout.

**Pourquoi c'est un risque ou un bug.** C'est un faux négatif
d'exhaustivité : conservateur (il sur-rapporte, ne masque rien, ne
crashe pas), donc S4 et non S2. Mais c'est un diagnostic incorrect que
l'utilisateur ne peut pas « réparer » sans réécrire un code pourtant
total. Latent : aujourd'hui peu de monde écrit `1 | _`, mais le cas est
représentable.

**Correction/durcissement proposé (iso-sémantique).** Ne pas toucher
`matches_any` (c'est une primitive racine, son contrat est correct).
Étendre la *seule* logique d'exhaustivité, dans `match_expr/mod.rs`, avec
un helper local descendant dans les `Or` :

```rust
/// Un motif est irréfutable s'il matche tout : wildcard / binding
/// racine, ou un Or dont au moins une branche est irréfutable.
fn pattern_is_irrefutable(pat: &HirPattern) -> bool {
    pat.matches_any()
        || matches!(pat, HirPattern::Or(b) if b.iter().any(pattern_is_irrefutable))
}
```

et l'employer dans `is_match_exhaustive` (closure `irrefutable`) **et**
dans `check_arm_reachability` (ligne 135) pour que la détection de bras
mort reste cohérente. Iso-sémantique : élargit la preuve d'exhaustivité
à un cas aujourd'hui sur-rejeté, sans changer aucun cas vert/rouge
existant des samples (aucun sample n'utilise `lit | _`). À valider par
`@tests` avec un nouveau `compile_pass` `match_or_wildcard_total.axle`.

---

### 3. Littéraux de noms synthétiques en dur dans `catch_expr` (S3, CONV-005/008) — **RÉSOLU (2026-07-04)**

> **Résolution.** Les deux `const` locaux proposés existent —
> `CATCH_TMP_NAME` / `CATCH_EXC_NAME` (`catch_expr.rs:45,47`) — et sont
> réutilisés à tous les sites (`:68,:72,:96`). `"Exception"` passe désormais
> par la constante partagée `axle_common::lang::exception_name::BASE`
> (`catch_expr.rs:87`), la même que les lowerings `try`/`throw`.
> Texte d'origine conservé ci-dessous.

**Le fait.** `catch_expr.rs` matérialise plusieurs identifiants
synthétiques en littéraux inline :

```rust
push_local(ctx, tmp, "__catch_tmp", result_ty.clone(), span);          // :53
name: "__catch_tmp".to_string(),                                       // :57
let exc_name = binding.clone().unwrap_or_else(|| "__catch_exc".to_string()); // :78
&AxleType::Named { name: "Exception".to_string(), … }                  // :71
```

`"__catch_tmp"` apparaît deux fois (lignes 53 et 57). `"Exception"` est
le nom de classe runtime du registre d'exceptions, partagé avec les
lowerings `try`/`throw`.

**Pourquoi c'est un risque ou un bug.** Drift channel (CONV-005/008) : le
nom de slot répété peut diverger à une frappe près ; `"Exception"` est un
symbole partagé entre `catch_expr`, `try`, `throw` et le runtime — un
renommage doit se propager mécaniquement, pas par grep. Aucun bug
fonctionnel aujourd'hui (les deux occurrences de `__catch_tmp` sont
identiques), mais c'est exactement le motif que la constitution
centralise.

**Correction/durcissement proposé (iso-sémantique).**
- Introduire deux `const` locaux en tête de `catch_expr.rs` —
  `const CATCH_TMP_NAME: &str = "__catch_tmp";`,
  `const CATCH_EXC_NAME: &str = "__catch_exc";` — et les réutiliser aux
  lignes 53/57/78. (Le slot temp utilise *un seul* nom : minimal et
  local, pas besoin de remonter en `axle_common`.)
- Pour `"Exception"` : vérifier s'il existe déjà une constante de nom de
  classe d'exception partagée par les lowerings `try`/`throw` (chercher
  côté `hir_builder::stmt::exceptions` / `axle_common`). Si oui,
  l'employer ici ; sinon, la créer une fois et la partager. Iso-sémantique
  pur (mêmes chaînes émises).

---

### 4. Lacunes de tests unitaires ciblées (S3, CONV-032/033) — **RÉSOLU (2026-07-04)**

> **Résolution.** Toute la liste proposée est livrée :
> - `ctrl/mod.rs` : `test_ternary_non_bool_condition_errors` (`:196`),
>   `test_ternary_branch_type_mismatch_errors` (`:206`),
>   `test_block_expr_inherits_trailing_result_type` (`:121`).
> - `catch_expr.rs` : module `#[cfg(test)]` complet (`:199-297`) —
>   `catch_expr_desugars_to_block_of_decl_and_trycatch`,
>   `catch_expr_handler_type_mismatch_errors`, `catch_expr_handler_no_value_errors`,
>   `catch_expr_terminating_handler_needs_no_assign`.
> - `match_expr/mod.rs` : `test_match_unreachable_arm_after_wildcard_errors`
>   (`:401`), `test_match_arm_type_mismatch_errors` (`:431`),
>   `test_match_enum_missing_variant_named` (`:463`, enum enregistré via
>   `program.push_type`).
> - `pattern_lower.rs` : `variant_pattern_arity_mismatch_errors` (`:415`),
>   `variant_pattern_unknown_variant_errors` (`:429`),
>   `null_pattern_on_non_nullable_errors` (`:442`),
>   `range_pattern_non_numeric_bound_unsupported` (`:456`).
> - Reliquat (cité dans le fait, absent de HEAD) comblé ce jour :
>   `struct_pattern_unknown_type_errors` + `struct_pattern_scrutinee_type_mismatch_errors`
>   ajoutés à `pattern_lower.rs` (2026-07-04). Texte d'origine conservé ci-dessous.

**Le fait.** La couverture est correcte sur les chemins nominaux mais des
branches d'erreur précises du périmètre ne sont testées par **aucun test
unitaire** dans ces fichiers :

- `ctrl/mod.rs` — `ternary` : **aucun** test du cas d'erreur
  `ternary_cond_not_bool` ni `ternary_branch_mismatch`. Les tests
  ne couvrent que le happy path (`ternary_takes_then_branch_type:149`).
  Viole CONV-033 (« au moins un cas d'erreur par unité »).
- `ctrl/mod.rs` — `block_expr` avec **résultat trailing typé** (seul le
  cas vide → `Unit` est testé, ligne 104) : le chemin
  `hb.result → ty hérité` (le cœur de la « position valeur ») n'a pas de
  garde unitaire propre côté `block_expr` (il l'a côté `async_block` et
  `lambda`, mais pas pour le block-expr nu).
- `catch_expr.rs` — **aucun test unitaire** dans le fichier (ni happy
  path ni `catch_expr_type_mismatch` / `catch_expr_no_value`). La logique
  de désugarage (deux assignations du temp, finalize_handler,
  block_terminates) n'est validée qu'en bout de chaîne par les samples.
- `match_expr/mod.rs` — pas de test de `check_arm_reachability`
  (`unreachable_match_arm`), de `match_arm_mismatch`, ni de la branche
  `missing_enum_variants` (exhaustivité enum nommant les variants
  manquants).
- `pattern_lower.rs` — pas de test de `convert_variant_pattern`
  (arité, variant inconnu, payload), ni du rejet
  `null_pattern_on_non_nullable`, ni de `convert_struct_pattern`
  (type inconnu / mismatch / champ inconnu), ni de `convert_range_pattern`
  (borne non numérique → `Unsupported`).

**Pourquoi c'est un risque ou un bug.** Une régression sur un diagnostic
(p.ex. `ternary` cessant de vérifier le bool de la condition, ou
`finalize_handler` cessant d'émettre `catch_expr_no_value`) passerait les
tests unitaires sans broncher ; seul un sample e2e l'attraperait, plus
tard et moins précisément. CONV-032/033 exige happy path **et** ≥1 cas
d'erreur par unité.

**Correction/durcissement proposé (iso-sémantique).** Ajouter, sans
toucher au code de production :
- `mod.rs` : `test_ternary_non_bool_condition_errors`,
  `test_ternary_branch_type_mismatch_errors`,
  `test_block_expr_inherits_trailing_result_type`.
- `catch_expr.rs` : module `#[cfg(test)]` couvrant le désugarage nominal
  (vérifier la forme `Block{stmts:[VariableDecl, TryCatch], result:Local(tmp)}`),
  `test_catch_expr_handler_type_mismatch_errors`,
  `test_catch_expr_handler_no_value_errors`,
  `test_catch_expr_terminating_handler_needs_no_assign`.
- `match_expr/mod.rs` : `test_match_unreachable_arm_after_wildcard_errors`,
  `test_match_arm_type_mismatch_errors`,
  `test_match_enum_missing_variant_named` (si l'infra de test peut
  enregistrer un enum dans `ctx.program.types`).
- `pattern_lower.rs` : `test_variant_pattern_arity_mismatch_errors`,
  `test_variant_pattern_unknown_variant_errors`,
  `test_null_pattern_on_non_nullable_errors`,
  `test_range_pattern_non_numeric_bound_unsupported`.

Confier à `@tests`. Aucun risque de régression (ajout pur).

---

### 5. Dépendance non documentée de `catch_expr` à la sûreté mémoire du motif try/catch + temp `init:None` (S4) — **RÉSOLU (2026-07-04)**

> **Résolution.** Le `//!` de `catch_expr.rs:19-26` porte l'invariant proposé,
> mot pour mot dans l'esprit : « Memory-safety invariant : `__catch_tmp` is
> declared `init: None` … the safety of an owned / refcounted `T` … rests
> entirely on the reused var-decl + try/catch machinery — this desugaring adds
> no memory management of its own. Any change that drops the separate `let` …
> must preserve that guarantee. » Texte d'origine conservé ci-dessous.

**Le fait.** `catch_expr` (`catch_expr.rs:52-63`) crée
`__catch_tmp : T` avec `init: None` puis compte sur les assignations des
deux bras pour le peupler avant le read trailing
(`tail = Local(tmp)`, ligne 111). Si `T` est un type **possédé /
refcompté** et que `<body>` jette **avant** d'avoir assigné le temp, le
slot reste non assigné ; la sûreté (zero-init + dec de fin de portée
gardé, pas de dec d'un slot jamais assigné) repose intégralement sur la
machinerie try/catch + var-decl réutilisée, hors de ces fichiers.

**Pourquoi c'est un risque ou un bug.** Aucun bug *dans ce fichier* —
c'est le design « zéro nouveau codegen » et il est correct tant que le
motif manuel équivalent l'est. Mais le `//!` du module ne mentionne pas
cette dépendance critique : un futur lecteur pourrait modifier le
désugarage (p.ex. retirer le `let` séparé au profit d'une init directe)
sans réaliser qu'il s'appuie sur le zero-init/drop-guard du back-end pour
le chemin « body jette avant assignation ».

**Correction/durcissement proposé (iso-sémantique).** Étoffer le `//!` de
`catch_expr.rs` d'une ligne d'invariant intemporel : *« le temp est
`init:None` et peuplé par les deux bras ; sur le chemin où `<body>` jette
avant son assignation, la sûreté du slot possédé repose sur le
zero-init + drop-guard de la machinerie var-decl/try-catch — ce
désugarage n'ajoute aucune gestion mémoire propre. »* Pure
documentation. (Vérification croisée de la machinerie sous-jacente :
ticket `@bug-hunter` séparé, hors périmètre.)

---

## Points sains explicitement vérifiés (anti-« correction » destructrice)

- **Discipline de scope** : `with_scope` (lower_ctx.rs:222-233) pousse/pop
  les 4 scopes (name, bounds, null, type) symétriquement ; chaque bras de
  match et chaque lambda y est enveloppé → pas de fuite de binding d'un
  bras à l'autre (`match_expr/mod.rs:41`, `lambda.rs:31`,
  `catch_expr.rs:80`). **Ne pas « simplifier ».**
- **Enregistrement des locaux** : chaque binder fait exactement un
  `alloc_local_id()` + un `push` dans `current_locals` (non scopé,
  intentionnel). Pas de double-push, pas d'oubli. Sûr pour l'insertion de
  drop en aval.
- **Court-circuit `Error`** : `is_assignable_in` retourne `true` dès que
  `from` ou `to` est `HirType::Error` (assignability/rules.rs:28-30) →
  les boucles de comparaison de bras (`match_expr/mod.rs:73-79`,
  `finalize_handler:161-162`) ne cascadent pas sur une erreur amont. Le
  guard non-bool laisse passer `HirType::Error` silencieusement
  (`match_expr/mod.rs:51`) — correct.
- **`convert_variant_pattern`** : l'accès `field_tys[i]` dans
  `bind_payload_locals` est gardé par le check d'arité préalable
  (`pattern_lower.rs:168-177`) → pas d'index out-of-bounds. Le snapshot
  immutable de l'enum est droppé avant tout `ctx.err` (`&mut`) — pas de
  conflit d'emprunt (pattern_lower.rs:125-150).
- **`null` pattern** : rejeté statiquement sur scrutinee non-`Nullable`
  (E0001, pattern_lower.rs:69-72) plutôt que de laisser codegen émettre un
  `is_null` qui ne peut pas tirer. Bonne décision « sema décide ».
- **Pas de panic-family / unwrap masquant une erreur** dans le
  périmètre : le seul `unwrap_or(name)` (pattern_lower.rs:153,
  `rsplit("::").next()`) est infaillible (`rsplit` rend toujours ≥1
  élément). Les `panic!` présents sont tous dans des `#[cfg(test)]`.
- **Exhaustivité des `match` du périmètre** : `convert_pattern`
  (pattern_lower.rs:37-93) couvre les 6 variants d'`AstPattern` sans `_`.
  Les `_ =>` résiduels (`collect_covered_variants:223`,
  `collect_bool_literals:239`, `peel_user_id:102`,
  `convert_pattern`'s `AstKind` literal arm:79) sont des helpers
  d'analyse sur `HirPattern`/`HirType`/`AstKind`, pas des dispatchers
  codegen — hors champ CONV-003.
- **Tailles de fichier** : tous ≤ 372 lignes (test inclus), bien sous le
  cap CONV-017 de 450 lignes prod. Aucun split nécessaire.
- **Doc `//!` de module** : présente sur les 5 fichiers, situe le rôle
  pipeline. (Manque seulement la précision des findings 1 et 5.)

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Type | Statut 2026-07-04 |
|---|---------|---------------|----------|------|--------|
| 1 | `HirExprKind::If` variant d'expression vestigial, jamais produit en prod | `ctrl/mod.rs:75` (producteur Ternary) ; usages globaux | S3 | dette / état illégal représentable | **RÉSOLU** — variant supprimé (0 occurrence) ; `//!` `ctrl/mod.rs:7-10` |
| 2 | Or-pattern `lit \| _` non reconnu irréfutable → exhaustivité sur-stricte | `match_expr/mod.rs:135,156` + `pattern_lower.rs:273` | S4 | bug logique conservateur | **RÉSOLU** — `pattern_is_irrefutable` (`match_expr/mod.rs:146-149`) + test `:372` |
| 3 | Noms synthétiques (`__catch_tmp`, `Exception`) en dur, dupliqués | `catch_expr.rs:53,57,71,78` | S3 | SSOT (CONV-005/008) | **RÉSOLU** — `CATCH_TMP_NAME`/`CATCH_EXC_NAME` (`:45,:47`) + `exception_name::BASE` (`:87`) |
| 4 | Lacunes de tests : cas d'erreur de ternary / catch / match / patterns | `ctrl/mod.rs`, `catch_expr.rs`, `match_expr/*` | S3 | dette de test (CONV-032/033) | **RÉSOLU** — toute la liste livrée ; tests struct-pattern complétés 2026-07-04 |
| 5 | Dépendance non documentée au zero-init/drop-guard du temp `init:None` | `catch_expr.rs:52-63` (`//!`) | S4 | doc d'invariant | **RÉSOLU** — invariant documenté (`catch_expr.rs:19-26`) |

**Sûreté mémoire / pointeurs** : aucun finding S1/S2. Le périmètre ne
contient aucune opération mémoire ; la sûreté des bras dépend de passes
aval, et l'enregistrement des locaux liés y est correct (un push unique
par binder, scope symétrique). Aucune fuite, double-décrément ou
use-after-free identifiable dans ces fichiers.
