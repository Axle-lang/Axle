# Audit sprint-08 — `axle_sema::hir_builder::stmt` (lowering des statements)

**Périmètre** : `crates/axle_sema/src/hir_builder/stmt/` — `mod.rs`, `block.rs`,
`var_decl.rs`, `return_stmt.rs`, `if_stmt.rs`, `loops.rs`, `exceptions.rs`,
`misc.rs`.
**Thématique** : conversion AST `StatementKind` → HIR `HirStmtKind`
(let/var, return, defer, unsafe, boucles, throw/try, free, super, synchronized).
**Sévérité dominante** : S3 (dette structurelle — duplication d'un triplet de
narrowing dispersé). **Aucun S1, aucun S2.**
**Risque de régression d'une correction** : FAIBLE. Le finding principal est
une extraction de helper iso-sémantique ; les autres sont cosmétiques.

---

## Verdict mémoire / sûreté (axe prioritaire)

**RAS — aucune merde mémoire dans ce périmètre.** Ce dossier est de la
construction d'arbre HIR pure : aucun `unsafe`, aucun deref/cast pointeur,
aucune arithmétique d'allocation, aucun refcount. Tous les accès indexés sur
les tables du programme passent par `.get(...)` + `let-else`/`if let`, jamais
`[idx]` :

- `misc.rs:114` `ctx.program.functions.get(base_ctor.0 as usize)` → `let-else`.
- `misc.rs:154` `ctx.program.types.get(current_class.0 as usize)` → `let-else`.
- `misc.rs:184` `ctx.program.types.get(c.0 as usize).and_then(...)`.
- `misc.rs:175` `method_tables.get(&c)` puis `.and_then(|v| v.first())`.

Le seul calcul arithmétique « à risque » (`hi + 1` pour une range inclusive
dans `loops.rs:224`) est **déjà gardé** par `checked_add(1)` avec retour propre
sur dépassement (`loops.rs:226-229`) — exemplaire. Tous les `unwrap/expect/
panic!` du périmètre sont confinés dans des modules `#[cfg(test)]` (vérifié par
grep : 0 occurrence hors test) → CONV-021/023 verts.

Le dispatcher `convert_statement` (`mod.rs:27`) est **exhaustif** sur
`StatementKind` et `DeclarationKind` (aucun bras `_`) → un futur variant
cassera la compilation au lieu d'être silencieusement ignoré (esprit
CONV-003). C'est exactement ce qu'on veut ; ne pas y toucher.

---

## Findings

### 1. Le triplet « push 3 frames / propagate×3 / pop 3 frames » est dupliqué 4 fois, dispersé et désynchronisé de `with_scope`

**Le fait.** Le même motif de narrowing par condition est recopié à la main
dans `if_stmt.rs` (deux fois : then + else) et `loops.rs` (`while_stmt`,
`for_loop`). Extrait (`if_stmt.rs:32-41`) :

```rust
ctx.fn_ctx.bounds_scope.push();
ctx.fn_ctx.null_scope.push();
ctx.fn_ctx.type_scope.push();
propagate::propagate_from_condition(&cond, &mut ctx.fn_ctx.bounds_scope);
crate::hir_builder::null_propagate::propagate_from_condition(&cond, &mut ctx.fn_ctx.null_scope);
crate::hir_builder::type_propagate::propagate_from_condition(&cond, &mut ctx.fn_ctx.type_scope);
let then_hir = block::convert(ctx, then_block);
ctx.fn_ctx.type_scope.pop();
ctx.fn_ctx.null_scope.pop();
ctx.fn_ctx.bounds_scope.pop();
```

et le même bloc, avec `propagate_from_negated_condition`, en `if_stmt.rs:47-63`,
puis `while_stmt` (`loops.rs:62-71`) et `for_loop` (`loops.rs:140-150`).
À comparer avec `ctx/lower_ctx.rs:222-233` `with_scope`, qui pousse/restaure
**quatre** frames (`scope` + `bounds_scope` + `null_scope` + `type_scope`).

