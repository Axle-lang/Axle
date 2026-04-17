# RAPPORT DE RÉARCHITECTURE — `axle_sema` & `axle_codegen`

> **Statut** : critique — l'architecture actuelle est encore expérimentale et structurellement bug-prone.
> **Portée** : `crates/axle_sema`, `crates/axle_codegen`, et le contrat `axle_ast ↔ axle_sema ↔ axle_codegen`.
> **Objectif** : éliminer les classes entières de bugs plutôt que les corriger un par un.
>
> Ce document est organisé en quatre parties :
>
> 1. **Diagnostic** — l'intégralité des problèmes identifiés, classés par sévérité.
> 2. **Architecture cible** — schémas ASCII, responsabilités, contrats entre modules.
> 3. **Plan algorithmique** — arbre d'appel complet, chaque cas traité, aucune place à l'imprévu.
> 4. **Plan de migration** — étapes incrémentales préservant les tests existants.

---

## TABLE DES MATIÈRES

1. [Synthèse exécutive](#1-synthèse-exécutive)
2. [Diagnostic détaillé](#2-diagnostic-détaillé)
   - 2.1. [Problèmes structurels — architecture](#21-problèmes-structurels--architecture)
   - 2.2. [Problèmes algorithmiques — les passes](#22-problèmes-algorithmiques--les-passes)
   - 2.3. [Problèmes de spans](#23-problèmes-de-spans)
   - 2.4. [Problèmes de mémoire / ownership / pointeurs](#24-problèmes-de-mémoire--ownership--pointeurs)
   - 2.5. [Problèmes de workflow / contrat sema→codegen](#25-problèmes-de-workflow--contrat-semacodegen)
   - 2.6. [Problèmes de clean-code / lisibilité / dette technique](#26-problèmes-de-clean-code--lisibilité--dette-technique)
3. [Architecture cible](#3-architecture-cible)
   - 3.1. [Vue macro — pipeline complet](#31-vue-macro--pipeline-complet)
   - 3.2. [Séparation `axle_ast` ↔ `axle_hir` ↔ `axle_mir`](#32-séparation-axle_ast--axle_hir--axle_mir)
   - 3.3. [Organisation interne du sema](#33-organisation-interne-du-sema)
   - 3.4. [Organisation interne du codegen](#34-organisation-interne-du-codegen)
   - 3.5. [Le `AstVisitor` — unique walker générique](#35-le-astvisitor--unique-walker-générique)
4. [Nouveau système de spans](#4-nouveau-système-de-spans)
5. [Plan algorithmique complet](#5-plan-algorithmique-complet)
   - 5.1. [Arbre d'appel du sema](#51-arbre-dappel-du-sema)
   - 5.2. [Arbre d'appel du codegen](#52-arbre-dappel-du-codegen)
   - 5.3. [Tables d'exhaustivité (chaque cas traité)](#53-tables-dexhaustivité-chaque-cas-traité)
6. [Contrats invariants et vérifications](#6-contrats-invariants-et-vérifications)
7. [Plan de migration](#7-plan-de-migration)
8. [Annexes](#8-annexes)

---

## 1. Synthèse exécutive

Après lecture intégrale de la codebase (sema 369K, codegen 386K, AST 168K, docs
`.claude/docs/`), le diagnostic est sans ambiguïté :

> **L'architecture actuelle laisse la place aux bugs parce que les responsabilités
> sont mélangées, chaque passe reconstruit son propre walker d'AST à la main, et
> le contrat entre sema et codegen est partiel — les deux modules recalculent
> les mêmes choses à partir des mêmes données.**

Les cinq dettes structurelles fondamentales sont :

| # | Dette                                               | Impact actuel                                   | Solution cible                                        |
|---|-----------------------------------------------------|-------------------------------------------------|-------------------------------------------------------|
| 1 | **Pass 2 et Pass 3 walkent l'AST deux fois**        | Scopes dupliqués, symboles re-définis, dérive silencieuse | Une seule passe de type checking produisant un HIR typé |
| 2 | **6 walkers d'AST hand-roll indépendants**          | Chacun oublie des cas (TryCatch, Sync, Lambda…) | Un unique `AstVisitor` générique, chaque passe implémente les hooks qui l'intéressent |
| 3 | **Spans = `(u32,u32)` sans `SourceId`**             | `span_shift.rs` fragile, `u32::MAX` sentinelle, collisions multi-fichier | `SourceId + ByteRange` + `Option<Span>` pour synthétiques |
| 4 | **L'AST est muté par sema** (`resolved_type`, `ArenaAllocate`, `RefcountInc/Dec`) | Frontière AST/IR floue, `program.clone()` à chaque run | HIR séparé, immutable — AST reste ce que le parser produit |
| 5 | **Ownership/allocation non implémentée**            | `storage_strategy.rs` = MVP "tout Heap", `move_analysis` sans CFG | Pass dédiée `escape_analysis` + `storage_selection` + `allocation_rewrite`, toutes sur HIR |

Les conséquences observables dans le code :

- **`Pass 4 check_exceptions` est un stub** (`Ok(())` vide), mais la codebase maintient
  `throw_ctx_stack` pour contourner la future Pass 4. Dead state.
- **`Pass 6 verify_invariants`** liste 10 variantes d'`ExpressionKind` qu'elle
  *tolère* comme `Inferred` (`NullLiteral | Lambda | Match | Spawn | Await | AsyncBlock
  | IndexAccess | FunctionCall | MethodCall | ScopedPath | TupleInit | Identifier`).
  La moitié de l'AST est un trou noir typologique.
- **`Analyzer::analyze` commence par `let mut program = program.clone();`** — on clone
  tout le programme juste pour pouvoir le muter. Sur un fichier de 10 kLoC c'est
  gratuit, et ça sape le `&Program` du contrat public.
- **`synthesize_class_members` injecte des `FunctionDecl` avec `NodeId::synthetic()`
  et `span = class_span`** pour `self`, et un body partagé avec le constructeur
  original. Si le codegen émet une erreur sur un paramètre `self`, elle pointera
  sur le nom de la classe. Impossible de debug.
- **La règle "string `+` vs arithmetic `+`"** est appliquée deux fois : une fois
  dans `sema/type_infer.rs::dispatch_binary` (vers `expr_string_concat`) et une
  fois dans `codegen/ir/operators.rs::codegen_binary_op` (check matches!
  `AxleType::String`). Les deux chemins peuvent diverger.
- **Le trait `AstVisitor`** existe dans `axle_ast/src/visitor/` avec 4 fichiers,
  mais **n'est utilisé nulle part hors des tests** du crate `axle_ast`.
- **Le contrat `TypedProgram`** est trois HashMaps détachés : `CallGraph`,
  `FieldResolution`, `OwnershipMap`, tous keyés par `NodeId`. Le codegen doit
  faire du lookup sur 3 maps pour chaque expression. Si une entrée manque,
  codegen panique en `Internal` — pas de garantie de complétude.
- **`get_expr_type` du codegen** a des *fallbacks* pour couvrir les cas où sema
  n'a pas walkée l'expression (constructors synthétiques). L'AST contient
  donc des expressions non-typées que codegen doit re-typer. C'est le contrat
  inverse de ce qui est souhaité.

La suite du document détaille ces points et propose une architecture qui rend la
plupart de ces bugs **structurellement impossibles**.

---

## 2. Diagnostic détaillé

### 2.1. Problèmes structurels — architecture

#### S1.1 — Pass 2 et Pass 3 dupliquent le walk de l'AST

Dans `crates/axle_sema/src/analyzer/type_check.rs` (Pass 2) et
`crates/axle_sema/src/analyzer/type_walk.rs` (Pass 3), les deux passes
parcourent chaque `Statement` de chaque fonction, ouvrent/ferment des scopes,
définissent (ou re-définissent via `define_if_absent`) les symboles. La logique
diverge par endroits, mais le walk est essentiellement identique.

**Exemple** — pour une déclaration de variable, Pass 2 appelle
`check_variable_decl_stmt → resolve_variable_type → define_variable_symbol`.
Puis Pass 3 refait `infer_statement_types → VariableDecl branch → infer_expr_type
+ symbol_table.define(...)`. Le symbole est défini deux fois dans deux
structures de scope différentes. D'où l'existence de `define_if_absent`, qui est
une rustine : elle cache que la topologie des scopes entre Pass 2 et Pass 3
n'est pas la même.

**Symptôme** — un bug dans la topologie des scopes ne produit pas d'erreur,
produit silencieusement un type `Inferred` ou un `undefined variable` aléatoire
selon que Pass 2 ou Pass 3 a trouvé le symbole en premier.

**Cause racine** — le doc `analyzer/README.md` dit littéralement :

> _Scopes are opened via `symbol_table.enter_scope()` but **NEVER closed**. This is
> intentional: Pass 3 re-enters the same scope tree._

Mais **`type_check.rs:86`** contient : `self.symbol_table.exit_scope();`
(function scope fermé). Et `type_check.rs:98`, dans `check_block` :
`self.symbol_table.exit_scope();` (block scope fermé). Le commentaire mentait.
Pass 3 ne retrouve donc **pas** les scopes de Pass 2 et doit tout recréer.

**Conséquence** : `type_walk.rs:241-296` re-définit les symboles de variable
manuellement parce que `lookup_in_current_scope` revient `None`. Tout le
travail de Pass 2 est redondant pour la table des symboles.

#### S1.2 — Le trait `AstVisitor` existe mais n'est utilisé par personne

Le crate `axle_ast` expose un trait `AstVisitor` complet avec 14 méthodes,
et 4 fichiers `walk_declarations.rs` / `walk_expressions.rs` /
`walk_statements.rs` / `walk_program` qui implémentent les descentes par
défaut, testables en isolation.

Au lieu d'utiliser ce trait, chaque passe du sema ré-implémente son propre
match exhaustif sur `StatementKind` et `ExpressionKind`. Dans le codebase on
trouve ainsi **6 walkers indépendants** :

| Fichier                                         | Rôle                         | Walker hand-roll ? |
|-------------------------------------------------|------------------------------|-------------------|
| `sema/analyzer/type_check.rs`                   | Pass 2                       | Oui               |
| `sema/analyzer/type_walk.rs`                    | Pass 3                       | Oui               |
| `sema/analyzer/pass5_ownership/move_analysis.rs`| Pass 5.1 (owned params)      | Oui               |
| `sema/analyzer/pass5_ownership/borrow_check.rs` | Pass 5.2 (mut params)        | Oui               |
| `sema/analyzer/pass5_ownership/storage_strategy.rs`| Pass 5.3 (alloc. strat.)  | Oui               |
| `sema/analyzer/pass6_invariants.rs`             | Pass 6 (debug assertions)    | Oui               |

Chacun traite un sous-ensemble différent des `StatementKind` / `ExpressionKind` :

- `move_analysis::count_in_stmt` ignore `TryCatch`, `TryResources`, `Synchronized`,
  `Unset`, `Break`, `Continue` → un `own<T>` parameter utilisé dans un `try {}`
  n'est pas compté.
- `storage_strategy::visit_stmt` ignore `TryCatch`, `TryResources`, `Synchronized`,
  `Unset`, `Break`, `Continue`, `Free`, `Throw` → un `new X()` à l'intérieur
  d'un `try { ... }` n'a pas de `Storage` décidé.
- `borrow_check::scan_stmt` ignore les mêmes + `TryCatch`.
- `pass6_invariants::verify_stmt` ignore aussi `TryCatch`, `Synchronized`,
  `Unset`, `Break`, `Continue`.

De même pour les expressions : `move_analysis::count_in_expr` ignore
`SafeFieldAccess`, `ScopedPath`, `StructInit`, `TupleInit`, `Lambda`,
`CompoundAssignment`, `PreIncrement/Decrement`, `PostIncrement/Decrement`,
`Await`, `Spawn`, `AsyncBlock`, `StringInterpolation`, `Dereference`,
`AddressOf`, `Malloc`, `RefcountIncrement/Decrement`, `Block`, `Error`…

C'est un nid à bugs : chaque fois qu'on ajoute une variante d'AST (ex: `AsyncBlock`
est récent), il faut la déclarer dans 6 endroits, et si on l'oublie dans un
seul, ça compile mais le comportement est incorrect.

**Rust exhaustivité** : les match utilisent `_ => {}` à la fin, ce qui **coupe**
l'exhaustive match du compilateur. Rust ne peut plus dire "nouvelle variante non
gérée". C'est un `_ catch-all prématuré` interdit par `rules/core.md` §3.3.

#### S1.3 — L'AST est muté par sema (sortie du contrat)

Le doc `04-SEMA.md` § 4 décrit explicitement :

```rust
/// NEW: Ownership & Arena Detection
match alloc_strategy {
    AllocationStrategy::Arena => {
        // Transform to ArenaAllocate for codegen
        expr.kind = ExpressionKind::ArenaAllocate { ... };
    }
    AllocationStrategy::Malloc => { /* Keep as New */ }
}
```

Autrement dit, **sema réécrit l'AST**. Il existe déjà les variantes
`ExpressionKind::ArenaAllocate`, `RefcountIncrement`, `RefcountDecrement` créées
dans ce but. Cette philosophie est **dangereuse** :

- L'AST n'est plus "ce que le parser a vu" ; il devient une IR intermédiaire.
- `program.clone()` est nécessaire à l'entrée de `analyze()` pour pouvoir muter.
- Les outils dérivés (LSP, linter, formatter) qui partagent `axle_ast` ne
  verront plus un AST fidèle à la source.
- La sortie `TypedProgram { program, call_graph, field_resolution, ownership_map }`
  contient un `Program` qui n'est pas l'entrée — rupture de référentialité.
- Les passes ont l'air indépendantes mais mutent un état partagé : ordre de passe
  critique, re-run impossible.

La solution canonique : **un HIR** (High-level IR) typé, produit par sema, que
codegen consomme. Détaillé en §3.2.

#### S1.4 — `program.clone()` à l'entrée d'`analyze()`

```rust
// crates/axle_sema/src/analyzer.rs:273-294
pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
    let mut program = program.clone();
    self.collect_declarations(&program)?;
    self.synthesize_and_register_class_members(&mut program);
    self.check_types(&mut program)?;
    self.infer_types(&mut program)?;
    ...
}
```

L'entrée est prise en `&Program` (contrat : pure, non-mutant), mais la fonction
clone tout dès la première ligne. Cette clone est :

- **coûteuse** — O(taille du programme) à chaque compilation ;
- **invisible** du caller — il ne sait pas qu'il paye ce coût ;
- **symptomatique** — elle cache que le sema mute en réalité l'AST.

Dans l'architecture cible, `analyze()` consomme `Program` (signature `Program →
Hir`) ou produit un nouveau `Hir` sans toucher à l'AST.

#### S1.5 — `TypedProgram` n'est pas un IR, c'est un paquet de HashMaps

```rust
// crates/axle_sema/src/ir/mod.rs:28-37
pub struct TypedProgram {
    pub program: Program,                 // AST muté
    pub call_graph: CallGraph,            // NodeId → ResolvedCallTarget
    pub field_resolution: FieldResolution,// NodeId → ResolvedField
    pub ownership_map: OwnershipMap,      // NodeId → Storage
}
```

C'est **trois maps externes + l'AST muté**. Problèmes :

1. **Complétude non garantie** : si sema oublie d'insérer dans `call_graph`,
   codegen crash avec une erreur `Internal` au lieu d'un diagnostic clair.
2. **Dispersion** : les infos résolues pour une même expression sont éclatées
   entre `expr.resolved_type` (AST) + 3 maps.
3. **Multi-lookup** : chaque call en codegen fait `call_graph.get(expr.id)` ET
   `expr.resolved_type` ET `current_param_types.get(name)` ET
   `scope.lookup_required(name)`. Quatre sources de vérité.
4. **NodeId comme clé** : `NodeId` est un `u32` partagé entre user-written et
   synthetic (`u32::MAX`). Deux nœuds synthétiques ont la même clé. Déjà connu
   dans le code :

   ```rust
   // crates/axle_sema/src/analyzer/synthesize_class_members.rs:117
   // Synthetic decl: NodeId::synthetic + dummy span.
   out.push(Declaration::new(..., NodeId::synthetic()));
   ```

   Si on synthétise deux constructeurs, ils ont la même `NodeId` → insertions
   écrasées dans les maps.

#### S1.6 — `Pass 4 check_exceptions` est un stub, mais `throw_ctx_stack` existe pour la contourner

```rust
// analyzer/exception_check.rs
pub(crate) fn check_exceptions(&mut self, _program: &Program) -> SemanticResult<()> {
    Ok(())
}
```

Et pourtant dans `infer_named_call_expr` (expr_call.rs:137) :

```rust
} else if !self.in_throw_context() {
    Err(vec![SemanticError::undefined_variable(func_name, callee_span)])
} else {
    // In throw context: type-check args but tolerate undefined callee.
    for arg in args { self.infer_expr_type(arg)?; }
    Ok(AxleType::Inferred)
}
```

Donc : on **ne fait pas** la pass 4 ; on insère partout une logique pour
*ignorer* les undefined functions si l'expression est dans un `throw`. C'est un
anti-pattern (suppresseur d'erreur) qui cache un manque.

Dans l'architecture cible, Pass 4 Exception-check est **une vraie passe** qui :
- visite chaque `CallExpr` ;
- vérifie si le callee a un clause `throws X` ;
- vérifie si le site d'appel est dans un `try { ... } catch (X) { ... }` ou
  dans une fonction qui déclare aussi `throws X` ;
- émet `UnhandledException` sinon.

#### S1.7 — `collect_declarations` s'arrête au premier doublon

```rust
// declarations.rs:16-21
pub(crate) fn collect_declarations(&mut self, program: &Program) -> SemanticResult<()> {
    for decl in &program.declarations {
        self.collect_declaration(decl)?;   // ← `?` : arrêt au premier
    }
    Ok(())
}
```

Le doc `04-SEMA.md` dit pourtant "accumulation d'erreurs". Si l'utilisateur a deux
fonctions avec le même nom en haut de son fichier, il voit 1 erreur, corrige,
lance → en voit une 2e, etc. Mauvaise UX.

#### S1.8 — Dépendance `axle_codegen → axle_sema` viole la L1/L2

`axle_codegen/src/codegen.rs:21` :

```rust
use axle_sema::ir::{CallGraph, FieldResolution, OwnershipMap};
```

Et `Cargo.toml` :

```toml
axle_sema = { path = "../axle_sema" }
```

Donc codegen dépend structurellement du sema. Or `CallGraph`, `FieldResolution`,
`OwnershipMap` sont des types de **HIR** logiquement — ils sont le contrat
entre les deux couches. Ils devraient vivre dans un **crate commun** (`axle_hir`
par exemple) dont dépendent *les deux*. Sinon on a couplage en amont.

Extrait du doc officiel `04-SEMA.md` :

> TypedProgram (dans axle_common)

C'est bien le design documenté, mais pas implémenté. Autre dette.

---

### 2.2. Problèmes algorithmiques — les passes

#### S2.1 — Le dispatch des opérateurs binaires est recalculé en codegen

Sema (`type_infer.rs:315-331`) :

```rust
fn dispatch_binary(op: &BinaryOp, left: &AxleType, right: &AxleType, span: Span)
    -> SemanticResult<AxleType>
{
    match op {
        BinaryOp::Add => expr_string_concat::check(left, right, span),  // ← string OU arith
        BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
            => expr_binary_arith::check(left, right, span),
        ...
    }
}
```

Codegen (`operators.rs:23-31`) :

```rust
if matches!(op, BinaryOp::Add)
    && (matches!(left_type, AxleType::String) || matches!(right_type, AxleType::String))
{
    let lhs_str = self.codegen_expr_to_string(left)?;
    let rhs_str = self.codegen_expr_to_string(right)?;
    return self.codegen_string_concat(&lhs_str, &rhs_str);
}
```

La règle « `+` avec au moins un opérande String → concat » est **écrite deux fois**.
Si on ajoute demain `char + char → String` en sema sans mettre à jour codegen,
runtime panic. C'est un point de fragilité identifié par `.claude/rules/core.md`
§1.1 (single source of truth).

**Solution cible** : sema émet dans le HIR une variante **explicite**
`HirExpr::StringConcat { lhs, rhs }` ou `HirExpr::ArithBinary { op, lhs, rhs }`
(pas `HirExpr::Binary` générique). Codegen dispatche sur la variante HIR, pas
sur le type des opérandes.

#### S2.2 — `expr_string_concat::check` est appelé pour **tous** les `+`

Le doc de l'utilisateur dit "string concat d'un côté, binary ops d'un autre".
Aujourd'hui `Add` dispatche en **premier** vers `expr_string_concat::check`, qui
décide en interne si c'est de la concat ou de l'arith. La logique de routage
est inversée.

Correct : `dispatch_binary` doit d'abord **classifier** à partir des types, puis
appeler le bon module. Proposition :

```rust
fn classify_add(left: &Type, right: &Type) -> AddKind {
    if left.is_string() || right.is_string() { AddKind::StringConcat }
    else if left.is_numeric() && right.is_numeric() { AddKind::Arithmetic }
    else { AddKind::Error }
}

match classify_add(lt, rt) {
    AddKind::StringConcat => expr_string_concat::check(...),
    AddKind::Arithmetic => expr_binary_arith::check(...),
    AddKind::Error => Err(invalid_operands_err),
}
```

#### S2.3 — `type_walk.rs` fait du type-checking en plus du walk

Pass 3 s'appelle "type inference walk" mais contient :

- Détection de conditions booléennes sur `while`, `do-while`, `if` : absente.
- Vérification du type du `return` vs signature : non refaite (Pass 2 le fait).
- Vérification des mutabilités : non refaite.

Donc Pass 3 ne vérifie rien. Elle **copie** le comportement de Pass 2 sur le
volet "descendre dans l'AST et appeler `infer_expr_type`" — mais `infer_expr_type`
est **déjà appelée** par Pass 2. Pass 3 n'apporte qu'une chose : remplir
`expr.resolved_type` sur **chaque** expression (pour satisfaire Pass 6).

Le commentaire en tête du fichier le dit sans le dire :

> Walks the entire AST to infer and record types for expressions, **especially
> variable initializers that lack explicit type annotations**.

Autrement dit : Pass 3 existe pour rattraper les expressions que Pass 2 a
laissées sans `resolved_type`. C'est la définition d'une bogue structurelle.

**Solution cible** : une seule passe de type-check. Si on a besoin d'une phase
d'inférence (par ex. contraintes sur `auto`), elle est faite **avant** et
contrainte par le HIR (pas par ré-walk de l'AST).

#### S2.4 — `verify_invariants` (Pass 6) tolère trop de cas

`pass6_invariants.rs:163-177` tolère que `resolved_type == Some(Inferred)` pour :

```
NullLiteral | Lambda | Match | Spawn | Await | AsyncBlock
| IndexAccess | FunctionCall | MethodCall | ScopedPath
| TupleInit | Identifier
```

12 cas. Y compris `Identifier` (qui devrait toujours avoir un type, c'est juste
une variable) et `FunctionCall` (qui devrait avoir un type de retour). Le
commentaire dit "Import symbols carry Inferred" — c'est l'aveu que certaines
analyses sont incomplètes.

Dans l'architecture cible, Pass 6 **n'existe pas** : la construction du HIR
rend un type absent *structurellement* impossible.

```rust
// HIR typé : pas d'Option<Type>
pub struct HirExpr {
    pub id: HirNodeId,
    pub span: Span,
    pub ty: HirType,          // toujours présent — construit pendant le type-check
    pub kind: HirExprKind,
}
```

#### S2.5 — `infer_match_expr`, `infer_ternary_expr`, `infer_array_init_expr` définis dans `pass2_resolution/` mais appelés comme méthodes de `Analyzer`

Ce n'est pas un bug, mais un symptôme d'organisation confuse : le dossier
`pass2_resolution/` contient des modules supposés "un thème = un fichier", mais
plusieurs fichiers (`expr_array_init.rs`, `expr_match.rs`, `expr_ternary.rs`)
déclarent `impl crate::Analyzer { fn infer_xxx(&mut self, ...) { ... } }`,
c'est-à-dire des **méthodes** de `Analyzer` et non des fonctions libres.

Résultat : le thème n'est pas vraiment isolé, il reste couplé à `Analyzer`.
Impossible de tester `expr_match::infer_match` sans construire un `Analyzer`
complet avec symbol table, contexts, etc.

**Solution cible** :

```rust
// pass2_resolution/expr_match.rs
pub fn check_match(
    ctx: &mut SemaCtx,          // contexte restreint passé en argument
    value: &AstExpr,
    arms: &[AstMatchArm],
    span: Span,
) -> SemaResult<HirExpr>
```

Plus de `impl crate::Analyzer` dans les thèmes. Chaque thème est testable en
isolation avec un `SemaCtx` minimal.

#### S2.6 — Déclarations imbriquées (`check_nested_declaration`) : doublonne la Pass 1

Quand une fonction contient une déclaration de fonction, struct ou classe
imbriquée, Pass 2 (`type_check.rs:552-669`) et Pass 3 (`type_walk.rs:347-481`)
**re-implémentent toutes les deux** la logique de `declarations.rs:collect_*`.

Trois copies de la même logique de construction de `SymbolKind::Function` /
`SymbolKind::Struct` / `SymbolKind::Class`, avec des petites divergences
(Pass 2 remplit `interfaces` via `class_symbol.implements`, Pass 3 aussi, OK ;
mais Pass 1 ne traite pas les nested…).

**Solution cible** : un helper `hir::build_function_signature(&AstFunction) →
HirFunctionSig`, réutilisé partout.

---

### 2.3. Problèmes de spans

#### S3.1 — `Span` n'a pas de `SourceId`

```rust
// axle_common/src/span.rs:10-14
pub struct Span {
    pub start: u32,
    pub end: u32,
}
```

Pas de fichier. Pas de module. Résultat : quand on compile un programme qui
importe un autre module, il faut **décaler tous les spans** du module importé
pour que ses octets ne chevauchent pas ceux du fichier principal.

C'est exactement ce que fait `axle_ast/src/span_shift.rs` — **308 lignes** de
code dédiées à visiter chaque variante d'AST et appliquer un offset. Y compris :

```rust
fn shift_lambda_param(param: &mut LambdaParam, offset: u32) {
    // LambdaParam has no span field  ← fonction VIDE
}
```

Pourquoi une fonction vide ? Parce que `LambdaParam` n'a **pas** de `span`
(bug en soi, §S3.4), donc le visitor n'a rien à shifter, mais pour la symétrie
on garde le stub.

Problèmes liés :

- **Bug si un module est > 4 Go** (overflow u32). Peu probable, mais le code
  n'est pas robuste.
- **Erreurs pour l'utilisateur renvoient une position absolue** (`1234..1238`)
  qu'il faut mapper vers `fichier.axle:12:5` côté diagnostic. Logic dupliquée.
- **Fragilité** : toute nouvelle variante d'AST doit être ajoutée à
  `span_shift.rs`. Erreur silencieuse si oubli.

**Solution cible** — §4.

#### S3.2 — `Span::dummy()` utilise `u32::MAX` comme sentinelle

```rust
const SYNTHETIC: u32 = u32::MAX;

pub fn dummy() -> Span {
    Span { start: SYNTHETIC, end: SYNTHETIC }
}
```

Deux problèmes :

1. **Un fichier de 4 Go - 1 octet utilisera `u32::MAX` pour un vrai byte offset**,
   ce qui sera confondu avec "synthetic".
2. **Fonctions affectées** : `is_empty()` retourne `true` pour les dummy spans
   (car `start >= end`), confusion entre "empty range" et "synthetic".

**Solution cible** : `Option<Span>` pour les nœuds synthétiques, pas de
sentinelle numérique.

#### S3.3 — Les nœuds synthétisés par sema héritent d'un span non-pertinent

`synthesize_class_members.rs:100` crée un paramètre `self` avec
`span: class_span`. Si codegen émet un diagnostic sur `self`, l'utilisateur
voit une erreur à la ligne de la `class Point { ... }`. Incompréhensible.

De même pour les constructeurs synthétisés : toute erreur dans le body pointe
sur la classe, pas sur la ligne de code source réel.

**Solution cible** : un nœud synthétique doit porter soit le span du nœud
source dont il est dérivé (pour un `self` : le span du point-virgule du
paramètre, ou le span du constructeur), soit `None` avec un marqueur explicite
`Origin::SynthesizedFrom(HirNodeId)`.

#### S3.4 — Plusieurs nœuds d'AST n'ont pas de `span`

Audit rapide dans `axle_ast` :

- `LambdaParam` : **pas** de `span` (vérifié ligne par ligne).
- `FieldInit` : a un `span`, OK.
- `StringPart::Literal(String)` : **pas** de `span`. La string littérale
  perd sa position.
- Dans une interpolation `"Hello ${name}!"`, les parts `"Hello "` et `"!"` n'ont
  pas de position. Si une erreur y apparaît (ex: escape invalide), impossible
  de la localiser.

**Solution cible** : audit complet, chaque nœud porte un `Span`.

#### S3.5 — `Span` implémente `PartialEq, Eq, Hash` → utilisé comme clé

```rust
pub struct Span { pub start: u32, pub end: u32 }
// impl Hash, Eq, PartialEq
```

Il existait historiquement une `type_map: HashMap<Span, AxleType>` dans sema
(selon le commentaire ligne 1-8 de `type_infer.rs` : "legacy span-keyed
type_map is gone"). Supprimée, mais `Span` reste Hash+Eq pour le reste.

Risque actuel : si quelqu'un, demain, re-crée un `HashMap<Span, T>` pour
quoi que ce soit, **deux spans identiques mais dans deux fichiers différents**
(ex: deux fichiers importés avec offset correct) seront considérés égaux.

**Solution cible** : `Span` ne devrait **pas** impl `Eq/Hash` ; forcer les maps
à utiliser `NodeId` ou une clé plus riche.

---

### 2.4. Problèmes de mémoire / ownership / pointeurs

La spec `ownership/AXLE_COMPLETE_LANGUAGE_SPECIFICATION.md` définit 4 qualificateurs
de paramètres : **Borrowed (défaut)**, **`mut<T>`**, **`own<T>`**, **`shared<T>`**.
Elle définit 3 stratégies d'allocation : **Stack**, **Arena**, **Malloc+Refcount**.

État actuel :

| Aspect                                        | État                        | Source                                        |
|-----------------------------------------------|-----------------------------|-----------------------------------------------|
| `OwnershipKind` parsée par parser             | ✅ OK                      | `axle_ast/declaration.rs`                     |
| `mut<T>` param : vérifier mutation effective  | ⚠️ approximative            | `pass5_ownership/borrow_check.rs`             |
| `own<T>` param : max 1 utilisation            | ⚠️ compte d'identifier      | `pass5_ownership/move_analysis.rs`            |
| `shared<T>` : tracking refcount               | ❌ non implémenté           | —                                             |
| Escape analysis (new → Arena)                 | ❌ MVP = "Heap partout"     | `pass5_ownership/storage_strategy.rs:109`     |
| `new` en scope request → `ArenaAllocate`      | ❌ non implémenté           | —                                             |
| `ArrayList<T>` → `ArrayList<shared<T>>`       | ❌ non implémenté           | —                                             |
| Insertion collection → `RefcountIncrement`    | ❌ non implémenté           | —                                             |
| Suppression collection → `RefcountDecrement`  | ❌ non implémenté           | —                                             |
| Drop-site insertion (cleanup à la sortie)     | ❌ non implémenté           | —                                             |
| `@critical` → Stack                           | ❌ non implémenté           | —                                             |
| `@memory_constrained` → malloc-only           | ❌ non implémenté           | —                                             |

#### S4.1 — `move_analysis` compte les `Identifier`, pas les **vrais usages**

```rust
// move_analysis.rs:155-158
ExpressionKind::Identifier(name) => {
    *counts.entry(name.clone()).or_insert(0) += 1;
}
```

Problèmes :

- **Un identifier dans une position "pattern"** (jamais, car Axle n'a pas encore
  de patterns, mais bon) serait faussement compté.
- **Un `AddressOf(x)`** incrémente le count ; or prendre l'adresse n'est pas
  toujours une consommation.
- **Un `x.method()`** compte `x` une fois ; mais si la méthode prend `self` par
  valeur, c'est une consommation ; si elle prend par `mut<Self>`, ce n'en est
  pas une. `move_analysis` ne fait pas la différence.
- **`x` dans les conditions de `while`** est compté — mais la condition peut
  être évaluée 0 fois ou N fois. Ownership reproche "used N times" alors que
  le code dit "évalue jusqu'à ce que la condition soit false".
- **Un `return x` dans plusieurs branches** (`if a { return x } else { return x }`)
  compte 2, alors qu'une seule branche s'exécute. Sur-détection de bug.

**Solution cible** : analyse basée sur le **CFG (Control-Flow Graph)** du HIR.
Pour chaque variable, calcul des points de *consumption* (move) vs
*borrow* (reference). Si deux consumptions sont sur le même chemin d'exécution,
erreur. Classique, documenté, éprouvé (Rust borrow checker).

#### S4.2 — `borrow_check` scanne "assignment dont le target est l'identifier" — rate les mutations indirectes

```rust
// borrow_check.rs:147-155
match &expr.kind {
    ExpressionKind::Assignment { target, value }
    | ExpressionKind::CompoundAssignment { target, value, .. } => {
        if let ExpressionKind::Identifier(n) = &target.kind {
            mutated.insert(n.clone());
        }
        ...
    }
```

Si le user écrit :

```axle
fn modify(u: mut<User>) {
    u.name = "bob"   // mutation indirecte d'un champ de u
}
```

Alors `target` est `FieldAccess { object: Identifier("u"), field: "name" }`. Le
match `Identifier(n) = target.kind` échoue, donc `u` n'est **pas** marqué comme
muté. La passe émet un warning `mut<> parameter 'u' is never mutated; drop it`.

**Faux positif** direct.

**Solution cible** : walker qui *descend* dans le target d'une assignment et
remonte jusqu'à la variable racine. Opération standard, doit être implémentée
correctement.

#### S4.3 — `storage_strategy` = `Storage::Heap` pour tout

```rust
// storage_strategy.rs:106-115
fn visit_expr(expr: &Expression, map: &mut OwnershipMap) {
    match &expr.kind {
        ExpressionKind::New { args, .. } => {
            // MVP policy: every `new` allocates on the heap.
            map.set_storage(expr.id, Storage::Heap);
            for a in args { visit_expr(a, map); }
        }
        ...
    }
}
```

Donc tout `new X()` est Heap. Aucune escape analysis. Le point de vente du
langage (§AXLE_COMPLETE_LANGUAGE_SPECIFICATION : "7x faster HTTP servers")
repose sur l'arena, et **elle n'existe pas dans le sema actuel**.

**Solution cible** — §3.3 sous-section `pass_memory/` — suite de micro-passes :

```
1. build_cfg_per_function()
2. compute_def_use_chains()
3. escape_analysis()            → EscapeKind { Local, ScopeExits, Stored, Returned }
4. ownership_inference()        → pour chaque var : OwnershipRole { Owned, Borrow, SharedRc }
5. storage_selection()          → Storage { Stack, Arena, Heap }
   • @critical fn + EscapeKind::Local          → Stack
   • @memory_constrained + non-collection      → Heap
   • async request-scope + Local               → Arena
   • stored in collection / returned / shared  → Heap+Refcount
6. rewrite_allocations()        → HIR: New → ArenaNew ou HeapNew explicite
7. insert_refcount_ops()        → insérer RefcountInc/Dec aux bons points
8. insert_drop_sites()          → exit d'un scope, fin de fonction, fin de arena
```

#### S4.4 — Pas de modélisation explicite des pointeurs non-owning

Le type `AxleType::Pointer(Box<AxleType>)` est ambigu :

- Est-ce un pointer owning (équivalent `ptr<T>` malloc'd) ?
- Est-ce un pointer borrow (équivalent `&T` Rust) ?
- Est-ce un pointer shared (refcounted) ?

Aujourd'hui, codegen fait du *pointer-casting* ad-hoc :

```rust
// codegen/ir/expressions.rs:249-260
let llvm_type = if let AxleType::Named { name: type_name, .. } = &resolved_type {
    if self.type_mapper.is_class(type_name) {
        // Class instances are stored as pointers; load the ptr, not the struct
        BasicTypeEnum::PointerType(self.context.ptr_type(AddressSpace::default()))
    } else {
        self.type_mapper.map_type(&resolved_type)?
    }
}
```

Autrement dit : codegen *re-décide* qu'une classe est un pointeur. Si un jour
sema décide qu'un `Named { "Point" }` de la stack est valeur-par-valeur,
codegen continuera à générer du load-pointer → crash mémoire.

**Solution cible** : dans le HIR, le type explicite la forme mémoire :

```rust
pub enum HirType {
    I8, I16, I32, I64, F32, F64, Bool, Char, Unit,
    String,                                   // runtime-managed
    ArenaRef(Box<HirType>, ArenaId),          // pointer into an arena
    HeapOwned(Box<HirType>),                  // malloc'd, owning
    HeapShared(Box<HirType>),                 // malloc'd, refcounted
    Borrow(Box<HirType>),                     // &T, transient
    Array { elem: Box<HirType>, size: ArraySize },
    Tuple(Vec<HirType>),
    Function(FunctionSig),
    Future(Box<HirType>),
    AsyncFuture(Box<HirType>),
    User(StructId),                           // user-defined struct, resolved
    Class(ClassId),                           // user-defined class, resolved
}
```

Codegen lit la variante, émet directement le bon LLVM type. Pas de devinette.

---

### 2.5. Problèmes de workflow / contrat sema→codegen

#### S5.1 — Codegen refait du type-checking

Extrait `codegen.rs:238-279` :

```rust
pub(crate) fn get_expr_type(&self, expr: &Expression) -> Result<AxleType, CodegenError> {
    // 1) Primary: resolved_type on the AST node.
    if let Some(ty) = &expr.resolved_type {
        return Ok(ty.clone());
    }
    // 2) Synthetic-expression fallbacks (constructor bodies, ...).
    if let ExpressionKind::FieldAccess { object, field } = &expr.kind {
        ...
    }
    if let ExpressionKind::IndexAccess { object, .. } = &expr.kind {
        ...
    }
    if let ExpressionKind::This = &expr.kind {
        if let Some(ty) = self.current_param_types.get("self") { return Ok(ty.clone()); }
    }
    if let ExpressionKind::Identifier(name) = &expr.kind {
        if let Some(ty) = self.current_param_types.get(name) { return Ok(ty.clone()); }
    }
    Err(crate::error::type_not_found_err(expr))
}
```

Ce fallback existe parce que sema **ne peut pas** typer les constructors
synthétisés avant que codegen les consume. La frontière est percée.

**Solution cible** : sema synthétise les constructors ET les type-check ET
produit leur HIR. Codegen ne voit que du HIR, pas d'AST brut.

#### S5.2 — Codegen maintient son propre `TypeMapper`, redondant avec `SymbolTable` sema

`codegen/src/types.rs` (21K) est un `TypeMapper<'ctx>` avec HashMap :

```rust
struct_types:   HashMap<String, StructType<'ctx>>
class_flags:    HashMap<String, bool>
field_types:    HashMap<String, Vec<(String, AxleType)>>
```

Exactement les mêmes infos que `SymbolTable::lookup` sur un `SymbolKind::Struct`
ou `SymbolKind::Class`. Deux modèles des mêmes classes.

**Solution cible** : codegen prend en entrée **la table des types résolue par
sema** (`HirTypeEnv`), et construit les LLVM types une seule fois en Pass 1.
La deuxième source n'existe pas.

#### S5.3 — L'ordre Declare types → Declare function sig → Codegen bodies en codegen dépend du retour de sema

`codegen/src/codegen.rs:153-211` :

```rust
pub fn compile(&mut self, program: &Program) -> Result<(), Vec<CodegenError>> {
    // Pass 0: Declare stdlib FFI imports
    // Pass 1: Declare all types
    // Pass 2: Declare all function signatures
    // Pass 3: Generate function bodies
}
```

Mais `program` est pris par `&Program`, alors que sema a muté l'AST. L'ordre
est fragile : si le caller passe l'AST original (non muté), codegen ne verra
pas les `ArenaAllocate`. Le user de la lib doit savoir qu'il faut `let
typed = sema::analyze(...)?; codegen.load_typed_program(&typed);
codegen.compile(&typed.program)?;`.

**Solution cible** :

```rust
pub fn compile(&mut self, hir: &HirProgram) -> Result<Module, Vec<CodegenError>>
```

Une seule entrée, typée, complète. Pas besoin de `load_typed_program` séparé.
Pas de chemin ambigu.

#### S5.4 — `call_graph.get(expr.id).unwrap_or_else(|| name.clone())` dans codegen

```rust
// codegen/ir/expressions.rs:286-294
let resolved_name = self
    .call_graph
    .get(expr.id)
    .map(|target| match target { ... })
    .unwrap_or_else(|| name.clone());
```

Si `call_graph` **n'a pas** d'entrée pour ce call (bug sema), le codegen ignore
silencieusement et utilise le nom brut. Plus grave : si sema insère la
résolution mais avec un mangled name (ex: `Point_new`), codegen fallback sur
`"Point"` → lookup LLVM échoue avec "unknown function".

**Règle cible** : le contrat est *strict*. Une entrée manquante dans le HIR
est une erreur interne *du sema* signalée avant d'atteindre codegen. Codegen
`unwrap`-ratoire *sûr* parce que le HIR garantit la complétude.

---

### 2.6. Problèmes de clean-code / lisibilité / dette technique

#### S6.1 — Fichiers trop longs, responsabilités mélangées

- `sema/analyzer/type_check.rs` : 747 lignes. Fait tout ce qui est "statement
  typechecking" + helpers + `block_has_return` + `if_chain_terminates`.
- `sema/src/tests.rs` : 58 K, tous les tests sema dans un seul fichier.
- `codegen/ir/expressions.rs` : 528 lignes + `operators.rs` 382 lignes +
  `loops.rs` 772 lignes + `structs.rs` 602 lignes.

Violation de `rules/core.md` §5.3 : « Fonctions < 30-40 lignes ».

#### S6.2 — `panic!` dans le sema (`register_builtins`)

```rust
// analyzer.rs:86-92
pub fn new() -> Self {
    let mut symbol_table = SymbolTable::new();
    if let Err(e) = self::builtins::register_builtins(&mut symbol_table) {
        panic!("Failed to register built-in functions: {:?}", e);
    }
    ...
}
```

Violation de `rules/core.md` §2.1 : « Never panic in production ». Le commentaire
justifie "builtin registration must succeed" — mais c'est justement parce qu'on
a conçu `register_builtins` pour pouvoir échouer (retourne `Result`) qu'il faut
le gérer. Si c'était infaillible, la signature devrait l'être aussi (pas de
`Result`). Signature qui ment.

#### S6.3 — Noms de fonctions peu sémantiques / redondants

- `check_types` (Pass 2) et `infer_types` (Pass 3) se ressemblent beaucoup sans
  exprimer la différence.
- `register_function_params` vs `check_unique_param_names` : lisible mais pas
  évident qu'il faut les appeler dans cet ordre.
- `verify_invariants` vs `verify_type_exists` vs `type_exists` : 3 notions
  distinctes, 3 noms similaires.
- `resolve_field_full` vs `infer_field_type` : le deuxième est un wrapper du
  premier mais le nom ne le suggère pas.

#### S6.4 — `unwrap_or_else` masquant des erreurs

```rust
// structs.rs:43
let mangled = mangle_type_name(self.module.get_name().to_str().unwrap_or(""), &s.name);
```

Si le module name n'est pas valide UTF-8, on *silence* l'erreur et on produit un
type avec un préfixe vide. C'est exactement le "silencement d'erreur"
§2.4 de `rules/core.md`.

#### S6.5 — Commentaires "TODO/FIXME/MVP" partout sans tracking

Grep rapide : > 30 `TODO`, > 10 `MVP`, > 15 `FIXME` dans `sema/` et `codegen/`.
Tous sont des dettes. Exemples :

- `codegen/ir/expressions.rs:99` : `// MVP: Same as regular field access (full null safety checking deferred)`
- `codegen/ir/expressions.rs:404` : `// TODO(07-CONCURRENCY.md): Implement async blocks with state machine codegen`
- `sema/analyzer/type_infer.rs:194` : `// TODO(Phase 14 Generics): walk the lambda body and synthesise a Function type`

Chaque `TODO` cache un cas qui ne marche pas. Dans l'architecture cible,
chaque cas non-supporté doit produire une erreur explicite
`CompileError::Unsupported { feature, span }`, pas un comportement muet.

---

*Fin de la partie Diagnostic.*

---

## 3. Architecture cible

### 3.1. Vue macro — pipeline complet

```
                ┌─────────────────────────────────────────────────────┐
                │                  SOURCE FILES                       │
                │       main.axle   +   imports...                    │
                └─────────────────────┬───────────────────────────────┘
                                      │
                         ┌────────────▼─────────────┐
                         │   axle_lexer (tokens)     │
                         └────────────┬─────────────┘
                                      │
                         ┌────────────▼─────────────┐
                         │   axle_parser            │
                         │   → AST (owned tree)     │◄─── SourceMap
                         └────────────┬─────────────┘      (§4)
                                      │
                                      ▼
         ┌────────────────────── axle_ast ─────────────────────────┐
         │  Pure tree of user syntax. IMMUTABLE after parse.       │
         │  Every node has a (SourceId + ByteRange) Span           │
         │  and a NodeId unique within the TU.                     │
         │  NO `resolved_type` field, NO `ArenaAllocate`, NO       │
         │  `RefcountIncrement` — those belong to HIR.             │
         └─────────────────────┬───────────────────────────────────┘
                               │
                               ▼
                ┌──────────────────────────────────┐
                │          axle_sema               │
                │  ┌────────────────────────────┐  │
                │  │ P1  collect_declarations   │  │  accumule erreurs
                │  ├────────────────────────────┤  │
                │  │ P2  resolve_imports        │  │  lit fichiers externes
                │  ├────────────────────────────┤  │
                │  │ P3  synthesize_members     │  │  ctor, dtor, methods
                │  ├────────────────────────────┤  │
                │  │ P4  typecheck → HIR        │  │  un seul walk
                │  ├────────────────────────────┤  │
                │  │ P5  exception_check        │  │  vrai check, pas stub
                │  ├────────────────────────────┤  │
                │  │ P6  memory_analysis        │  │  CFG + escape + storage
                │  └────────────────────────────┘  │
                │              │                   │
                │              ▼                   │
                │     ╔══════════════════╗         │
                │     ║    HirProgram    ║         │
                │     ║   (output typé)  ║         │
                │     ╚══════════════════╝         │
                └──────────────┬───────────────────┘
                               │
                               ▼
         ┌────────────────────── axle_hir ─────────────────────────┐
         │  Typed intermediate representation.                     │
         │  Every HirExpr carries its HirType (no Option).         │
         │  Every call is resolved (HirCallTarget enum).           │
         │  Every alloc has a Storage (Stack/Arena/Heap).          │
         │  Consumed by codegen, safety, and any further pass.     │
         └─────────────────────┬───────────────────────────────────┘
                               │
                               ▼
                ┌──────────────────────────────────┐
                │        axle_codegen              │
                │   HIR → LLVM IR (via inkwell)   │
                │   Stateless re: typing decisions │
                │   (trusts HIR completely)        │
                └──────────────────────────────────┘
                               │
                               ▼
                        LLVM Module
                               │
                               ▼
                        object file → link → exe
```

**Gains structurels** :

- AST reste **immutable** → exposable à LSP, formatter, linter sans surprise.
- HIR est le **contrat explicite** sema/codegen. Complétude garantie par le
  type Rust (pas de `Option<T>` partout).
- Chaque couche dépend seulement de la précédente, unidirectionnellement.

---

### 3.2. Séparation `axle_ast` ↔ `axle_hir` ↔ `axle_mir` (optionnel)

On introduit un nouveau crate `axle_hir` (High-level IR) :

```
crates/
├── axle_ast/       (inchangé: tree du parser, immuable)
├── axle_hir/       (NOUVEAU: typed IR, produit par sema)
├── axle_sema/      (consomme AST, produit HIR)
├── axle_codegen/   (consomme HIR, produit LLVM IR)
```

**Principe du HIR** :

```rust
// axle_hir/src/types.rs
pub enum HirType {
    // Primitifs — pas besoin de HirType::Inferred ou Error
    I8, I16, I32, I64,
    F32, F64,
    Bool, Char, Unit,
    String,
    // Composés avec sémantique mémoire explicite
    ArenaRef(Box<HirType>, ArenaId),
    HeapOwned(Box<HirType>),
    HeapShared(Box<HirType>),
    Borrow(Box<HirType>),
    Array { elem: Box<HirType>, size: ArraySize },
    Tuple(Vec<HirType>),
    Function(FunctionSig),
    Future(Box<HirType>),
    AsyncFuture(Box<HirType>),
    // Références aux types user-defined, résolus
    User(TypeId),  // newtype de u32, clé vers HirTypeEnv
}

pub enum ArraySize {
    Static(u64),
    Dynamic,
}

// axle_hir/src/expr.rs
pub struct HirExpr {
    pub id: HirNodeId,
    pub span: Span,       // Some() ou None si vraiment synthétique sans origine
    pub ty: HirType,      // TOUJOURS présent
    pub kind: HirExprKind,
}

pub enum HirExprKind {
    // Littéraux : un par tyype, pas un seul IntLiteral(i64) ambigu
    IntLiteral(i64),             // classé selon ty (I8..I64)
    FloatLiteral(f64),           // classé selon ty (F32/F64)
    BoolLiteral(bool),
    CharLiteral(char),
    StringLiteral(StringId),     // interned
    NullLiteral(HirType),        // type explicite du null

    // Variables
    Local(LocalId),              // vers une locale (rangé dans HirFunction)
    Param(ParamId),
    Field { receiver: Box<HirExpr>, index: u32, origin: TypeId },
    Index { receiver: Box<HirExpr>, idx: Box<HirExpr> },

    // Opérateurs : plusieurs variantes, pas un `Binary` générique
    ArithBinary { op: ArithOp, lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    CmpBinary   { op: CmpOp,   lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    LogicBinary { op: LogicOp, lhs: Box<HirExpr>, rhs: Box<HirExpr> }, // short-circuit
    BitBinary   { op: BitOp,   lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    RangeBinary { inclusive: bool, lo: Box<HirExpr>, hi: Box<HirExpr> },
    StringConcat { parts: Vec<HirExpr> },       // ← explicite, pas "Add de 2 String"
    Unary       { op: UnaryOp, operand: Box<HirExpr> },

    // Appels : target déjà résolu par sema
    Call { target: HirCallTarget, args: Vec<HirExpr> },

    // Allocation : forme définitive, codegen suit
    StackAlloc  { ty: TypeId, args: Vec<HirExpr> },
    ArenaAlloc  { ty: TypeId, args: Vec<HirExpr>, arena: ArenaId },
    HeapAlloc   { ty: TypeId, args: Vec<HirExpr> },
    MallocArray { elem: HirType, count: Box<HirExpr> },

    // Contrôle de flux
    Block(HirBlock),
    If { cond: Box<HirExpr>, then_expr: Box<HirExpr>, else_expr: Box<HirExpr> },
    Match { scrutinee: Box<HirExpr>, arms: Vec<HirMatchArm> },
    Ternary { cond: Box<HirExpr>, then_expr: Box<HirExpr>, else_expr: Box<HirExpr> },

    // Assignment
    Assign { target: HirLValue, value: Box<HirExpr> },
    Compound { op: ArithOp, target: HirLValue, value: Box<HirExpr> },

    // Memory
    Deref(Box<HirExpr>),
    AddrOf(Box<HirExpr>),
    RefcountInc(Box<HirExpr>),
    RefcountDec(Box<HirExpr>),

    // Cast & check
    Cast { expr: Box<HirExpr>, to: HirType, kind: CastKind },
    TypeCheck { expr: Box<HirExpr>, against: TypeId, negated: bool },

    // Concurrency
    Spawn(Box<HirExpr>),
    AsyncBlock(HirBlock),
    Await { future: Box<HirExpr>, timeout: Option<Box<HirExpr>> },

    // Autres
    Lambda(LambdaId),          // corps stocké séparément dans HirProgram
    This,                      // toujours bien typé après sema
}

pub enum HirLValue {
    Local(LocalId),
    Param(ParamId),
    Field { receiver: Box<HirExpr>, index: u32 },
    Index { receiver: Box<HirExpr>, idx: Box<HirExpr> },
    Deref(Box<HirExpr>),
}

pub enum HirCallTarget {
    Function(FunctionId),           // top-level fn, index dans HirProgram.functions
    Method  { class: TypeId, method: MethodId },
    Builtin(BuiltinId),             // print, println, spawn, ...
    Constructor(TypeId),
    Lambda(LocalId),                // closure captured
    Import(ImportId),               // resolve at link-time
}

pub enum CastKind {
    IntWidening,
    IntTruncation,
    IntToFloat,
    FloatToInt,
    FloatWidening,
    Reinterpret,                    // bitcast
    Upcast,                         // class → parent class
    Downcast,                       // class → child class (runtime check required)
}
```

**Principes** :

1. **Exhaustivité compilable** : si `HirExprKind` ajoute une variante, les match
   partout cassent la compilation jusqu'à ce qu'on la traite.
2. **Complétude typologique** : `ty: HirType` jamais `Option` → pas de `Pass 6`
   de vérification à runtime.
3. **Décisions déjà prises** : `Call.target` est résolu. `StackAlloc` /
   `ArenaAlloc` / `HeapAlloc` sont distincts. Codegen ne re-décide rien.
4. **IDs typés** : `FunctionId`, `TypeId`, `LocalId`, `ParamId` sont des
   newtypes. Pas de `u64` ambigus. Conforme `rules/core.md` §3.1.

---

### 3.3. Organisation interne du sema

```
crates/axle_sema/
├── Cargo.toml
├── src/
│   ├── lib.rs                        # pub fn analyze(program) -> SemaResult<HirProgram>
│   ├── error.rs                      # SemanticError, ErrorCode, kinds
│   ├── sema_ctx.rs                   # SemaCtx : contexte partagé
│   ├── scope.rs                      # ScopeTree + ScopeId (remplace SymbolTable)
│   ├── types/
│   │   ├── mod.rs                    # HirTypeEnv : résolution nom → TypeId
│   │   ├── resolve.rs                # `resolve_type(&AstType) -> HirType`
│   │   ├── compat.rs                 # is_assignable, is_subtype, widening
│   │   └── hash.rs                   # TypeInterner
│   │
│   ├── pass1_declare/
│   │   ├── mod.rs                    # pub fn run(ctx, ast) -> SemaResult<()>
│   │   ├── functions.rs              # collect_function_decl
│   │   ├── structs.rs                # collect_struct_decl
│   │   ├── classes.rs                # collect_class_decl + inheritance graph check
│   │   ├── interfaces.rs             # collect_interface
│   │   ├── enums.rs                  # collect_enum
│   │   ├── aliases.rs                # collect_type_alias
│   │   └── globals.rs                # collect_global_variable
│   │
│   ├── pass2_imports/
│   │   ├── mod.rs                    # pub fn run
│   │   ├── stdlib_loader.rs          # charge fichiers stdlib
│   │   ├── module_merge.rs           # merge imports dans HirProgram (pas de span_shift)
│   │   └── cycle_detect.rs           # detection de cycles d'import
│   │
│   ├── pass3_synthesize/
│   │   ├── mod.rs                    # pub fn run
│   │   ├── constructors.rs           # class ctor → HirFunction
│   │   ├── destructors.rs            # class dtor → HirFunction
│   │   ├── methods.rs                # class method → HirFunction
│   │   └── vtables.rs                # construit les vtables (pour interface dispatch)
│   │
│   ├── pass4_typecheck/
│   │   ├── mod.rs                    # entry : pub fn run(ctx, ast) -> HirProgram
│   │   ├── function.rs               # check_function_body → HirFunction
│   │   ├── block.rs                  # check_block → HirBlock
│   │   ├── stmt/
│   │   │   ├── mod.rs                # dispatcher StatementKind → HirStmt
│   │   │   ├── var_decl.rs
│   │   │   ├── return_stmt.rs
│   │   │   ├── if_stmt.rs
│   │   │   ├── while_stmt.rs
│   │   │   ├── do_while_stmt.rs
│   │   │   ├── for_c_stmt.rs
│   │   │   ├── for_of_stmt.rs
│   │   │   ├── for_in_stmt.rs
│   │   │   ├── switch_stmt.rs
│   │   │   ├── break_continue.rs
│   │   │   ├── throw_stmt.rs
│   │   │   ├── try_catch.rs
│   │   │   ├── try_resources.rs
│   │   │   ├── synchronized.rs
│   │   │   ├── defer_stmt.rs
│   │   │   ├── free_stmt.rs
│   │   │   ├── super_call.rs
│   │   │   └── unset.rs
│   │   └── expr/
│   │       ├── mod.rs                # dispatcher ExpressionKind → HirExpr
│   │       ├── literals.rs           # all numeric/string/bool/char/null
│   │       ├── identifier.rs         # Local / Param / implicit self.field
│   │       ├── this_expr.rs
│   │       ├── arith_binary.rs       # +, -, *, /, %  (numeric only)
│   │       ├── cmp_binary.rs         # ==, !=, <, <=, >, >=
│   │       ├── logic_binary.rs       # &&, ||  (short-circuit, boolean-only)
│   │       ├── bit_binary.rs         # &, |, ^, <<, >>
│   │       ├── range_binary.rs       # ..  et  ..=
│   │       ├── string_concat.rs      # `+` string dispatch     ← SÉPARÉ
│   │       ├── unary.rs              # -, !, ~
│   │       ├── field_access.rs
│   │       ├── safe_field_access.rs
│   │       ├── index_access.rs
│   │       ├── scoped_path.rs        # Enum::Variant
│   │       ├── function_call.rs
│   │       ├── method_call.rs
│   │       ├── new_expr.rs           # allocation policy determined here
│   │       ├── malloc_expr.rs
│   │       ├── struct_init.rs
│   │       ├── array_init.rs
│   │       ├── tuple_init.rs
│   │       ├── string_interp.rs      # StringInterpolation → HirExpr::StringConcat
│   │       ├── lambda.rs
│   │       ├── match_expr.rs
│   │       ├── ternary.rs
│   │       ├── assignment.rs
│   │       ├── compound_assignment.rs
│   │       ├── incdec.rs             # pre/post inc/dec
│   │       ├── cast.rs
│   │       ├── type_check.rs         # `is` / `!is`
│   │       ├── deref.rs              # `*expr`
│   │       ├── addr_of.rs            # `&expr`
│   │       ├── spawn.rs
│   │       ├── async_block.rs
│   │       └── await_expr.rs
│   │
│   ├── pass5_exceptions/
│   │   ├── mod.rs
│   │   ├── throw_flow.rs             # compute l'ensemble des exceptions qui fuient d'un block
│   │   ├── catch_coverage.rs         # check que try/catch capture toutes les exceptions
│   │   └── propagation.rs            # check signature throws X
│   │
│   ├── pass6_memory/
│   │   ├── mod.rs                    # orchestrateur
│   │   ├── cfg/
│   │   │   ├── mod.rs                # pub fn build_cfg(func: &HirFunction) -> Cfg
│   │   │   ├── dominators.rs         # pour analyse SSA-like
│   │   │   └── liveness.rs
│   │   ├── escape_analysis.rs        # quels `new` escape le scope
│   │   ├── ownership_infer.rs        # Borrow / Owned / Shared
│   │   ├── storage_select.rs         # Stack / Arena / Heap
│   │   ├── move_check.rs             # own<T> + assignments en move
│   │   ├── borrow_check.rs           # mut<T> checked via CFG
│   │   ├── refcount_insert.rs        # insère RefcountInc / Dec dans HIR
│   │   └── drop_insert.rs            # insère les drops de fin de scope
│   │
│   └── walkers/
│       ├── mod.rs                    # traits AstVisit, HirVisit
│       ├── ast_visit.rs              # wrapper sur axle_ast::AstVisitor
│       └── hir_visit.rs              # trait HirVisit, hir_walk_*
│
└── tests/                            # tests d'intégration par sujet
    ├── p1_declarations.rs
    ├── p2_imports.rs
    ├── p3_synthesize.rs
    ├── p4_typecheck_expr.rs
    ├── p4_typecheck_stmt.rs
    ├── p5_exceptions.rs
    ├── p6_memory.rs
    └── samples/                      # les programmes Axle de test (inchangés)
```

**Propriétés de cette organisation** :

1. **Un thème = un fichier**. Chaque fichier d'`expr/` fait < 150 lignes
   typiquement. Pas de dépendance entre thèmes (pas de `impl Analyzer` global).
2. **Dispatch central exhaustif**. `expr/mod.rs` contient UN match sur
   `ExpressionKind` qui délègue au bon thème. Si un jour une variante est
   ajoutée dans l'AST, le match force la mise à jour.
3. **Passes numérotées, pas de nesting**. P1 → P2 → P3 → P4 → P5 → P6. Chaque
   passe a une `pub fn run(ctx, input) -> SemaResult<output>` et c'est tout.
4. **SymbolTable remplacée par ScopeTree + HirTypeEnv + LocalEnv**. Trois
   vocabulaires différents pour trois choses différentes :
   - `HirTypeEnv` : les types nommés (Struct, Class, Interface, Enum, Alias)
   - `ScopeTree` : la hiérarchie des scopes imbriqués
   - `LocalEnv` : les locales définies dans la fonction courante

Le multiplexage actuel dans `SymbolTable::SymbolKind` (qui peut être Variable,
Parameter, Function, Struct, Class, Interface, Enum, TypeAlias, Import) est le
symptôme d'un manque de séparation des concerns.

---

### 3.4. Organisation interne du codegen

M�me philosophie, un thème = un fichier, dispatch central :

```
crates/axle_codegen/
├── src/
│   ├── lib.rs                        # pub fn compile(hir, ...) -> Module
│   ├── error.rs
│   ├── cg_ctx.rs                     # CgCtx : builder, module, scopes LLVM
│   ├── types.rs                      # HirType → BasicTypeEnum
│   ├── target.rs                     # TargetSpec
│   ├── scope.rs                      # ScopeStack<LLVM values>
│   │
│   ├── runtime/
│   │   ├── mod.rs
│   │   ├── functions.rs              # declare_runtime_functions
│   │   ├── stdlib_ffi.rs
│   │   └── arena.rs                  # arena_create / arena_alloc / arena_reset
│   │
│   ├── pipeline/
│   │   ├── mod.rs
│   │   ├── p1_declare_types.rs       # HirTypeEnv → LLVM struct types
│   │   ├── p2_declare_funcs.rs       # HirFunction.sig → LLVM FunctionValue
│   │   ├── p3_generate_bodies.rs     # ordonne la codegen des corps
│   │   └── p4_verify.rs              # LLVM module.verify()
│   │
│   ├── emit/
│   │   ├── mod.rs                    # dispatcher
│   │   ├── function.rs               # codegen_function
│   │   ├── block.rs                  # codegen_block
│   │   ├── stmt/                     # 1 file / stmt kind (parallèle à sema)
│   │   │   ├── mod.rs
│   │   │   ├── var_decl.rs
│   │   │   ├── return_stmt.rs
│   │   │   ├── if_stmt.rs
│   │   │   ├── while_stmt.rs
│   │   │   ├── do_while_stmt.rs
│   │   │   ├── for_c_stmt.rs
│   │   │   ├── for_of_stmt.rs
│   │   │   ├── for_in_stmt.rs
│   │   │   ├── switch_stmt.rs
│   │   │   ├── break_continue.rs
│   │   │   ├── throw_stmt.rs
│   │   │   ├── try_catch.rs
│   │   │   ├── try_resources.rs
│   │   │   ├── synchronized.rs
│   │   │   ├── defer_stmt.rs
│   │   │   ├── free_stmt.rs
│   │   │   ├── super_call.rs
│   │   │   └── unset.rs
│   │   └── expr/                     # 1 file / HirExprKind
│   │       ├── mod.rs
│   │       ├── literals.rs
│   │       ├── local.rs              # Local / Param lookup
│   │       ├── arith.rs              # int & float séparés
│   │       ├── cmp.rs
│   │       ├── logic.rs              # short-circuit
│   │       ├── bitwise.rs
│   │       ├── range.rs
│   │       ├── string_concat.rs      # ← distinct, autonome
│   │       ├── unary.rs
│   │       ├── field_access.rs
│   │       ├── index_access.rs
│   │       ├── call.rs
│   │       ├── method_call.rs
│   │       ├── stack_alloc.rs
│   │       ├── arena_alloc.rs
│   │       ├── heap_alloc.rs
│   │       ├── malloc_array.rs
│   │       ├── struct_init.rs
│   │       ├── array_init.rs
│   │       ├── tuple_init.rs
│   │       ├── string_interp.rs      # joint via string_concat
│   │       ├── lambda.rs
│   │       ├── match_expr.rs
│   │       ├── ternary.rs
│   │       ├── assignment.rs
│   │       ├── compound_assignment.rs
│   │       ├── incdec.rs
│   │       ├── cast.rs
│   │       ├── type_check.rs
│   │       ├── deref.rs
│   │       ├── addr_of.rs
│   │       ├── spawn.rs
│   │       ├── async_block.rs
│   │       ├── await_expr.rs
│   │       ├── refcount.rs           # RefcountInc + RefcountDec
│   │       └── this_expr.rs
│   │
│   └── classes/
│       ├── mod.rs
│       ├── vtable_emit.rs            # vtable globales dans LLVM IR
│       ├── ctor_emit.rs              # corps des constructeurs
│       └── dtor_emit.rs              # corps des destructeurs
│
└── tests/
    ├── p1_types.rs
    ├── p2_funcs.rs
    ├── p3_expr_lit.rs
    ├── p3_expr_arith.rs
    ├── p3_stmt_control.rs
    └── samples.rs                    # inchangés
```

**Contrat codegen** : prend `&HirProgram`, **jamais** de `&Program` AST
directement. Plus de `get_expr_type` fallback. Plus de re-typage. Plus de
`call_graph.get(id).unwrap_or_else(...)`.

---

### 3.5. Le `AstVisitor` — unique walker générique

Au lieu que chaque passe ait son propre match exhaustif, **un seul walker est
exposé**, implémenté correctement et exhaustif. Chaque passe implémente un
*trait* restreint au sous-ensemble qui l'intéresse.

#### Deux traits, deux niveaux

```rust
// axle_ast/src/visitor.rs  — pour les analyses qui travaillent sur AST brut
pub trait AstVisit {
    type Error = !;  // ou SemanticError selon l'usage

    fn visit_expr(&mut self, expr: &AstExpr) -> Result<(), Self::Error> {
        walk_expr(self, expr)
    }
    fn visit_stmt(&mut self, stmt: &AstStmt) -> Result<(), Self::Error> {
        walk_stmt(self, stmt)
    }
    // + visit_decl, visit_block, visit_function, ...
}

// axle_hir/src/visitor.rs  — pour les analyses qui travaillent sur HIR
pub trait HirVisit {
    type Error = !;

    fn visit_expr(&mut self, expr: &HirExpr) -> Result<(), Self::Error> {
        walk_hir_expr(self, expr)
    }
    fn visit_stmt(&mut self, stmt: &HirStmt) -> Result<(), Self::Error> {
        walk_hir_stmt(self, stmt)
    }
    // + visit_function, visit_block, visit_lvalue, ...
}
```

Les fonctions libres `walk_expr`, `walk_stmt`, `walk_hir_expr`, etc. sont les
traversées par défaut. Elles font le `match` exhaustif sur les variantes et
appellent récursivement `visitor.visit_*`. Leur implémentation est dans
`axle_ast` / `axle_hir` et **une seule fois**.

**Exemple** — une passe qui compte les `FunctionCall` :

```rust
struct CallCounter { n: u32 }

impl HirVisit for CallCounter {
    fn visit_expr(&mut self, expr: &HirExpr) -> Result<(), !> {
        if matches!(&expr.kind, HirExprKind::Call { .. }) {
            self.n += 1;
        }
        walk_hir_expr(self, expr)   // ← délègue le walk
    }
}
```

Une passe qui **transforme** utilise un `HirVisitMut` symétrique. Proposition :

```rust
pub trait HirVisitMut {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
    }
}
```

#### Gains

- **Exhaustivité structurelle** : si on ajoute une variante dans `HirExprKind`,
  `walk_hir_expr` force la mise à jour et toutes les passes héritent
  automatiquement du comportement "descend dans les sous-exprs".
- **Pas de duplication** : 6 walkers → 1 walker + 6 impls minces.
- **Testabilité** : chaque impl de `HirVisit` est < 50 lignes.
- **Pass 5/6 `move_analysis`, `storage_select`, etc.** deviennent des
  `impl HirVisit for MoveAnalyzer` / `impl HirVisit for StorageSelector`.

---

## 4. Nouveau système de spans

### 4.1. Objectifs

| Besoin                                                 | Solution                                           |
|--------------------------------------------------------|----------------------------------------------------|
| Identifier le fichier                                  | `SourceId` (u16 ou u32)                             |
| Pas de conflits multi-fichier                          | Chaque `Span` porte son `SourceId`                  |
| Pas de `span_shift` fragile                            | Suppression complète de `span_shift.rs`             |
| Synthétique vs non-synthétique clair                   | `Option<Span>` au lieu de `Span::dummy()`           |
| Pas de sentinelle `u32::MAX`                           | Supprimée                                           |
| Trouver la ligne/colonne à partir d'un `Span`          | `SourceMap` avec table d'indexation ligne-début     |
| `Span` non-hashable (évite les maps sur span)          | `#[derive(Clone, Copy)]` seulement, PAS `Hash, Eq`  |

### 4.2. Types

```rust
// axle_common/src/source.rs

/// Identifiant d'un fichier source dans le SourceMap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceId(pub u32);

/// Byte offset à l'intérieur d'UN fichier source.
/// Jamais globalisé, jamais décalé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteOffset(pub u32);

/// Span = source + range d'octets dans CE source.
#[derive(Debug, Clone, Copy)]          // ← PAS Eq/Hash/PartialEq
pub struct Span {
    pub source: SourceId,
    pub start: ByteOffset,
    pub end:   ByteOffset,
}

impl Span {
    pub fn new(source: SourceId, start: u32, end: u32) -> Self {
        debug_assert!(start <= end, "Span::new: start ({}) > end ({})", start, end);
        Self { source, start: ByteOffset(start), end: ByteOffset(end) }
    }

    pub fn len(&self) -> u32 { self.end.0 - self.start.0 }

    pub fn merge(self, other: Span) -> Span {
        debug_assert_eq!(self.source, other.source, "merge: cross-source spans");
        Span {
            source: self.source,
            start:  ByteOffset(self.start.0.min(other.start.0)),
            end:    ByteOffset(self.end.0.max(other.end.0)),
        }
    }
}

/// Table des fichiers source.
#[derive(Debug, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

pub struct SourceFile {
    pub id:   SourceId,
    pub path: PathBuf,
    pub text: String,
    /// Offsets de début de chaque ligne, triés croissants.
    /// `line_starts[i]` = offset du début de la ligne i+1.
    pub line_starts: Vec<u32>,
}

impl SourceMap {
    pub fn add_file(&mut self, path: PathBuf, text: String) -> SourceId {
        let id = SourceId(self.files.len() as u32);
        let line_starts = compute_line_starts(&text);
        self.files.push(SourceFile { id, path, text, line_starts });
        id
    }

    pub fn file(&self, id: SourceId) -> &SourceFile { &self.files[id.0 as usize] }

    /// Conversion `(SourceId, offset) → (line, column)`
    pub fn location(&self, span: Span) -> Location {
        let file = self.file(span.source);
        let line_idx = file.line_starts.partition_point(|&s| s <= span.start.0) - 1;
        let col = span.start.0 - file.line_starts[line_idx];
        Location {
            path: file.path.clone(),
            line: line_idx as u32 + 1,
            column: col + 1,
        }
    }
}

pub struct Location {
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
}

/// Pour les nœuds synthétisés, la « provenance » :
#[derive(Debug, Clone, Copy)]
pub enum Origin {
    /// Issu d'un span source direct.
    UserCode(Span),
    /// Synthétisé depuis un autre nœud (ex: ctor généré à partir d'une class).
    Synthesized { from: Span, reason: SynthReason },
}

#[derive(Debug, Clone, Copy)]
pub enum SynthReason {
    ClassConstructor,
    ClassDestructor,
    ClassMethod,
    StringInterpolationPart,
    ImplicitSelfParam,
    VTable,
}
```

### 4.3. Impact

- **`axle_ast/src/span_shift.rs` disparaît**. Les imports ne partagent plus
  d'espace d'octets. Chaque fichier a son propre `SourceId`, et c'est le
  `SourceMap` qui sait résoudre.
- **`Span::dummy()` disparaît**. Les nœuds AST ont **toujours** un `Span`
  concret (ils viennent du parser → viennent d'un SourceId).
- **Les nœuds *synthétisés par sema* sont dans HIR, pas AST**. Ils utilisent
  `Origin` qui garde une trace de leur provenance. Les diagnostics peuvent
  donc pointer vers *la class qui les a déclenchés*.
- **`u32::MAX` disparaît** comme sentinelle. Le max réellement atteignable
  reste `u32::MAX` comme offset valide pour un fichier de 4 Go — mais on s'en
  fiche, il n'y a plus d'ambiguïté.
- **Pas de `Hash/Eq` sur `Span`** → aucune map ne peut utiliser `Span` comme
  clé. Force l'usage des `NodeId` / `HirNodeId` typés. Erreurs de clé
  deviennent des erreurs de compil Rust, pas des bugs à runtime.

### 4.4. API d'erreurs compatible avec le nouveau span

```rust
// axle_sema/src/error.rs
pub struct SemanticError {
    pub code: ErrorCode,
    pub message: String,
    pub primary_span: Span,               // toujours un Span concret
    pub secondary_spans: Vec<(Span, String)>,  // annotations (ex: "defined here")
    pub hint: Option<String>,
}

impl SemanticError {
    pub fn render(&self, sm: &SourceMap) -> String {
        let loc = sm.location(self.primary_span);
        // ariadne-based rendering avec sm.file(id).text
        ...
    }
}
```

L'API ariadne consume naturellement `Span { source, start, end }` parce qu'elle
est déjà pensée pour un source map.

---

## 5. Plan algorithmique complet

### 5.1. Arbre d'appel du sema

Arbre complet, top-down, des fonctions publiques/privées de l'architecture
cible. Chaque fonction a un nom sémantique clair. Chaque cas de l'AST est
traité explicitement.

```
axle_sema::analyze(ast: AstProgram, source_map: &SourceMap)
    -> SemaResult<HirProgram>
│
├── 0. SemaCtx::new(source_map)
│      │
│      ├── ScopeTree::new_global()
│      ├── HirTypeEnv::with_primitives()
│      ├── BuiltinRegistry::register_all()   (print, println, exit, sleep, now, spawn, ...)
│      ├── ErrorSink::new()                  (accumulateur)
│      └── LocalIdGen, TypeIdGen, FunctionIdGen, NodeIdGen
│
├── 1. pass1_declare::run(ctx, ast)
│      │   (aucun? / lit tout program.declarations)
│      │
│      ├── for each decl in ast.declarations:
│      │     ├── collect_function_decl(ctx, fn_decl)         → FunctionId
│      │     ├── collect_struct_decl(ctx, struct_decl)       → TypeId
│      │     ├── collect_class_decl(ctx, class_decl)         → TypeId
│      │     │       ├── verify_base_exists()                 (plus tard, dans pass4)
│      │     │       └── record_fields_methods_interfaces()
│      │     ├── collect_interface_decl(ctx, iface)          → TypeId
│      │     ├── collect_enum_decl(ctx, enum_decl)           → TypeId
│      │     ├── collect_type_alias(ctx, alias)              → TypeId
│      │     ├── collect_global_variable(ctx, var)           → GlobalId
│      │     └── collect_impl_block_decl(ctx, impl_block)    (attach methods)
│      │
│      └── end_pass()
│              ├── verify_no_cycles_in_type_aliases()
│              ├── verify_no_cycles_in_class_inheritance()
│              └── verify_no_duplicate_declarations()       ← accumule, pas fail-fast
│
├── 2. pass2_imports::run(ctx, ast)
│      │
│      ├── for each DeclKind::Import in ast.declarations:
│      │     ├── resolve_import_source()      (fichier vs stdlib vs inline)
│      │     ├── stdlib_loader::load_or_cached(path) → AstProgram
│      │     ├── cycle_detect::check(ctx, path)
│      │     └── module_merge::merge_into(ctx, imported_ast)
│      │             │
│      │             ├── (NOTE: plus de span_shift, chaque fichier a son SourceId)
│      │             └── pass1_declare::run(ctx, imported_ast)   (récursif)
│      │
│      └── verify_imports_used_or_warn()
│
├── 3. pass3_synthesize::run(ctx)           (ne touche PAS l'AST)
│      │
│      ├── for each class in ctx.types.classes():
│      │     ├── synth_constructors_for_class(ctx, class_id)
│      │     │       → Vec<HirFunction>  stockée dans ctx.synthesized
│      │     ├── synth_destructor_for_class(ctx, class_id)
│      │     ├── synth_methods_for_class(ctx, class_id)
│      │     └── synth_vtable_for_class(ctx, class_id)
│      │
│      ├── for each interface:
│      │     └── synth_dispatch_stubs_for_interface()
│      │
│      └── register_synthesized_in_scope()
│
├── 4. pass4_typecheck::run(ctx, ast) → HirProgram
│      │
│      ├── for each function_decl in ast:
│      │     └── check_function_body(ctx, fn_decl)
│      │             │
│      │             ├── ctx.enter_function_scope(fn_id)
│      │             ├── declare_parameters(ctx, fn.params)
│      │             ├── declare_generic_type_params(ctx, fn.generic_params)
│      │             ├── let hir_block = check_block(ctx, &fn.body, expected_return: fn.return_type)
│      │             ├── verify_all_paths_return(ctx, hir_block, fn.return_type)
│      │             ├── ctx.exit_scope()
│      │             └── push HirFunction into hir_program.functions
│      │
│      └── check_block(ctx, ast_block, expected_return)
│              │
│              ├── ctx.enter_block_scope()
│              ├── let mut stmts = Vec::new()
│              ├── for each stmt in ast_block.statements:
│              │     stmts.push(check_statement(ctx, stmt, expected_return)?)
│              ├── ctx.exit_scope()
│              └── HirBlock { stmts, span: ast_block.span }
│
│      check_statement(ctx, ast_stmt, expected_return) → HirStmt
│      │
│      └── match ast_stmt.kind {
│            VariableDecl(v)     => stmt::var_decl::check(ctx, v),
│            Expression(e)       => HirStmt::Expr(check_expression(ctx, e)?),
│            Return(opt_e)       => stmt::return_stmt::check(ctx, opt_e, expected_return),
│            If { .. }           => stmt::if_stmt::check(ctx, ...),
│            While { .. }        => stmt::while_stmt::check(ctx, ...),
│            DoWhile { .. }      => stmt::do_while_stmt::check(ctx, ...),
│            ForLoop { .. }      => stmt::for_c_stmt::check(ctx, ...),
│            ForOf { .. }        => stmt::for_of_stmt::check(ctx, ...),
│            ForIn { .. }        => stmt::for_in_stmt::check(ctx, ...),
│            Switch { .. }       => stmt::switch_stmt::check(ctx, ...),
│            Break               => stmt::break_continue::check_break(ctx, span),
│            Continue            => stmt::break_continue::check_continue(ctx, span),
│            Throw(e)            => stmt::throw_stmt::check(ctx, e),
│            TryCatch { .. }     => stmt::try_catch::check(ctx, ...),
│            TryResources { ..}  => stmt::try_resources::check(ctx, ...),
│            Synchronized { .. } => stmt::synchronized::check(ctx, ...),
│            Defer(inner)        => stmt::defer_stmt::check(ctx, inner),
│            Free(e)             => stmt::free_stmt::check(ctx, e),
│            SuperCall { args }  => stmt::super_call::check(ctx, args),
│            Unset(n)            => stmt::unset::check(ctx, n),
│            Block(b)            => HirStmt::Block(check_block(ctx, b, expected_return)?),
│            Declaration(d)      => stmt::nested_decl::check(ctx, d),
│      }                         // ← match exhaustif, Rust force la mise à jour
│
│      check_expression(ctx, ast_expr) → HirExpr
│      │
│      └── match ast_expr.kind {
│            IntLiteral(v)       => expr::literals::int_literal(ctx, v, span),
│            FloatLiteral(v)     => expr::literals::float_literal(ctx, v, span),
│            BoolLiteral(b)      => expr::literals::bool_literal(ctx, b, span),
│            CharLiteral(c)      => expr::literals::char_literal(ctx, c, span),
│            StringLiteral(s)    => expr::literals::string_literal(ctx, s, span),
│            NullLiteral         => expr::literals::null_literal(ctx, span),
│            StringInterpolation(parts)
│                                => expr::string_interp::check(ctx, parts, span),
│            Identifier(name)    => expr::identifier::check(ctx, name, span),
│            This                => expr::this_expr::check(ctx, span),
│
│            Binary { left, op, right }
│                                => dispatch_binary_op(ctx, left, op, right, span),
│            Unary { op, operand }
│                                => expr::unary::check(ctx, op, operand, span),
│
│            FieldAccess { object, field }
│                                => expr::field_access::check(ctx, object, field, span),
│            SafeFieldAccess { object, field }
│                                => expr::safe_field_access::check(ctx, object, field, span),
│            IndexAccess { object, index }
│                                => expr::index_access::check(ctx, object, index, span),
│            ScopedPath { namespace, name }
│                                => expr::scoped_path::check(ctx, namespace, name, span),
│
│            FunctionCall { callee, args, generic_args }
│                                => expr::function_call::check(ctx, callee, args, generic_args, span),
│            MethodCall { object, method, args, generic_args }
│                                => expr::method_call::check(ctx, object, method, args, generic_args, span),
│
│            New { class_name, args, generic_args }
│                                => expr::new_expr::check(ctx, class_name, args, generic_args, span),
│            Malloc { target_type, count }
│                                => expr::malloc_expr::check(ctx, target_type, count, span),
│            StructInit { name, fields }
│                                => expr::struct_init::check(ctx, name, fields, span),
│            ArrayInit(elements) => expr::array_init::check(ctx, elements, span),
│            TupleInit(elements) => expr::tuple_init::check(ctx, elements, span),
│
│            AddressOf(inner)    => expr::addr_of::check(ctx, inner, span),
│            Dereference(inner)  => expr::deref::check(ctx, inner, span),
│
│            Cast { expr, target_type }
│                                => expr::cast::check(ctx, expr, target_type, span),
│            TypeCheck { expr, check_type }
│                                => expr::type_check::check(ctx, expr, check_type, false, span),
│            TypeCheckNot { expr, check_type }
│                                => expr::type_check::check(ctx, expr, check_type, true, span),
│
│            Ternary { condition, then_expr, else_expr }
│                                => expr::ternary::check(ctx, condition, then_expr, else_expr, span),
│            Match { value, arms }
│                                => expr::match_expr::check(ctx, value, arms, span),
│
│            Lambda { params, body, is_async }
│                                => expr::lambda::check(ctx, params, body, is_async, span),
│
│            Assignment { target, value }
│                                => expr::assignment::check(ctx, target, value, span),
│            CompoundAssignment { target, op, value }
│                                => expr::compound_assignment::check(ctx, target, op, value, span),
│            PostIncrement(e)    => expr::incdec::check_post_inc(ctx, e, span),
│            PostDecrement(e)    => expr::incdec::check_post_dec(ctx, e, span),
│            PreIncrement(e)     => expr::incdec::check_pre_inc(ctx, e, span),
│            PreDecrement(e)     => expr::incdec::check_pre_dec(ctx, e, span),
│
│            Spawn(inner)        => expr::spawn::check(ctx, inner, span),
│            AsyncBlock(block)   => expr::async_block::check(ctx, block, span),
│            Await { future, timeout }
│                                => expr::await_expr::check(ctx, future, timeout, span),
│
│            Block(block)        => expr::block_expr::check(ctx, block, span),
│
│            Error               => expr::error::propagate(ctx, span),
│
│            // AST ne contient jamais ArenaAllocate/RefcountInc/RefcountDec avant P6
│            ArenaAllocate { .. } | RefcountIncrement { .. } | RefcountDecrement { .. }
│                                => unreachable!("pass4 ne devrait jamais voir ces nœuds"),
│          }
│
│      dispatch_binary_op(ctx, left, op, right, span) → HirExpr
│      │
│      ├── let lhs = check_expression(ctx, left)?
│      ├── let rhs = check_expression(ctx, right)?
│      │
│      └── match op {
│            Add =>
│              match classify_add(&lhs.ty, &rhs.ty) {
│                AddKind::StringConcat  => expr::string_concat::check(ctx, lhs, rhs, span),
│                AddKind::Arithmetic    => expr::arith_binary::check(ctx, ArithOp::Add, lhs, rhs, span),
│                AddKind::Error         => ctx.err(E0216_invalid_operands(...))
│              },
│            Sub|Mul|Div|Mod        => expr::arith_binary::check(ctx, op.into(), lhs, rhs, span),
│            Eq|NotEq               => expr::cmp_binary::check_equality(ctx, op, lhs, rhs, span),
│            Less|LessEq|Greater|GreaterEq
│                                   => expr::cmp_binary::check_ordering(ctx, op, lhs, rhs, span),
│            And|Or                 => expr::logic_binary::check(ctx, op, lhs, rhs, span),
│            BitAnd|BitOr|BitXor|ShiftLeft|ShiftRight
│                                   => expr::bit_binary::check(ctx, op, lhs, rhs, span),
│            Range|RangeInclusive   => expr::range_binary::check(ctx, op, lhs, rhs, span),
│      }
│
├── 5. pass5_exceptions::run(ctx, hir_program)
│      │
│      ├── for each function in hir_program.functions:
│      │     ├── let exceptions = throw_flow::compute(function)
│      │     ├── let declared = function.signature.throws
│      │     └── propagation::verify(function, exceptions, declared, ctx)
│      │             │
│      │             ├── for each exc in exceptions.uncaught():
│      │             │     if !declared.contains(exc):
│      │             │         ctx.err(E0260_unhandled_exception(...))
│      │
│      └── catch_coverage::verify(hir_program)
│
└── 6. pass6_memory::run(ctx, hir_program) → HirProgram (mutated)
       │
       ├── for each function:
       │     ├── let cfg = cfg::build_cfg(function)
       │     ├── let liveness = cfg::liveness(&cfg)
       │     ├── let escape = escape_analysis::run(function, &cfg, &liveness)
       │     ├── let ownership = ownership_infer::run(function, &escape)
       │     ├── let storage = storage_select::run(function, &escape, &ownership, function.attrs)
       │     ├── move_check::run(function, &ownership, &cfg, ctx)
       │     ├── borrow_check::run(function, &ownership, &cfg, ctx)
       │     ├── refcount_insert::run(function, &ownership, &storage)
       │     ├── drop_insert::run(function, &cfg, &ownership, &storage)
       │     └── rewrite_allocations::run(function, &storage)
       │             │
       │             └── HeapAlloc → ArenaAlloc | StackAlloc selon storage[expr.id]
```

Notes clés :

- **Chaque `match`** sur `ExpressionKind` / `StatementKind` est **exhaustif sans
  `_`**. Le compilateur Rust refuse de compiler si un cas manque.
- **`Error` AST nodes** (parser a mis un placeholder) **propagent silencieusement
  `HirExpr::Error`** avec un type `HirType::Unit` — le parser a déjà émis l'erreur.
- **Chaque fonction de thème** (`expr::arith_binary::check`, ...) accepte
  `&mut SemaCtx` et **évite les erreurs silencieuses** : soit elle construit un
  `HirExpr` valide, soit elle pousse un `SemanticError` et retourne
  `HirExpr::error_of(ty, span)` pour continuer l'analyse.

### 5.2. Arbre d'appel du codegen

```
axle_codegen::compile(hir: HirProgram, target: TargetSpec)
    -> Result<LlvmModule, Vec<CodegenError>>
│
├── 0. CgCtx::new(context, module_name, target)
│      ├── inkwell Context + Module + Builder
│      ├── TypeMapper (initialisé à vide)
│      ├── ScopeStack LLVM (variables locales)
│      ├── LoopContextStack
│      ├── DeferStack
│      └── ErrorSink
│
├── 1. pipeline::p1_declare_types::run(ctx, hir)
│      │
│      ├── runtime::functions::declare_runtime_functions(ctx)
│      │       (malloc, free, memcpy, memset, strlen, string_concat, ...)
│      ├── runtime::stdlib_ffi::declare_stdlib_imports(ctx, hir.imports)
│      ├── runtime::arena::declare_arena_runtime(ctx)
│      │       (arena_create, arena_alloc, arena_reset)
│      │
│      ├── for each type_def in hir.types.iter():
│      │     match type_def.kind {
│      │       Struct(s)    => declare_struct_llvm(ctx, s),
│      │       Class(c)     => declare_class_llvm(ctx, c),
│      │       Interface(i) => declare_interface_llvm(ctx, i),
│      │       Enum(e)      => declare_enum_llvm(ctx, e),
│      │       Alias(_)     => skip,        // déjà résolu en sema
│      │     }
│      │
│      └── classes::vtable_emit::declare_all_vtables(ctx, hir)
│
├── 2. pipeline::p2_declare_funcs::run(ctx, hir)
│      │
│      ├── for each function in hir.functions:
│      │     ├── let llvm_sig = map_signature(ctx, &function.signature)
│      │     ├── let func_value = ctx.module.add_function(&function.name, llvm_sig, ...)
│      │     └── ctx.functions.insert(function.id, func_value)
│      │
│      └── for each method (synthetisée en sema):
│            (idem, déjà dans hir.functions)
│
├── 3. pipeline::p3_generate_bodies::run(ctx, hir)
│      │
│      └── for each function in hir.functions (skip extern/native):
│            emit::function::codegen_function(ctx, function)
│                │
│                ├── let llvm_fn = ctx.functions[&function.id]
│                ├── let entry_bb = llvm_fn.append_basic_block("entry")
│                ├── ctx.builder.position_at_end(entry_bb)
│                ├── ctx.scope.enter_function()
│                ├── alloca_parameters(ctx, llvm_fn, &function.params)
│                ├── emit::block::codegen_block(ctx, &function.body)
│                ├── ensure_terminator(ctx, llvm_fn, &function.return_type)
│                └── ctx.scope.exit_function()
│
│      codegen_block(ctx, hir_block) → ()
│      │
│      ├── ctx.scope.enter_block()
│      ├── ctx.defer_stack.push(vec![])
│      ├── for each stmt in hir_block.stmts:
│      │     codegen_statement(ctx, stmt)
│      ├── emit_deferred_actions(ctx)       ← LIFO
│      ├── ctx.defer_stack.pop()
│      └── ctx.scope.exit_block()
│
│      codegen_statement(ctx, hir_stmt) → ()
│      │
│      └── match hir_stmt {
│            VarDecl { local, init, ty }
│                              => emit::stmt::var_decl::emit(ctx, ...),
│            Expr(e)           => { codegen_expression(ctx, e)?; },
│            Return(opt_e)     => emit::stmt::return_stmt::emit(ctx, opt_e),
│            If { .. }         => emit::stmt::if_stmt::emit(ctx, ...),
│            While { .. }      => emit::stmt::while_stmt::emit(ctx, ...),
│            DoWhile { .. }    => emit::stmt::do_while_stmt::emit(ctx, ...),
│            ForC { .. }       => emit::stmt::for_c_stmt::emit(ctx, ...),
│            ForOf { .. }      => emit::stmt::for_of_stmt::emit(ctx, ...),
│            ForIn { .. }      => emit::stmt::for_in_stmt::emit(ctx, ...),
│            Switch { .. }     => emit::stmt::switch_stmt::emit(ctx, ...),
│            Break             => emit::stmt::break_continue::emit_break(ctx),
│            Continue          => emit::stmt::break_continue::emit_continue(ctx),
│            Throw(e)          => emit::stmt::throw_stmt::emit(ctx, e),
│            TryCatch { .. }   => emit::stmt::try_catch::emit(ctx, ...),
│            Synchronized {..} => emit::stmt::synchronized::emit(ctx, ...),
│            Defer(inner)      => emit::stmt::defer_stmt::emit(ctx, inner),
│            Free(e)           => emit::stmt::free_stmt::emit(ctx, e),
│            SuperCall { args }=> emit::stmt::super_call::emit(ctx, args),
│            Unset(local)      => emit::stmt::unset::emit(ctx, local),
│            Block(b)          => codegen_block(ctx, b),
│          }
│
│      codegen_expression(ctx, hir_expr) → BasicValueEnum
│      │
│      └── match hir_expr.kind {
│            IntLiteral(v)     => emit::expr::literals::emit_int(ctx, v, &hir_expr.ty),
│            FloatLiteral(v)   => emit::expr::literals::emit_float(ctx, v, &hir_expr.ty),
│            BoolLiteral(b)    => emit::expr::literals::emit_bool(ctx, b),
│            CharLiteral(c)    => emit::expr::literals::emit_char(ctx, c),
│            StringLiteral(id) => emit::expr::literals::emit_string(ctx, id),
│            NullLiteral(ty)   => emit::expr::literals::emit_null(ctx, &ty),
│
│            Local(id)         => emit::expr::local::emit_local_load(ctx, id, &hir_expr.ty),
│            Param(id)         => emit::expr::local::emit_param_load(ctx, id),
│            Field { receiver, index, origin }
│                              => emit::expr::field_access::emit(ctx, receiver, index, origin),
│            Index { receiver, idx }
│                              => emit::expr::index_access::emit(ctx, receiver, idx, &hir_expr.ty),
│
│            ArithBinary { op, lhs, rhs }
│                              => emit::expr::arith::emit(ctx, op, lhs, rhs, &hir_expr.ty),
│            CmpBinary { op, lhs, rhs }
│                              => emit::expr::cmp::emit(ctx, op, lhs, rhs),
│            LogicBinary { op, lhs, rhs }
│                              => emit::expr::logic::emit(ctx, op, lhs, rhs),
│            BitBinary { op, lhs, rhs }
│                              => emit::expr::bitwise::emit(ctx, op, lhs, rhs),
│            RangeBinary { .. }=> emit::expr::range::emit(ctx, ...),
│            StringConcat { parts }
│                              => emit::expr::string_concat::emit(ctx, parts),
│            Unary { op, operand }
│                              => emit::expr::unary::emit(ctx, op, operand),
│
│            Call { target, args }
│                              => emit::expr::call::emit(ctx, target, args, &hir_expr.ty),
│
│            StackAlloc { ty, args }
│                              => emit::expr::stack_alloc::emit(ctx, ty, args),
│            ArenaAlloc { ty, args, arena }
│                              => emit::expr::arena_alloc::emit(ctx, ty, args, arena),
│            HeapAlloc  { ty, args }
│                              => emit::expr::heap_alloc::emit(ctx, ty, args),
│            MallocArray { elem, count }
│                              => emit::expr::malloc_array::emit(ctx, elem, count),
│
│            StructInit { ty, fields }
│                              => emit::expr::struct_init::emit(ctx, ty, fields),
│            ArrayInit(elems)  => emit::expr::array_init::emit(ctx, elems, &hir_expr.ty),
│            TupleInit(elems)  => emit::expr::tuple_init::emit(ctx, elems, &hir_expr.ty),
│
│            Block(b)          => emit::expr::block_expr::emit(ctx, b, &hir_expr.ty),
│            If { .. }         => emit::expr::if_expr::emit(ctx, ...),
│            Match { .. }      => emit::expr::match_expr::emit(ctx, ...),
│            Ternary { .. }    => emit::expr::ternary::emit(ctx, ...),
│
│            Assign { target, value }
│                              => emit::expr::assignment::emit(ctx, target, value),
│            Compound { .. }   => emit::expr::compound_assignment::emit(ctx, ...),
│
│            Deref(e)          => emit::expr::deref::emit(ctx, e, &hir_expr.ty),
│            AddrOf(e)         => emit::expr::addr_of::emit(ctx, e),
│            RefcountInc(e)    => emit::expr::refcount::emit_inc(ctx, e),
│            RefcountDec(e)    => emit::expr::refcount::emit_dec(ctx, e),
│
│            Cast { expr, to, kind }
│                              => emit::expr::cast::emit(ctx, expr, to, kind),
│            TypeCheck { .. }  => emit::expr::type_check::emit(ctx, ...),
│
│            Spawn(inner)      => emit::expr::spawn::emit(ctx, inner, &hir_expr.ty),
│            AsyncBlock(b)     => emit::expr::async_block::emit(ctx, b, &hir_expr.ty),
│            Await { future, timeout }
│                              => emit::expr::await_expr::emit(ctx, future, timeout, &hir_expr.ty),
│
│            Lambda(id)        => emit::expr::lambda::emit(ctx, id),
│            This              => emit::expr::this_expr::emit(ctx),
│          }
│
└── 4. pipeline::p4_verify::run(ctx)
       └── ctx.module.verify()
```

### 5.3. Tables d'exhaustivité (chaque cas traité)

Pour qu'on puisse cocher que **chaque** variante de l'AST / HIR est traitée
dans chaque passe qui s'y intéresse, voici une matrice d'exhaustivité.

#### 5.3.1. `ast::StatementKind` × passe sema

| Variante          | P1 decl | P2 imp | P3 synth | P4 check | P5 exc | P6 mem |
|-------------------|:-------:|:------:|:--------:|:--------:|:------:|:------:|
| VariableDecl      | (globals)| –     | –        | var_decl | –      | mem    |
| Expression        | –       | –      | –        | expr     | exc?   | mem    |
| Return            | –       | –      | –        | return   | –      | mem    |
| If                | –       | –      | –        | if       | exc?   | mem    |
| ForLoop           | –       | –      | –        | for_c    | exc?   | mem    |
| ForOf             | –       | –      | –        | for_of   | exc?   | mem    |
| ForIn             | –       | –      | –        | for_in   | exc?   | mem    |
| While             | –       | –      | –        | while    | exc?   | mem    |
| DoWhile           | –       | –      | –        | do_while | exc?   | mem    |
| Switch            | –       | –      | –        | switch   | exc?   | mem    |
| Break             | –       | –      | –        | break    | –      | –      |
| Continue          | –       | –      | –        | continue | –      | –      |
| Block             | –       | –      | –        | block    | exc?   | mem    |
| Declaration       | decl    | –      | –        | check    | –      | mem    |
| Throw             | –       | –      | –        | throw    | ✓      | mem    |
| TryCatch          | –       | –      | –        | ✓        | ✓      | mem    |
| TryResources      | –       | –      | –        | ✓        | ✓      | mem    |
| Synchronized      | –       | –      | –        | ✓        | exc?   | mem    |
| Defer             | –       | –      | –        | ✓        | –      | mem    |
| Free              | –       | –      | –        | ✓        | –      | mem    |
| SuperCall         | –       | –      | –        | ✓        | –      | mem    |
| Unset             | –       | –      | –        | ✓        | –      | mem    |

Chaque `✓` correspond à un fichier spécifique dans `pass4_typecheck/stmt/` ou
`pass6_memory/`. Aucun blank `?`.

#### 5.3.2. `ast::ExpressionKind` × passe sema

| Variante                    | P4 (typecheck) | P5 exc | P6 mem |
|-----------------------------|:--------------:|:------:|:------:|
| IntLiteral                  | literals::int  | –      | –      |
| FloatLiteral                | literals::fl   | –      | –      |
| StringLiteral               | literals::str  | –      | –      |
| CharLiteral                 | literals::ch   | –      | –      |
| BoolLiteral                 | literals::bl   | –      | –      |
| NullLiteral                 | literals::null | –      | –      |
| StringInterpolation         | string_interp  | exc?   | –      |
| Identifier                  | identifier     | –      | borrow |
| This                        | this_expr      | –      | borrow |
| Binary (Add, String)        | string_concat  | –      | –      |
| Binary (Add/Sub/Mul/Div/Mod)| arith_binary   | –      | –      |
| Binary (Eq/NotEq)           | cmp_binary::eq | –      | –      |
| Binary (Less/LessEq/…)      | cmp_binary::ord| –      | –      |
| Binary (And/Or)             | logic_binary   | –      | –      |
| Binary (BitAnd/BitOr/…)     | bit_binary     | –      | –      |
| Binary (Range/RangeInclusive)| range_binary  | –      | –      |
| Unary                       | unary          | –      | –      |
| FieldAccess                 | field_access   | –      | mem    |
| SafeFieldAccess             | safe_field_access | –   | mem    |
| IndexAccess                 | index_access   | –      | mem    |
| ScopedPath                  | scoped_path    | –      | –      |
| FunctionCall                | function_call  | ✓      | mem    |
| MethodCall                  | method_call    | ✓      | mem    |
| Malloc                      | malloc_expr    | –      | mem    |
| New                         | new_expr       | ✓(ctor)| mem    |
| StructInit                  | struct_init    | –      | mem    |
| ArrayInit                   | array_init     | –      | mem    |
| TupleInit                   | tuple_init     | –      | mem    |
| AddressOf                   | addr_of        | –      | borrow |
| Dereference                 | deref          | –      | borrow |
| Cast                        | cast           | –      | –      |
| TypeCheck                   | type_check     | –      | –      |
| TypeCheckNot                | type_check (neg)| –     | –      |
| Ternary                     | ternary        | exc?   | mem    |
| Match                       | match_expr     | exc?   | mem    |
| Lambda                      | lambda         | ✓      | mem    |
| Assignment                  | assignment     | –      | borrow |
| CompoundAssignment          | compound_assignment | – | borrow |
| PostIncrement               | incdec::post_inc| –     | borrow |
| PostDecrement               | incdec::post_dec| –     | borrow |
| PreIncrement                | incdec::pre_inc | –     | borrow |
| PreDecrement                | incdec::pre_dec | –     | borrow |
| Spawn                       | spawn          | –      | mem    |
| AsyncBlock                  | async_block    | –      | mem    |
| Await                       | await_expr     | ✓      | mem    |
| Block                       | block_expr     | exc?   | mem    |
| ArenaAllocate               | unreachable    | –      | P6(out)|
| RefcountIncrement           | unreachable    | –      | P6(out)|
| RefcountDecrement           | unreachable    | –      | P6(out)|
| Error                       | error::propagate| –     | –      |

**Règle** : toute ligne ayant "unreachable" signifie que sema Pass 4 n'a **pas**
à traiter ce cas (ce sont des nœuds produits par Pass 6, pas par le parser).
Le match dans Pass 4 les refuse explicitement avec `unreachable!()` — et un
commentaire rappelant que le parser ne les produit jamais.

#### 5.3.3. `HirExprKind` × codegen emit

Miroir direct, chaque variante a son fichier dédié dans `emit/expr/`.
(Listé dans l'arbre §5.2.)

---

*Fin de §5.*

---

## 6. Contrats invariants et vérifications

Ces invariants sont ce qui rend l'architecture **bug-resistant par construction**.
Chaque invariant est :

- **Enforcé par le type-checker Rust** (structural) quand c'est possible.
- **Enforcé par un `debug_assert!`** sinon.
- **Testé** via un test ciblé dans `tests/invariants/`.

### I1. Le `AxleType::Inferred` / `Error` sort de l'API publique du HIR

```rust
pub enum HirType {
    I8, I16, I32, I64, F32, F64, Bool, Char, Unit,
    String, ArenaRef(..), HeapOwned(..), HeapShared(..), Borrow(..),
    Array {..}, Tuple(..), Function(..), Future(..), AsyncFuture(..),
    User(TypeId),
    // PAS de Inferred, PAS de Error
}
```

Conséquence : toute expression du HIR est *typée*. Pass 6 `verify_invariants`
disparaît.

### I2. `HirCallTarget` est toujours résolue

```rust
pub enum HirCallTarget {
    Function(FunctionId),
    Method { class: TypeId, method: MethodId },
    Builtin(BuiltinId),
    Constructor(TypeId),
    Lambda(LocalId),
    Import(ImportId),
}
```

Pas de `Unresolved`. Si sema ne résout pas, c'est une `SemanticError` pas un
HIR valide. Codegen ne voit jamais d'appel non-résolu.

### I3. `HirExprKind::StackAlloc` / `ArenaAlloc` / `HeapAlloc` sont distincts

Aucune décision mémoire n'est déférée au codegen. Codegen lit la variante et
émet le bon runtime call.

### I4. Pas de mutation d'AST

Une fois parsé, `AstProgram` est immutable. Sema consume `&AstProgram` et
produit un nouveau `HirProgram`.

### I5. Chaque passe a une interface de fonction pure

```rust
// Toutes les passes suivent ce patron:
pub fn run(ctx: &mut SemaCtx, input: T) -> SemaResult<U>
```

Pas de passes qui se parlent via des side-effects indirects hors du `SemaCtx`.

### I6. `Span` sans `Hash/Eq` → interdit comme clé de map

Force l'usage des `NodeId` typés comme clés. Erreur de compil si quelqu'un
essaie.

### I7. `Ast*::kind` match exhaustif sans `_`

Règle du style-guide, vérifiée par `clippy::wildcard_enum_match_arm`.

```toml
# crates/*/Cargo.toml
[lints.clippy]
wildcard_enum_match_arm = "deny"
```

### I8. Les passes ordonnables sont déclarées en type

```rust
pub struct Pass1Output { /* decl enregistrées */ }
pub struct Pass2Output { /* imports mergés */ }
pub struct Pass3Output { /* members synthétisés */ }
pub struct Pass4Output { /* HirProgram */ }

pub fn pass1_declare(ast: &AstProgram, ctx: &mut SemaCtx) -> SemaResult<Pass1Output>;
pub fn pass2_imports(p1: Pass1Output, ctx: &mut SemaCtx) -> SemaResult<Pass2Output>;
pub fn pass3_synthesize(p2: Pass2Output, ctx: &mut SemaCtx) -> SemaResult<Pass3Output>;
pub fn pass4_typecheck(p3: Pass3Output, ast: &AstProgram, ctx: &mut SemaCtx) -> SemaResult<Pass4Output>;
```

Impossible d'appeler Pass 4 avant Pass 3 : type ne le permet pas.

### I9. `verify_all_paths_return` fait le travail de `block_has_return` actuellement mal fait

Aujourd'hui dans `type_check.rs`, `block_has_return` et `if_chain_terminates`
sont récursifs et ad-hoc. Ils **ne** traitent pas `Switch` avec `default`,
ni `Match` exhaustif, ni `TryCatch` avec finally, ni `Return` dans un `Defer`.

Nouvelle implémentation sur HIR avec CFG :

```rust
// pass4_typecheck/function.rs
fn verify_all_paths_return(ctx: &mut SemaCtx, body: &HirBlock, expected: &HirType) {
    let cfg = build_cfg_block(body);
    for path in cfg.all_exit_paths() {
        if !path.ends_with_return_or_throw() {
            ctx.err(E0273_missing_return(body.span));
            return;
        }
    }
}
```

### I10. Chaque `HirFunction` a ses locales déclarées dans `HirFunction.locals`

```rust
pub struct HirFunction {
    pub id:        FunctionId,
    pub name:      String,
    pub signature: FunctionSig,
    pub params:    Vec<HirParam>,
    pub locals:    IndexVec<LocalId, HirLocal>,    // ← tous les let
    pub body:      HirBlock,
    pub attrs:     FunctionAttrs,
    pub span:      Span,
}

pub struct HirLocal {
    pub id:       LocalId,
    pub name:     String,
    pub ty:       HirType,
    pub mutability: Mutability,
    pub span:     Span,
}
```

Codegen pré-alloue tous les `alloca` en une passe avant de générer le corps.
Avantage : pas de `alloca` dans des boucles (bug classique qui fait exploser
la stack).

### I11. `HirBlock.stmts` peut être vide, la sémantique est "unit"

```rust
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
    pub result: Option<Box<HirExpr>>,   // tail expression, si bloc-expression
    pub span: Span,
}
```

Séparer `stmts` (side-effects) et `result` (valeur retournée) élimine toute
ambiguïté sur "est-ce que le dernier statement est un tail-expression".
Aujourd'hui `block_has_return` essaye de deviner, avec bugs à la clé.

---

## 7. Plan de migration

La migration doit être **incrémentale**, **sans casser les tests existants**, et
particulièrement préserver :

- **Les tests unitaires** dans chaque crate.
- **Les samples `compile_pass`** (programmes Axle qui doivent compiler).
- **Les samples `compile_fail`** (programmes Axle qui doivent produire
  `result.is_failed()`).

### 7.1. Phases de migration (ordonnée, irréversible)

```
Phase 0 — Préparatoire
  └─ Ajouter lints: wildcard_enum_match_arm = deny
  └─ Ajouter suite de tests pour les invariants actuels (snapshot)

Phase 1 — SourceMap et nouveau Span
  ├─ Ajouter axle_common::source::{SourceId, SourceMap, Location}
  ├─ Modifier Span : { source, start, end }, retirer Hash/Eq
  ├─ Parser : accepte un SourceId en argument, émet spans avec
  ├─ axle_cli : construit un SourceMap, charge chaque fichier une fois
  ├─ Diagnostics : renderer lit SourceMap.file(span.source).text
  └─ Supprimer span_shift.rs (devient inutile)
  
  Tests : snapshots des erreurs (doit rester identique en contenu, juste la
          position peut bouger d'1 caractère si on indexait mal)

Phase 2 — Introduire axle_hir
  ├─ Créer crate vide axle_hir
  ├─ Définir HirType, HirExpr, HirStmt, HirBlock, HirFunction, HirProgram
  ├─ Définir les traits HirVisit / HirVisitMut + walk_*
  ├─ Déplacer CallGraph/FieldResolution/OwnershipMap de sema::ir vers axle_hir
  │  (rebrandé HirCallTarget, HirFieldResolution, HirOwnershipInfo)
  └─ axle_sema et axle_codegen dépendent maintenant d'axle_hir

  Tests : aucun changement fonctionnel, juste refactoring packages

Phase 3 — Un seul walker dans sema
  ├─ Remplacer les 6 walkers hand-roll par impl HirVisit / AstVisit
  ├─ pass5_ownership/move_analysis, borrow_check, storage_strategy
  │  deviennent des impl HirVisit
  ├─ pass6_invariants disparaît (déjà, on en a plus besoin)
  └─ type_check.rs / type_walk.rs : non touché ici

  Tests : tests sema passent toujours

Phase 4 — Fusion Pass 2 / Pass 3
  ├─ Créer pass4_typecheck/ comme nouvelle passe
  ├─ Déplacer un à un chaque thème (literals, identifier, binary_arith, …)
  │  en file séparé sous pass4_typecheck/expr/
  ├─ Chaque file : fn check(ctx, ast_expr) -> HirExpr
  ├─ Supprimer progressivement les usages de type_check.rs / type_walk.rs
  ├─ À la fin : supprimer les deux fichiers
  └─ Le AST n'est plus muté — analyze(ast) -> HirProgram

  Tests : samples_pass / samples_fail — TOUS doivent passer

Phase 5 — Codegen consomme HIR
  ├─ Codegen prend &HirProgram au lieu de &TypedProgram
  ├─ Chaque fichier emit/expr/*.rs reçoit &HirExpr (pas &AstExpression)
  ├─ Supprimer get_expr_type fallbacks, load_typed_program, current_param_types
  ├─ La conversion AST→HIR est 100% dans sema, codegen ne la voit pas

  Tests : samples LLVM IR comparés en snapshot (insta)

Phase 6 — Implémenter Pass 5 Exception-Check
  ├─ Supprimer throw_ctx_stack dans Analyzer
  ├─ pass5_exceptions/throw_flow::compute(function) → Set<ExcType>
  ├─ catch_coverage + propagation
  └─ Supprimer tout le code "tolère undefined function si in_throw_context"

  Tests : nouveau samples compile_fail pour E0260

Phase 7 — Implémenter Pass 6 Memory-Analysis complète
  ├─ build_cfg, liveness, escape_analysis
  ├─ ownership_infer : calcul Borrow/Owned/Shared par variable
  ├─ storage_select : Stack/Arena/Heap
  ├─ move_check basé sur CFG (remplace move_analysis.rs)
  ├─ borrow_check basé sur CFG (remplace borrow_check.rs actuel)
  ├─ refcount_insert : insère HirExpr::RefcountInc/Dec
  ├─ drop_insert : insère les cleanups
  └─ rewrite_allocations : New → StackAlloc/ArenaAlloc/HeapAlloc

  Tests : benchmarks de performance, allocation statique/dynamique observée

Phase 8 — Nettoyage final
  ├─ Supprimer le throw_ctx_stack
  ├─ Supprimer pass6_invariants.rs
  ├─ Supprimer define_if_absent
  ├─ Remplacer SymbolTable par ScopeTree + HirTypeEnv + LocalEnv
  ├─ Supprimer les TODO/FIXME/MVP ou les transformer en Unsupported errors
  └─ Doc : mettre à jour analyzer/README.md, .claude/docs/04-SEMA.md, 06-CODEGEN.md
```

### 7.2. Critères de succès par phase

Pour chaque phase :

1. `cargo build --workspace` : compile sans warnings avec `-D warnings`.
2. `cargo test --workspace` : tous les tests existants passent.
3. Les samples `compile_pass` **compilent** (LLVM IR valide).
4. Les samples `compile_fail` produisent `result.is_err()` avec le bon
   `ErrorCode`.
5. Pas de régression de performance > 5% sur le benchmark de compilation.

### 7.3. Stratégie pour les tests unitaires

Les tests existants — majoritairement dans `sema/src/tests.rs` (58K) — sont
**précieux**. Ils encodent le comportement attendu.

Procédure :

- **Ne pas** les supprimer ni les réécrire en masse.
- Après chaque phase, relancer `cargo test -p axle_sema` et vérifier que tous
  passent.
- Les tests qui **n'ont pas de sens** dans la nouvelle architecture
  (ex: tests qui vérifient que Pass 2 et Pass 3 se partagent des scopes) sont
  **supprimés explicitement**, avec un commit dédié mentionnant pourquoi.
- Les tests sont **déplacés** vers leur module pertinent après Phase 4 :
  test d'un thème (ex: arith_binary) → dans `pass4_typecheck/expr/arith_binary.rs`
  en sous-module `#[cfg(test)] mod tests`.

### 7.4. Compatibilité avec les samples Axle

Les samples dans `tests/samples/compile_pass/*.axle` et
`tests/samples/compile_fail/*.axle` **sont la vérité terrain**.

Règle d'or : **aucun sample ne change de statut** (pass ↔ fail) sans décision
explicite, documentée dans le commit.

Si un sample `compile_fail` a été écrit pour tester un bug qui n'existe plus
dans la nouvelle architecture (ex: un sample qui testait un crash dû à un span
dupliqué), il faut :

1. Vérifier que le problème est bien résolu structurellement.
2. Transformer le sample en `compile_pass` ou le supprimer avec justification.

---

## 8. Annexes

### A. Bugs précis identifiés pendant l'audit

Liste ordonnée, chacun avec localisation précise et cause :

| # | Fichier:ligne | Description | Cause |
|---|---------------|-------------|-------|
| B1 | `analyzer.rs:86-92` | `panic!` sur registration builtin | signature `Result` mais appelant panique |
| B2 | `analyzer.rs:274` | `program.clone()` forcé à chaque analyze | sema mute l'AST |
| B3 | `declarations.rs:18` | `?` au lieu de accumulation | accumulation d'erreurs dit par la doc mais pas fait |
| B4 | `type_check.rs:86` | `exit_scope` function fermé | contradit le commentaire du README |
| B5 | `type_check.rs:98` | `exit_scope` block fermé | idem |
| B6 | `type_walk.rs:241-296` | re-définition de variable par Pass 3 | conséquence de B4, B5 |
| B7 | `type_infer.rs:316` | `Add` dispatch *toujours* vers string_concat | classification inversée |
| B8 | `operators.rs:23-31` | règle string-concat recalculée en codegen | duplication avec B7 |
| B9 | `pass5_ownership/move_analysis.rs:76-151` | ignore TryCatch, Sync, etc. | walker hand-roll incomplet |
| B10 | `pass5_ownership/borrow_check.rs:147` | `mut<T>` manque les mutations indirectes (u.field = ...) | scan target superficiel |
| B11 | `pass5_ownership/storage_strategy.rs:109` | **Tous** `new` = Heap | escape analysis non implémentée |
| B12 | `pass6_invariants.rs:163-177` | tolère 12 variantes comme Inferred | contrat typologique incomplet |
| B13 | `synthesize_class_members.rs:117-124` | `NodeId::synthetic()` sur chaque ctor | collisions de clés dans maps |
| B14 | `synthesize_class_members.rs:100,122,156,175` | synthétiques portent `class_span` | diagnostics pointent sur la class, pas sur le membre |
| B15 | `exception_check.rs:1-5` | Pass 4 est un stub | mais code propage `throw_ctx_stack` dans sema |
| B16 | `expr_call.rs:137-149` | "tolère undefined en throw context" | suppression d'erreur, mauvais patch |
| B17 | `expressions.rs:249-260` | codegen re-décide qu'une class est un pointeur | type `Named` ambigu |
| B18 | `codegen.rs:286-294` | `unwrap_or_else(|| name.clone())` sur call_graph miss | silencement contrat sema |
| B19 | `span.rs:5-6` | `u32::MAX` comme sentinelle | fragile |
| B20 | `span.rs:11-14` | `Span` impl `Hash, Eq, PartialEq` | invite aux maps keyed on span (collisions cross-file) |
| B21 | `span_shift.rs` (entier) | 308 lignes de walker hand-roll pour "décaler" | palliatif de l'absence de SourceId |
| B22 | `span_shift.rs:507-509` | `shift_lambda_param` vide | LambdaParam n'a pas de span, d'où fonction-squelette |
| B23 | `expression.rs` (LambdaParam) | pas de `span` | cohérence perdue |
| B24 | `expression.rs` (StringPart::Literal) | pas de `span` | interpolation, erreurs mal localisées |
| B25 | `sema/analyzer/type_check.rs:685-744` | `block_has_return` / `if_chain_terminates` | manque Match, Switch default, TryCatch, Defer(Return) |
| B26 | `codegen/ir/expressions.rs:156-163` | `ArenaAllocate` = `codegen_arena_allocate` qui alloue stack | MVP : arena = stack |
| B27 | `codegen.rs:123` | `defer_stack: vec![Vec::new()]` | init avec une frame globale, source de confusion |
| B28 | `tests.rs` (58K monolithe) | tous les tests dans un fichier | lisibilité, lenteur de recompilation |
| B29 | `axle_codegen/Cargo.toml` | dépend de `axle_sema` | viole L1/L2, `TypedProgram` devrait être dans axle_common/axle_hir |
| B30 | `pass2_resolution/expr_*.rs` (plusieurs) | déclarent `impl Analyzer` dans les thèmes | couplage thème ↔ analyzer |

### B. Mesures complémentaires recommandées

#### B.1. Outillage de développement

```toml
# Cargo.toml workspace
[workspace.lints.clippy]
wildcard_enum_match_arm = "deny"
match_wildcard_for_single_variants = "deny"
unwrap_used = "deny"                    # sauf tests
expect_used = "warn"
dbg_macro = "deny"
todo = "warn"
unimplemented = "deny"
```

#### B.2. Benchmarks de compilation

Ajouter un benchmark `compile_large_program` qui mesure le temps d'analyze
d'un programme de 10 kLoC. Phase 1 baseline ; ne devrait pas régresser après
chaque phase.

#### B.3. Fuzzing

Une fois la nouvelle architecture stabilisée, ajouter un fuzzer qui génère
des AST aléatoires valides et vérifie que `sema::analyze` ne panique jamais,
ne boucle pas, n'alloue pas plus de X mémoire.

#### B.4. Documentation vivante

- Chaque passe a son README.md court (< 200 lignes) qui dit :
  - Entrée, sortie, invariants
  - Liste des erreurs qu'elle peut émettre
  - Ce qu'elle NE fait PAS (quelle passe le fait à la place)

- Le doc `.claude/docs/04-SEMA.md` est mis à jour avec le nouveau schéma de
  passes (1..6) et la séparation AST/HIR.

- Le doc `.claude/docs/06-CODEGEN.md` est mis à jour pour dire que codegen
  consume HIR, pas AST muté.

### C. Exemples de code thématiques (architecture cible)

#### C.1. Un fichier de thème — `pass4_typecheck/expr/arith_binary.rs`

```rust
//! Arithmetic binary operators: +, -, *, /, %.
//!
//! String concatenation is handled by `expr::string_concat` before we
//! get here — by the time we're called, both operands are guaranteed
//! numeric (or one of them is Error and we propagate).

use axle_ast::expression::BinaryOp;
use axle_hir::{HirExpr, HirExprKind, HirType, ArithOp};
use crate::error::SemanticError;
use crate::sema_ctx::SemaCtx;
use crate::types::compat::{is_numeric, numeric_widen_common};
use axle_common::Span;

pub fn check(
    ctx: &mut SemaCtx,
    op: ArithOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    if !is_numeric(&lhs.ty) || !is_numeric(&rhs.ty) {
        ctx.err(SemanticError::invalid_operands(
            op.symbol(), &lhs.ty, &rhs.ty, span,
        ));
        return HirExpr::error_of(ctx.alloc_node_id(), lhs.ty.clone(), span);
    }

    let common = numeric_widen_common(&lhs.ty, &rhs.ty);
    let (lhs_cast, rhs_cast) = (
        ctx.insert_cast_if_needed(lhs, &common),
        ctx.insert_cast_if_needed(rhs, &common),
    );

    HirExpr {
        id: ctx.alloc_node_id(),
        span,
        ty: common,
        kind: HirExprKind::ArithBinary {
            op,
            lhs: Box::new(lhs_cast),
            rhs: Box::new(rhs_cast),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::{HirExpr, HirType};

    fn make_int_lit(ctx: &mut SemaCtx, v: i64, ty: HirType) -> HirExpr {
        HirExpr {
            id: ctx.alloc_node_id(),
            span: Span::dummy_test(),
            ty,
            kind: HirExprKind::IntLiteral(v),
        }
    }

    #[test]
    fn i32_plus_i32_yields_i32() {
        let mut ctx = SemaCtx::test_new();
        let lhs = make_int_lit(&mut ctx, 1, HirType::I32);
        let rhs = make_int_lit(&mut ctx, 2, HirType::I32);
        let result = check(&mut ctx, ArithOp::Add, lhs, rhs, Span::dummy_test());
        assert_eq!(result.ty, HirType::I32);
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn i32_plus_f64_widens_to_f64() {
        let mut ctx = SemaCtx::test_new();
        let lhs = make_int_lit(&mut ctx, 1, HirType::I32);
        let rhs = HirExpr {
            id: ctx.alloc_node_id(),
            span: Span::dummy_test(),
            ty: HirType::F64,
            kind: HirExprKind::FloatLiteral(1.5),
        };
        let result = check(&mut ctx, ArithOp::Add, lhs, rhs, Span::dummy_test());
        assert_eq!(result.ty, HirType::F64);
    }

    #[test]
    fn bool_plus_int_errors() {
        let mut ctx = SemaCtx::test_new();
        let lhs = HirExpr {
            id: ctx.alloc_node_id(),
            span: Span::dummy_test(),
            ty: HirType::Bool,
            kind: HirExprKind::BoolLiteral(true),
        };
        let rhs = make_int_lit(&mut ctx, 1, HirType::I32);
        let _ = check(&mut ctx, ArithOp::Add, lhs, rhs, Span::dummy_test());
        assert_eq!(ctx.errors.len(), 1);
    }
}
```

Tout est auto-contenu : pas de `impl Analyzer`, juste une fonction qui prend
son contexte. Testable en isolation.

#### C.2. Un fichier d'emit — `codegen/emit/expr/arith.rs`

```rust
//! Arithmetic binary operators in LLVM IR.
//!
//! Assumes HIR invariants: lhs.ty == rhs.ty (casts were inserted by sema).

use axle_hir::{ArithOp, HirExpr, HirType};
use inkwell::values::BasicValueEnum;
use crate::cg_ctx::CgCtx;
use crate::error::CodegenError;

pub fn emit<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    op: ArithOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lhs_val = ctx.codegen_expression(lhs)?;
    let rhs_val = ctx.codegen_expression(rhs)?;

    if result_ty.is_integer() {
        emit_int(ctx, op, lhs_val, rhs_val)
    } else if result_ty.is_float() {
        emit_float(ctx, op, lhs_val, rhs_val)
    } else {
        // HIR invariant: sema would have rejected this.
        unreachable!("arith on non-numeric after sema: {:?}", result_ty)
    }
}

fn emit_int<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    op: ArithOp,
    lhs: BasicValueEnum<'ctx>,
    rhs: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = lhs.into_int_value();
    let r = rhs.into_int_value();
    let b = &ctx.builder;
    let v = match op {
        ArithOp::Add => b.build_int_add(l, r, "iadd"),
        ArithOp::Sub => b.build_int_sub(l, r, "isub"),
        ArithOp::Mul => b.build_int_mul(l, r, "imul"),
        ArithOp::Div => b.build_int_signed_div(l, r, "idiv"),
        ArithOp::Mod => b.build_int_signed_rem(l, r, "imod"),
    }.map_err(|_| CodegenError::llvm("int arith failed"))?;
    Ok(v.into())
}

fn emit_float<'ctx>(
    ctx: &mut CgCtx<'ctx>,
    op: ArithOp,
    lhs: BasicValueEnum<'ctx>,
    rhs: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let l = lhs.into_float_value();
    let r = rhs.into_float_value();
    let b = &ctx.builder;
    let v = match op {
        ArithOp::Add => b.build_float_add(l, r, "fadd"),
        ArithOp::Sub => b.build_float_sub(l, r, "fsub"),
        ArithOp::Mul => b.build_float_mul(l, r, "fmul"),
        ArithOp::Div => b.build_float_div(l, r, "fdiv"),
        ArithOp::Mod => b.build_float_rem(l, r, "fmod"),
    }.map_err(|_| CodegenError::llvm("float arith failed"))?;
    Ok(v.into())
}
```

Court, focalisé, aucune décision de typage (le HIR l'a déjà prise).
`unreachable!` protège l'invariant — si un bug de sema émet un HIR incohérent,
ça crash clairement au bon endroit au lieu de produire du mauvais LLVM IR
silencieusement.

#### C.3. Le dispatch central — `pass4_typecheck/expr/mod.rs`

```rust
//! Expression type-checking dispatch.
//!
//! One match on ExpressionKind. Each arm delegates to a thematic module.
//! No `_` arm → Rust forces exhaustive handling.

use axle_ast::{Expression as AstExpr, ExpressionKind};
use axle_hir::HirExpr;
use crate::sema_ctx::SemaCtx;

mod literals;
mod identifier;
mod this_expr;
mod arith_binary;
mod cmp_binary;
mod logic_binary;
mod bit_binary;
mod range_binary;
mod string_concat;
mod unary;
mod field_access;
mod safe_field_access;
mod index_access;
mod scoped_path;
mod function_call;
mod method_call;
mod new_expr;
mod malloc_expr;
mod struct_init;
mod array_init;
mod tuple_init;
mod string_interp;
mod lambda;
mod match_expr;
mod ternary;
mod assignment;
mod compound_assignment;
mod incdec;
mod cast;
mod type_check;
mod deref;
mod addr_of;
mod spawn;
mod async_block;
mod await_expr;
mod block_expr;
mod error_expr;

pub fn check_expression(ctx: &mut SemaCtx, expr: &AstExpr) -> HirExpr {
    let span = expr.span;
    match &expr.kind {
        ExpressionKind::IntLiteral(v)         => literals::int_literal(ctx, *v, span),
        ExpressionKind::FloatLiteral(v)       => literals::float_literal(ctx, *v, span),
        ExpressionKind::BoolLiteral(b)        => literals::bool_literal(ctx, *b, span),
        ExpressionKind::CharLiteral(c)        => literals::char_literal(ctx, *c, span),
        ExpressionKind::StringLiteral(s)      => literals::string_literal(ctx, s, span),
        ExpressionKind::NullLiteral           => literals::null_literal(ctx, span),
        ExpressionKind::StringInterpolation(parts) => string_interp::check(ctx, parts, span),
        ExpressionKind::Identifier(n)         => identifier::check(ctx, n, span),
        ExpressionKind::This                  => this_expr::check(ctx, span),

        ExpressionKind::Binary { left, op, right } =>
            dispatch_binary(ctx, left, op, right, span),
        ExpressionKind::Unary { op, operand } =>
            unary::check(ctx, op, operand, span),

        ExpressionKind::FieldAccess { object, field } =>
            field_access::check(ctx, object, field, span),
        ExpressionKind::SafeFieldAccess { object, field } =>
            safe_field_access::check(ctx, object, field, span),
        ExpressionKind::IndexAccess { object, index } =>
            index_access::check(ctx, object, index, span),
        ExpressionKind::ScopedPath { namespace, name } =>
            scoped_path::check(ctx, namespace, name, span),

        ExpressionKind::FunctionCall { callee, args, generic_args } =>
            function_call::check(ctx, callee, args, generic_args, span),
        ExpressionKind::MethodCall { object, method, args, generic_args } =>
            method_call::check(ctx, object, method, args, generic_args, span),

        ExpressionKind::New { class_name, args, generic_args } =>
            new_expr::check(ctx, class_name, args, generic_args, span),
        ExpressionKind::Malloc { target_type, count } =>
            malloc_expr::check(ctx, target_type, count, span),
        ExpressionKind::StructInit { name, fields } =>
            struct_init::check(ctx, name, fields, span),
        ExpressionKind::ArrayInit(elements) =>
            array_init::check(ctx, elements, span),
        ExpressionKind::TupleInit(elements) =>
            tuple_init::check(ctx, elements, span),

        ExpressionKind::AddressOf(inner) => addr_of::check(ctx, inner, span),
        ExpressionKind::Dereference(inner) => deref::check(ctx, inner, span),

        ExpressionKind::Cast { expr, target_type } =>
            cast::check(ctx, expr, target_type, span),
        ExpressionKind::TypeCheck { expr, check_type } =>
            type_check::check(ctx, expr, check_type, false, span),
        ExpressionKind::TypeCheckNot { expr, check_type } =>
            type_check::check(ctx, expr, check_type, true, span),

        ExpressionKind::Ternary { condition, then_expr, else_expr } =>
            ternary::check(ctx, condition, then_expr, else_expr, span),
        ExpressionKind::Match { value, arms } =>
            match_expr::check(ctx, value, arms, span),

        ExpressionKind::Lambda { params, body, is_async } =>
            lambda::check(ctx, params, body, *is_async, span),

        ExpressionKind::Assignment { target, value } =>
            assignment::check(ctx, target, value, span),
        ExpressionKind::CompoundAssignment { target, op, value } =>
            compound_assignment::check(ctx, target, op, value, span),

        ExpressionKind::PostIncrement(e) => incdec::check_post_inc(ctx, e, span),
        ExpressionKind::PostDecrement(e) => incdec::check_post_dec(ctx, e, span),
        ExpressionKind::PreIncrement(e)  => incdec::check_pre_inc(ctx, e, span),
        ExpressionKind::PreDecrement(e)  => incdec::check_pre_dec(ctx, e, span),

        ExpressionKind::Spawn(inner)      => spawn::check(ctx, inner, span),
        ExpressionKind::AsyncBlock(block) => async_block::check(ctx, block, span),
        ExpressionKind::Await { future, timeout } =>
            await_expr::check(ctx, future, timeout, span),

        ExpressionKind::Block(block) => block_expr::check(ctx, block, span),

        ExpressionKind::Error => error_expr::propagate(ctx, span),

        // HIR-only variants never appear here.
        ExpressionKind::ArenaAllocate { .. }
        | ExpressionKind::RefcountIncrement { .. }
        | ExpressionKind::RefcountDecrement { .. } =>
            unreachable!(
                "pass4 saw a HIR-only AST variant at {:?}; parser should not produce these",
                span
            ),
    }
}

fn dispatch_binary(
    ctx: &mut SemaCtx,
    left: &AstExpr,
    op: &axle_ast::BinaryOp,
    right: &AstExpr,
    span: axle_common::Span,
) -> HirExpr {
    use axle_ast::BinaryOp::*;
    let lhs = check_expression(ctx, left);
    let rhs = check_expression(ctx, right);
    match op {
        Add => {
            if lhs.ty.is_string() || rhs.ty.is_string() {
                string_concat::check(ctx, lhs, rhs, span)
            } else if lhs.ty.is_numeric() && rhs.ty.is_numeric() {
                arith_binary::check(ctx, axle_hir::ArithOp::Add, lhs, rhs, span)
            } else {
                ctx.err(crate::error::SemanticError::invalid_operands("+", &lhs.ty, &rhs.ty, span));
                HirExpr::error_of(ctx.alloc_node_id(), lhs.ty.clone(), span)
            }
        }
        Sub => arith_binary::check(ctx, axle_hir::ArithOp::Sub, lhs, rhs, span),
        Mul => arith_binary::check(ctx, axle_hir::ArithOp::Mul, lhs, rhs, span),
        Div => arith_binary::check(ctx, axle_hir::ArithOp::Div, lhs, rhs, span),
        Mod => arith_binary::check(ctx, axle_hir::ArithOp::Mod, lhs, rhs, span),

        Eq    => cmp_binary::equality(ctx, axle_hir::CmpOp::Eq, lhs, rhs, span),
        NotEq => cmp_binary::equality(ctx, axle_hir::CmpOp::NotEq, lhs, rhs, span),
        Less      => cmp_binary::ordering(ctx, axle_hir::CmpOp::Less, lhs, rhs, span),
        LessEq    => cmp_binary::ordering(ctx, axle_hir::CmpOp::LessEq, lhs, rhs, span),
        Greater   => cmp_binary::ordering(ctx, axle_hir::CmpOp::Greater, lhs, rhs, span),
        GreaterEq => cmp_binary::ordering(ctx, axle_hir::CmpOp::GreaterEq, lhs, rhs, span),

        And => logic_binary::check(ctx, axle_hir::LogicOp::And, lhs, rhs, span),
        Or  => logic_binary::check(ctx, axle_hir::LogicOp::Or, lhs, rhs, span),

        BitAnd => bit_binary::check(ctx, axle_hir::BitOp::And, lhs, rhs, span),
        BitOr  => bit_binary::check(ctx, axle_hir::BitOp::Or, lhs, rhs, span),
        BitXor => bit_binary::check(ctx, axle_hir::BitOp::Xor, lhs, rhs, span),
        ShiftLeft  => bit_binary::check(ctx, axle_hir::BitOp::Shl, lhs, rhs, span),
        ShiftRight => bit_binary::check(ctx, axle_hir::BitOp::Shr, lhs, rhs, span),

        Range          => range_binary::check(ctx, false, lhs, rhs, span),
        RangeInclusive => range_binary::check(ctx, true,  lhs, rhs, span),
    }
}
```

### D. Glossaire rapide

| Terme | Signification |
|-------|---------------|
| AST | Abstract Syntax Tree, produit par le parser, immutable. |
| HIR | High-level Intermediate Representation, produit par le sema, consommé par codegen. |
| HirExpr | Expression typée dans le HIR. Toujours typée (pas `Option<Type>`). |
| CFG | Control-Flow Graph, calculé en Pass 6 pour l'analyse mémoire. |
| ScopeTree | Arbre des scopes lexicaux, remplace `SymbolTable`. |
| HirTypeEnv | Environnement nom → TypeId, remplace `SymbolTable` côté types. |
| LocalEnv | Environnement nom → LocalId à l'intérieur d'une fonction. |
| TypeId / FunctionId / LocalId | Newtypes `u32` (cf. `rules/core.md` §3.1). |
| SourceMap | Table des fichiers source, résout `(SourceId, offset) → (path, line, col)`. |
| Thème | Un fichier dans `pass4_typecheck/expr/` ou `codegen/emit/expr/`, responsable d'**un** ExpressionKind. |
| Walker générique | `AstVisit` / `HirVisit` — trait unique, implémentable partout. |

### E. Ce qui **ne** change pas

- Le parser (`axle_parser`) — son AST est l'entrée, pas touché.
- Le lexer (`axle_lexer`) — zero changement.
- Le runtime (`axle_runtime`) — inchangé, consumé via FFI.
- La stdlib Axle (`axle_stdlib`) — les fichiers `.axle` sont les mêmes.
- Les tests unitaires Axle (samples `compile_pass` / `compile_fail`) — préservés.

---

## Conclusion

L'architecture actuelle du sema/codegen d'Axle porte les séquelles d'une
croissance organique :

- Le sema **mute** l'AST au lieu de produire une IR.
- Trois « tables » séparées (`CallGraph`, `FieldResolution`, `OwnershipMap`)
  font office de contrat sema/codegen, au lieu d'un HIR typé.
- Six walkers indépendants re-implémentent la descente d'AST, chacun avec ses
  trous (TryCatch, Synchronized, Lambda, …).
- Les spans ne portent pas de `SourceId`, d'où un `span_shift.rs` de 300 lignes
  qui est une bombe à retardement.
- L'ownership/allocation spec (`AXLE_COMPLETE_LANGUAGE_SPECIFICATION.md`) n'est
  pas implémentée : tout `new` tombe en Heap, `mut<T>` rate les mutations
  indirectes, `shared<T>` n'est pas tracée.

La proposition :

1. **Un HIR typé** (`axle_hir`) comme contrat explicite, immutable, complet.
2. **Un seul walker générique** (trait + walk_* libres), remplace les 6 copies.
3. **Un seul type-check** (Pass 4) qui produit le HIR en un walk, supprime
   Pass 2/Pass 3 dupliquées et Pass 6 verify.
4. **Un vrai `SourceMap`** avec `SourceId`, supprime `span_shift.rs`, supprime
   `u32::MAX` sentinelle.
5. **Une pass mémoire modulaire** (CFG → escape → ownership → storage → move
   check → borrow check → refcount → drop), implémente la spec d'ownership.
6. **Des thèmes isolés** — un fichier par `ExpressionKind`, testables en
   isolation, dispatch central exhaustif sans `_`.

Le résultat : **une architecture où la plupart des bugs d'aujourd'hui sont
structurellement impossibles**. Un match qui oublie un cas → ça ne compile
pas. Un type pas résolu → le HIR ne se construit pas. Une map NodeId → clé
typée, collisions impossibles. Un pointeur flou → le HIR en a 3 variantes
distinctes.

Le plan de migration en 8 phases (§7) préserve strictement les tests
existants et introduit chaque changement de manière contrôlée, sans big-bang.

---

*Document produit le 17 avril 2026 — rapport d'audit et de réarchitecture
pour les modules `axle_sema` et `axle_codegen` du projet Axle.*