**Pourquoi c'est un risque ou un bug.** Trois problèmes cumulés :

1. **Désynchronisation latente.** `with_scope` gère 4 frames ; les sites
   manuels en gèrent 3 (ils délèguent le `scope` à `block::convert`). Le jour
   où un 5ᵉ scope de narrowing est ajouté (ou l'ordre push/pop change), il faut
   le répercuter sur **5 sites + `with_scope`** à la main. Un oubli sur un seul
   site déséquilibre une pile de frames → diagnostics de bounds/null/type
   appliqués au mauvais niveau (faux négatif silencieux sur un `arr[i]`
   hors-borne, ou narrowing `non-null` qui fuit dans le scope parent). C'est
   précisément la classe de bug « invariant supposé mais non centralisé ».
2. **Trois chemins d'import verbeux** (`crate::hir_builder::null_propagate::`,
   `type_propagate::`) recopiés littéralement, fragiles au renommage.
3. **Asymétrie de lecture** : un relecteur doit vérifier à la main que chaque
   `push` a son `pop` dans l'ordre miroir, sur 4 sites.

À ce jour les 4 sites **sont équilibrés** (vérifié manuellement, et gardé par
les tests `*_preserves_bounds_scope_depth` / `*_balanced`) — donc **pas de bug
actif**, c'est de la dette qui arme le pistolet.

**Correction / durcissement proposé (iso-sémantique).** Introduire un helper
RAII-like sur `LowerCtx`, au même endroit que `with_scope`, portant l'état dans
`self` :

```rust
/// Lower `f` under the guard `cond` narrowed into fresh bounds/null/type
/// frames. `negated = true` propagates the negation (the else side).
/// The `scope` frame is intentionally left to the inner block, mirroring
/// the manual sites this replaces.
pub(crate) fn with_narrowed_guard<R>(
    &mut self,
    cond: &HirExpr,
    negated: bool,
    f: impl FnOnce(&mut LowerCtx) -> R,
) -> R {
    self.fn_ctx.bounds_scope.push();
    self.fn_ctx.null_scope.push();
    self.fn_ctx.type_scope.push();
    if negated {
        propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.bounds_scope);
        null_propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.null_scope);
        type_propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.type_scope);
    } else {
        propagate::propagate_from_condition(cond, &mut self.fn_ctx.bounds_scope);
        null_propagate::propagate_from_condition(cond, &mut self.fn_ctx.null_scope);
        type_propagate::propagate_from_condition(cond, &mut self.fn_ctx.type_scope);
    }
    let r = f(self);
    self.fn_ctx.type_scope.pop();
    self.fn_ctx.null_scope.pop();
    self.fn_ctx.bounds_scope.pop();
    r
}
```

Les 4 sites deviennent une seule ligne :
`let then_hir = ctx.with_narrowed_guard(&cond, false, |ctx| block::convert(ctx, then_block));`.
L'ordre push/pop et les 3 propagations sont alors **garantis identiques** sur
tous les sites par construction, et un futur scope s'ajoute en **un seul
endroit**, à côté de `with_scope`. Comportement observable inchangé.

**Sévérité : S3.**

---

### 2. `for_loop` propage dans `null_scope`/`type_scope` mais ne lit que `with_scope` — vérifier que `with_scope` ouvre bien les 4 frames (il le fait)

**Le fait.** `for_loop` (`loops.rs:127-153`) enveloppe init + cond + update +
body dans `ctx.with_scope(...)` puis, **à l'intérieur**, propage la condition
dans `bounds_scope`, `null_scope` ET `type_scope` (`loops.rs:140-149`). La
correction du narrowing dépend donc du fait que `with_scope` ait poussé un
frame *frais* pour chacun de ces trois scopes avant la propagation.

**Pourquoi c'est un risque ou un bug.** C'est **correct aujourd'hui** :
`with_scope` (`ctx/lower_ctx.rs:223-226`) pousse les 4 frames. Mais le couplage
est implicite : si quelqu'un « optimisait » un jour `with_scope` pour ne plus
pousser `null_scope`/`type_scope` (par exemple en pensant qu'ils ne servent que
dans `if`), `for_loop` propagerait dans le frame du *parent*, et le narrowing
de la garde fuirait après la boucle (faux non-null / faux narrowing de type sur
du code situé après le `for`). Couplage non documenté entre deux fichiers.

**Correction / durcissement proposé (iso-sémantique).** Adopter le helper du
finding #1 : `for_loop` n'utiliserait plus `with_scope` + propagation manuelle,
mais `with_scope` pour le `scope` partagé init/body (nécessaire car init et
body partagent la portée) **et** `with_narrowed_guard` pour le sous-bloc body.
À défaut d'extraction, ajouter un commentaire `//` sur `with_scope` documentant
que `for_loop`/`for_of` dépendent du push des frames null/type. Aucun changement
de comportement.

**Sévérité : S4.**

---

### 3. `do_while` pousse un frame `bounds_scope` mort (redondant avec celui de `block::convert`)

**Le fait.** `do_while` (`loops.rs:99-101`) :

```rust
ctx.fn_ctx.bounds_scope.push();
let body_hir = block::convert(ctx, body);
ctx.fn_ctx.bounds_scope.pop();
```

Le commentaire (`loops.rs:97-98`) justifie ce push par « still gives nested
constructs a fresh frame to push onto ». Or `block::convert` appelle
`ctx.with_scope(...)` (`block.rs:29`), qui pousse **déjà** un frame
`bounds_scope` (+ scope/null/type) frais pour le corps.

**Pourquoi c'est un risque ou un bug.** Pas de bug (la pile reste équilibrée),
mais :
- Le frame manuel est **vide** (aucune propagation n'y est faite — c'est
  l'intention pour do-while) et **inutile** : le corps a déjà le sien via
  `block::convert`. Un construct imbriqué (`if` dans le corps) pousse sur le
  frame du *block*, pas sur celui-ci.
- Le commentaire est donc **trompeur** : il décrit une raison d'être
  (« donner un frame aux constructs imbriqués ») qui est en réalité assurée par
  `block::convert`, pas par ce push.
- Asymétrie gratuite avec `while_stmt` (qui pousse bounds+null+type) sans que
  la différence soit motivée par autre chose que « do-while ne propage pas ».

**Correction / durcissement proposé (iso-sémantique).** Supprimer les deux
lignes `bounds_scope.push()/pop()` de `do_while` et lower directement le corps :
`let body_hir = block::convert(ctx, body);`. Le frame du corps reste fourni par
`block::convert`. Si on tient à conserver une frontière de bounds explicite
au-dessus du corps (cohérence visuelle avec `while_stmt`), garder le push mais
**corriger le commentaire** pour dire la vérité (« frontière de bounds vide :
do-while ne propage pas la garde sur la 1ʳᵉ itération »). Comportement inchangé
dans les deux cas (frame vide = no-op).

**Sévérité : S4.**

---

### 4. `free(...)` ancre son diagnostic sur le span du *statement* au lieu du span de l'opérande (asymétrie avec `throw`)

**Le fait.** Dans `misc.rs:45-48` :

```rust
if !matches!(v.ty, HirType::Error) && !v.ty.is_freeable() {
    let found = ctx.pretty_type(&v.ty);
    ctx.err(SemanticError::free_not_pointer(&found, span)); // span = statement entier
}
```

`span` est le span du `free(...)` complet (paramètre de la fonction). Le
diagnostic jumeau `throw` (`exceptions.rs:36-39`) pointe, lui, sur `v.span`
(l'opérande fautif) :

```rust
ctx.err(SemanticError::throw_not_throwable(&found, v.span));
```

**Pourquoi c'est un risque ou un bug.** Pas un bug de compilation, mais une
**incohérence de qualité de diagnostic** : pour `free(x)` où `x` est un entier,
ariadne souligne tout `free(x)` au lieu de souligner `x`. Sur une ligne
`free(compute() + 1)` le carret est moins précis que celui de `throw`, qui
suit la convention « pointer l'expression fautive » (CONV-024 : un vrai span,
le bon).

**Correction / durcissement proposé (iso-sémantique).** Aligner sur `throw` :
passer `v.span` au lieu de `span`.

```rust
ctx.err(SemanticError::free_not_pointer(&found, v.span));
```

Le message E0001 et le texte sont identiques (factory `error::msg::flow.rs:56`)
— seul le label se resserre sur l'opérande. Aucun test de samples ne dépend de
la *position* exacte du carret (`compile_fail` compare le code d'erreur), donc
iso-sémantique vis-à-vis du contrat de tests.

**Sévérité : S4.**

---

### 5. Lacunes de couverture de tests sur deux chemins d'erreur de `misc.rs` (`free` non-pointeur, `super` hors méthode)

**Le fait.** Les tests de `misc.rs` (`misc.rs:195-234`) couvrent les happy
paths : `synchronized_with_lock`, `free_wraps_expression` (opérande entier,
mais **n'assert pas** le diagnostic), `super_call_forwards_args`. Aucun test ne
vérifie :
- que `free(entier)` **émet** `free_not_pointer` (le test existant ignore
  `ctx.errors`) ;
- que `super(...)` hors classe émet `super_call_outside_method`
  (`misc.rs:59-66`) ;
- le chemin arité-mismatch de `super_arg_check` (`misc.rs:122-129`).

À comparer avec `exceptions.rs:257-268` qui, lui, teste explicitement
`throw_primitive_emits_diagnostic` (happy + cas d'erreur).

**Pourquoi c'est un risque ou un bug.** CONV-032/033 : chaque unité doit
couvrir le chemin nominal **et au moins un cas d'erreur**. Ici les gardes
sema de `misc.rs` (qui existent précisément pour transformer un futur
`internal_err` de codegen en E0001 propre) n'ont **aucun filet** : une
régression qui supprimerait la garde `is_freeable` ou `current_class.is_none()`
passerait les tests verts, et l'erreur ressortirait en trace codegen interne
(exactement ce que la garde voulait éviter).

**Correction / durcissement proposé (iso-sémantique).** Ajouter (tests
uniquement, aucun code de prod touché) :
- `free_non_pointer_emits_diagnostic` : `free(IntLiteral)` → `ctx.errors`
  contient un message « pointer-like ».
- `super_call_outside_method_emits_diagnostic` : `super_call` sur un
  `LowerCtx::new()` (pas de `current_class`) → erreur « free function ».

**Sévérité : S3.**

---

### 6. `let x : T;` sans initialiseur ne passe aucun contrôle d'assignation définie (note d'info, hors périmètre de correction)

**Le fait.** Dans `var_decl.rs:64-75`, quand `declared.is_some()` mais
`init == None` (`let x : i32;`), aucun `check_assignability`/
`check_const_overflow` ne tourne (logique correcte : rien à vérifier), et le
local est poussé avec son type mais sans valeur. Aucune passe de
*definite-assignment* n'est déclenchée ici.

**Pourquoi c'est un risque ou un bug.** Lire `x` avant une affectation
ultérieure produirait un slot non initialisé. Ce n'est **pas** la
responsabilité de ce fichier (la construction HIR ne fait pas l'analyse de
flot ; c'est une passe `hir_analyses`/`hir_passes` séparée). Je le consigne
seulement pour traçabilité : si une telle passe existe, elle doit consommer
ces locals ; si elle n'existe pas, c'est un trou de langage à suivre dans
`remaining.md`, pas un correctif local.

**Correction / durcissement proposé.** Aucune action dans ce périmètre.
Vérifier l'existence d'une passe definite-assignment en aval ; sinon ouvrir
un item de roadmap. **Ne rien changer ici** (le faire ici violerait
« sema décide via une passe stampée, pas dans le lowerer »).

**Sévérité : S4 (info).**

---

## Ce qui est SAIN (à ne pas « corriger »)

Pour éviter toute correction destructrice, voici ce qui est délibérément
correct dans ce périmètre :

- **Dispatcher exhaustif** (`mod.rs:27`, `mod.rs:127`) — aucun bras `_`. Garder.
- **`uses_exceptions` armé sur les 3 chemins exception** (`throw`,
  `try_catch`, `try_resources`) — gate prologue correct. Garder.
- **`checked_add` sur la borne inclusive** (`loops.rs:226`) — anti-overflow
  exemplaire. Garder.
- **`static_array_count` ne stamp que pour un littéral `n >= 0`**
  (`var_decl.rs:151-156`) — fall-through propre sur les comptes runtime. Garder.
- **Recouvrement post-erreur** : `throw new X()` redondant
  (`exceptions.rs:57-61`) et déclarations imbriquées interdites
  (`mod.rs:127-136`) produisent un placeholder `Error` et continuent le
  lowering — un seul compile surface tous les diagnostics. Garder.
- **`lower_nested_function`** : RAII `LowerFnCtx`, `drop(nested)` explicite,
  `push_function` + ré-enregistrement dans `functions_by_name`. Snapshot/restore
  du contexte parent correct. Garder.
- **Diagnostics centralisés** : tous via `SemanticError::*` factories
  (`error::msg::flow.rs`), aucun `format!` multi-ligne inline, aucun
  `{:?}` sur un type (CONV-008/009 verts). Garder.
- **Span typés réels partout** (jamais `Span::dummy()` en prod). Garder.
- **`..Default::default()` sur les `HirLocal`** (`var_decl.rs:104`,
  `exceptions.rs:179`/`222`) — conforme à l'esprit CONV-026. Garder.
- Les champs `arena_per_iteration: false` / `unroll_directive: Inherit` posés
  explicitement sur chaque loop : **légitimes** — ces structs ne dérivent pas
  `Default` (champs body/condition non-Default), et ce sont des champs peuplés
  plus tard par `analysis::loop_shape`. Ne PAS tenter un `..Default::default()`.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Régression si corrigé | Action |
|---|---------|---------------|----------|------------------------|--------|
| 1 | Triplet push/propagate×3/pop dupliqué 4× et désync de `with_scope` | `if_stmt.rs:32-63`, `loops.rs:62-71`/`140-150` | **S3** | Faible | Extraire `LowerCtx::with_narrowed_guard(cond, negated, f)` |
| 5 | Gardes `free`/`super` de `misc.rs` sans test de cas d'erreur | `misc.rs:195-234` | **S3** | Nulle (tests) | Ajouter 2 tests `*_emits_diagnostic` |
| 2 | `for_loop` dépend implicitement des frames null/type de `with_scope` | `loops.rs:127-150` | **S4** | Faible | Helper #1 ou commentaire sur `with_scope` |
| 3 | `do_while` pousse un frame `bounds_scope` mort + commentaire trompeur | `loops.rs:99-101` | **S4** | Nulle | Supprimer le push ou corriger le commentaire |
| 4 | `free` souligne le statement entier au lieu de l'opérande | `misc.rs:47` | **S4** | Nulle | `span` → `v.span` (aligner sur `throw`) |
| 6 | `let x:T;` sans definite-assignment (hors périmètre) | `var_decl.rs:64-75` | **S4** | — | Vérifier passe aval ; ne rien changer ici |

**Conclusion.** Périmètre sain et discipliné : zéro problème de sûreté mémoire,
zéro panique de prod, dispatcher exhaustif, diagnostics centralisés. La seule
dette réelle est la **duplication du triplet de narrowing** (finding #1), dont
la correction est un helper iso-sémantique qui supprime aussi le couplage
implicite des findings #2/#3. Les findings #4/#5 sont de la finition de qualité
(span + couverture de tests). Aucune correction proposée ne change un seul
comportement observable ni ne touche aux samples / invariants.
