# Axle compiler — Audit & refactoring architectural

> Rapport d'audit consolidé sur l'état actuel du compilateur Axle —
> avec un focus sur les modules **sema** et **codegen**, les contrats
> d'ownership, les strings hardcodées, le CI/CD, et un plan de refonte
> par vagues pour atteindre la qualité production.
>
> **Audience** : mainteneurs Axle (toi), futurs contributeurs publics.
> **Objectif** : que cette refonte rende le code stable, prévisible,
> testable et prêt pour l'open-source.

---

## Sommaire

1. [Résumé exécutif](#1-résumé-exécutif)
2. [Méthode et périmètre](#2-méthode-et-périmètre)
3. [État de l'architecture actuelle](#3-état-de-larchitecture-actuelle)
4. [Problèmes identifiés](#4-problèmes-identifiés)
   - 4.1 [Problèmes structurels — sema](#41-problèmes-structurels--sema)
   - 4.2 [Problèmes algorithmiques — sema](#42-problèmes-algorithmiques--sema)
   - 4.3 [Bugs et risques — sema](#43-bugs-et-risques--sema)
   - 4.4 [Ownership et mémoire](#44-ownership-et-mémoire)
   - 4.5 [Problèmes structurels — codegen](#45-problèmes-structurels--codegen)
   - 4.6 [Problèmes algorithmiques — codegen](#46-problèmes-algorithmiques--codegen)
   - 4.7 [Bugs et risques — codegen](#47-bugs-et-risques--codegen)
   - 4.8 [HIR et axle_common](#48-hir-et-axle_common)
   - 4.9 [CI/CD et tests](#49-cicd-et-tests)
   - 4.10 [Strings hardcodées — cartographie](#410-strings-hardcodées--cartographie)
5. [Architecture cible](#5-architecture-cible)
6. [Plan algorithmique complet](#6-plan-algorithmique-complet)
7. [Polish — doublons, helpers, constantes](#7-polish)
8. [CI/CD — améliorations requises](#8-cicd--améliorations-requises)
9. [Plan de migration en vagues](#9-plan-de-migration-en-vagues)
10. [Contraintes à conserver](#10-contraintes-à-conserver)
11. [Annexes](#11-annexes)

---

## 1. Résumé exécutif

### 1.1 Verdict de prod-readiness

**Statut actuel : NON prêt pour la production publique.**

L'architecture du compilateur Axle est **conceptuellement saine** —
le pipeline `parser → sema → codegen` est correctement séparé en
crates, les couches L1-L4 sont déclarées, l'audit interne v4/v5 a
déjà landé un nombre considérable de réfactorings (HIR-first,
`HirVisit` partout, `RuntimeCall` builder, `HirAllocBuilder`,
`labels.rs` centralisé, factories d'erreurs, escape analysis sur HIR,
splits par thématique dans `expr/` et `stmt/`). C'est un **socle
solide** sur lequel construire.

Cependant, plusieurs dettes structurelles bloquent la qualité
production :

1. **God-objects résiduels** — `SemaCtx` et `HirCodegen` restent des
   contextes monolithiques. Les vagues 2.5 (extract `LowerCtx`) et 5
   (extract `EmitState` lifetime-correct) sont **partiellement
   landées et explicitement marquées « queued »** dans la doc. Le
   `LowerCtx` actuel est juste un alias `type LowerCtx = SemaCtx;` —
   aucune contrainte de borrow ni de phase n'est encore exprimée
   dans le système de types.

2. **Doubles sources de vérité** — `NamingCache` mixe `IdTable`
   (immutable après pre-pass) et `SignatureTable` (mutable pendant
   lowering) sur la même struct, et 78 call sites consomment
   directement `ctx.naming.<field>` au lieu de slices typées.
   `fn_return_types` (NamingCache) duplique l'information de
   `program.functions[id].return_type`. `stdlib_handle_classes` est
   stocké sur `ctx.naming.sigs` ET sur `ctx.program`. Ces
   redondances **ne sont pas couvertes par des invariants de
   synchronisation** — un futur contributeur peut créer une
   divergence silencieuse.

3. **Bugs latents non bloquants mais non corrigés** — `current_this`
   en codegen est résolu par **comparaison de string** sur le nom du
   param (`p.name == "self"`) alors qu'on pourrait s'appuyer sur
   `f.kind.class()` qui est déjà calculé. `resolve_method` fait du
   linear scan O(N) à chaque hop d'héritage alors que
   `TypeIndices::class_defs` existe déjà côté codegen. Le
   pattern-walker `bind_for_pattern` est un **stub dégénéré** qui
   exécute le corps de la boucle exactement une fois pour les
   itérables non-`Range` — silencieux et incorrect, mais non
   diagnostiqué.

4. **Trous CI/CD majeurs** — les **trois scripts de garde**
   (`tools/check_layers.sh`, `check_no_dummy_span.sh`,
   `check_no_debug_format_in_diag.sh`) **ne sont appelés par aucun
   job CI**. Le harness `tests/integration_samples.rs` ne fait
   tourner que le lexer + le parser sur les 90+ samples Axle, et
   **skippe explicitement les samples `compile_fail`**. Aucun test
   automatisé ne vérifie qu'un sample `compile_pass` produit
   effectivement un binaire ni qu'un `compile_fail` rejette bien.
   C'est le trou de couverture le plus dangereux pour un projet qui
   se veut public.

5. **Code mort potentiel** — `crates/axle_sema/src/hir_builder/ownership/flow.rs`
   (649 LOC) est documenté comme « skeleton non wired » et n'émet en
   pratique qu'E0506 (use-after-free trivial). Les diagnostics
   E0501/E0504/E0505/E0508 sont définis mais ne sont déclenchés
   sur aucun sample. Soit on l'active derrière un feature flag, soit
   on le retire.

6. **Strings d'erreur non centralisées** — `axle_codegen` a déjà un
   `error::msg` mais ~25 `format!(...)` inline subsistent dans
   `concurrency.rs`, `allocation.rs`, `expr.rs`, `functions.rs`,
   `builtins.rs`, `misc.rs`, `mod.rs`. La règle « zéro inline
   `format!` au site du diagnostic » documentée dans `CLAUDE.md`
   n'est pas systématiquement respectée.

7. **Layer violation tolérée** — `axle_codegen → axle_ast` est
   encore listé dans `KNOWN_VIOLATIONS` du script `check_layers.sh`,
   et le script lui-même n'est pas exécuté en CI. La règle R-06 du
   spec 00-SETUP est donc activement enfoncée sans signal.

### 1.2 Verdict par module

| Crate | LOC | Verdict | Bloquants principaux |
|---|---|---|---|
| `axle_common` | 803 | ✅ **prêt** | ABI bien centralisée. Quelques magic strings dans `binary/` à remonter. |
| `axle_diagnostics` | ~1k | ✅ **prêt** (non audité en profondeur) | RAS connu. |
| `axle_lexer` | ~1.5k | ✅ **prêt** (non audité en profondeur) | RAS connu. |
| `axle_parser` | ~6k | ✅ **prêt** (non audité en profondeur) | RAS connu. |
| `axle_ast` | ~5k | ✅ **prêt** (non audité en profondeur) | L1 pur, OK. |
| `axle_hir` | ~3.6k | ⚠️ **acceptable** | `naming.rs` propre, `indices.rs` bien fait. `stdlib_metadata.rs` (480 LOC) lookup O(M×F) signalé. |
| **`axle_sema`** | **~14.7k** | ❌ **non prêt** | God-object `SemaCtx`, `LowerCtx` alias non finalisé, `flow.rs` skeleton, double sources de vérité. |
| **`axle_codegen`** | **~8.8k** | ⚠️ **acceptable, à finir** | `EmitState` partiel, `current_this` par nom, MVP TryCatch + spawn restreint, helpers manquants. |
| `axle_runtime` | ~1.4k | ✅ **prêt** (non audité en profondeur) | RAS connu, modèle mémoire stable. |
| `axle_stdlib`, `axle_stdlib_macros` | ~10k | ⚠️ (non audité en profondeur) | Hors scope. |
| `axle_cli` | ~1.5k | ⚠️ (non audité en profondeur) | Hors scope. |
| `axle_lsp` | ~5k | ⚠️ (non audité en profondeur) | Voir audit existant §3 — 13 BUG-LSP-* ouverts. |

### 1.3 Effort estimé pour atteindre la production

Pour un développeur senior à plein temps :

- **Vague 1 (sécurisation CI + invariants)** — 2-3 jours
- **Vague 2 (split SemaCtx → IdTable / SignatureTable / LowerCtx
  réels)** — 1 semaine
- **Vague 3 (split HirCodegen → ProgramCtx + EmitState
  lifetime-correct)** — 1 semaine
- **Vague 4 (centralisation des strings + helpers + cleanup mort)**
  — 3-4 jours
- **Vague 5 (TryCatch real + Range stdlib + spawn élargi)** — 2-3
  semaines
- **Vague 6 (closure de `axle_codegen → axle_ast` + LSP Phase 5
  salsa)** — 2-3 semaines

**Total minimum pour 1.0 publique** : **6-8 semaines** à plein temps,
avec relectures.

---

## 2. Méthode et périmètre

### 2.1 Documentation lue

- `CLAUDE.md` (à la racine) — guide d'instructions au modèle, règles
  de conventions
- `.claude/docs/00-SETUP.md` — workspace, layering L1-L4, 8 règles
  architecturales R-01 à R-08
- `.claude/docs/04-SEMA.md` — pipeline AST → HIR cible
- `.claude/docs/06-CODEGEN.md` — pipeline HIR → LLVM cible
- `.claude/docs/09-MEMORY.md` — modèle mémoire, ownership, arenes,
  refcount
- `.claude/audit/AXLE_AUDIT.md` — audit consolidé (sema/codegen/ABI,
  LSP, async, imports)
- `.claude/roadmap/remaining.md` — ledger des items ouverts
- `.claude/rules/core.md` — règles de qualité Rust

### 2.2 Code lu

- **`axle_sema`** (intégral pour les fichiers principaux) :
  `lib.rs`, `error.rs` (54+ factories), `hir_builder/{mod, passes,
  ctx, scope, function*, type_def, types}.rs`, `hir_builder/expr/{mod,
  calls}.rs` + énumération des autres, `hir_builder/stmt/mod.rs`,
  `hir_builder/{flow/mod, return_type, exception_check, range_check,
  escape}.rs`, `hir_builder/ownership/{mod, consume, mutate, flow}.rs`,
  `hir_builder/stdlib_class/{mod, free_function}.rs`, `tests/{mod,
  core, error_cases}.rs`
- **`axle_codegen`** (intégral pour les fichiers principaux) :
  `lib.rs`, `error.rs` (30+ factories), `labels.rs`, `abi_resolver.rs`,
  `hir_codegen/{mod, expr, stmt, functions, calls, allocation,
  builtins, misc, mem, runtime_call, pending}.rs`,
  `hir_codegen/{concurrency partiel, control partiel}.rs`
- **`axle_common`** : `abi.rs` (677 LOC), `lib.rs`, `lang.rs`,
  `node_id.rs`
- **`axle_hir`** : `naming.rs` (130 LOC), exploration de la liste de
  fichiers
- **CI/CD** : `.github/workflows/ci.yml`, `.gitlab-ci.yml`,
  `.gitlab/ci/{test, build, release}.yml`, `tools/check_*.sh`,
  `Cargo.toml` workspace
- **Tests** : `tests/integration_samples.rs`, énumération de
  `tests/samples/{compile_pass, compile_fail, pending_features,
  problems}/**/*.axle`

### 2.3 Code non audité en profondeur

`axle_lexer`, `axle_parser`, `axle_ast`, `axle_runtime`,
`axle_stdlib`, `axle_stdlib_macros`, `axle_cli`, `axle_lsp`,
`axle_diagnostics`. Ces modules sont signalés comme stables ou
hors scope — leur audit nécessiterait un tour dédié.

### 2.4 Greps systématiques effectués

- `panic!`, `unwrap()`, `.expect(` → en production hors tests
- `format!("` → cartographie des strings inline
- `"__axle`, `"axle_`, `"std/`, `"hir` → strings hardcodées
- `TypeId::new(0)`, `FunctionId::new(0)` → sentinelles douteuses
- `TODO`, `FIXME`, `MVP`, `HACK` → markers de dette

---

## 3. État de l'architecture actuelle

### 3.1 Vue d'ensemble du pipeline

```
                   ┌─────────────────────────────┐
                   │ axle_cli                    │  L4 — Interface
                   │ (clap, orchestration)       │
                   └──────┬──────────────────────┘
                          │
            ┌─────────────┼─────────────┐
            ▼             ▼             ▼
    ┌──────────────┐ ┌─────────┐ ┌──────────────┐
    │ axle_parser  │ │ axle_   │ │ axle_codegen │  L2/L3
    │  (lex+parse) │ │  sema   │ │  (HIR→LLVM)  │
    └──────┬───────┘ └────┬────┘ └──────┬───────┘
           │              │             │
           ▼              ▼             ▼
       Vec<Token>     HirProgram    LLVM Module
                                         │
                                         ▼
                                   ┌──────────┐
                                   │ ld.lld   │
                                   │ link     │
                                   └────┬─────┘
                                        │
                                        ▼
                                   exe + axle_runtime.a
                                        + axle_stdlib.a
```

### 3.2 Couches L1-L4 (déclaratif)

```
L1 DOMAIN  (pur, zéro dep externe)
  axle_common      — Span, NodeId, AxleType, ABI, lang.{Mutability, OwnershipKind}
  axle_ast         — AST nodes, Visitor trait, BinaryOp, UnaryOp, Declaration
  axle_hir         — HIR nodes, HirVisit/HirVisitMut, naming, stdlib_metadata
  axle_diagnostics — Span, source mapping, diagnostic primitives

L2 ANALYSIS  (passes pures, dépend de L1 uniquement)
  axle_lexer       — Tokenization (logos)
  axle_parser      — Recursive descent + Pratt → AST
  axle_sema        — AST → HIR + ownership/exception/type/escape walkers

L3 GENERATION  (codegen + runtime, dépend de L1+L2)
  axle_codegen        — HIR → LLVM IR + binary
  axle_runtime        — libaxle_runtime.a (arena, refcount, mutex, exception, FFI)
  axle_stdlib         — Stdlib bitcode + FFI native
  axle_stdlib_macros  — #[axle_native] proc-macro

L4 INTERFACE  (CLI + LSP, dépend de L1+L2+L3)
  axle_cli  — clap, pipeline orchestration, error display
  axle_lsp  — Language Server Protocol
```

**Violation actuellement tolérée** : `axle_codegen` a `axle_ast`
en `[dev-dependencies]` (pour ses tests) — c'est documenté comme
légacie via `KNOWN_VIOLATIONS=("axle_codegen:axle_ast")` dans
`tools/check_layers.sh`.

### 3.3 Pipeline sema actuel (état du code)

```
 build_hir_with_opts(ast, AnalyzeOptions)
        │
        ▼
 ┌──────────────────────────────────────────────────────────────┐
 │ build_with_ctx(ast, SemaCtx)                                 │
 │                                                              │
 │  PASS 0  synthesize_imports(ctx, ast)                        │
 │          │  walk every `use` decl                            │
 │          │  → stdlib_class::synthesize() pour chaque leaf    │
 │          │  alloue TypeId + FunctionId pour stdlib classes   │
 │                                                              │
 │  PASS 1  passes::preregister_ids(ctx, ast)                   │
 │          │  RegisterVisitor : DeclarationVisitor             │
 │          │  → réserve FunctionId/TypeId pour chaque decl     │
 │          │  → push placeholder HirFunction                   │
 │          │  → détecte E0003 duplicate                        │
 │                                                              │
 │  PASS 2  passes::preregister_signatures(ctx, ast)            │
 │          │  SignatureVisitor : DeclarationVisitor            │
 │          │  → résout return_type via types::resolve_type     │
 │          │  → fill HirFunction.return_type/params/span       │
 │          │  → naming.sigs.fn_return_types[fid] = ty          │
 │                                                              │
 │  PASS 3  passes::lower_declarations(ctx, ast)                │
 │          │  LowerVisitor : DeclarationVisitor                │
 │          │  → function::convert / convert_method / _ctor     │
 │          │  → type_def::struct_def / class_def / …           │
 │          │  → écrase placeholder via program.set_function    │
 │                                                              │
 │  ─────────  if ctx.errors non-empty → return Err  ──────────│
 │                                                              │
 │  CHECK 4  escape::promote_stack_allocations(&mut program)    │
 │          │  EscapeCollector (HirVisit)  + StackPromoter      │
 │          │    (HirVisitMut)                                  │
 │          │  HeapAlloc non échappé → StackAlloc                │
 │                                                              │
 │  CHECK 5  ownership::check(&program, errors)                 │
 │          │  consume::check_function (ParamCounter)           │
 │          │  mutate::check_function  (MutationTracker)        │
 │          │  flow::check_function    (lattice — skeleton)     │
 │                                                              │
 │  CHECK 6  exception_check::check(&program, errors)           │
 │          │  ExceptionVisitor + catch_stack                    │
 │                                                              │
 │  CHECK 7  flow::check(&program, errors)                      │
 │          │  bool_condition / break_continue / bare_return    │
 │          │  reachable_return                                 │
 │                                                              │
 │  CHECK 8  return_type::check(&program, errors)               │
 │          │  ReturnTypeChecker  (E0001 type mismatch)         │
 │                                                              │
 │  CHECK 9  range_check::check(&program, errors)               │
 │          │  rejette `a..b` standalone hors for-of            │
 │                                                              │
 │  DEBUG    ctx.program.assert_well_formed()                   │
 │           ctx.program.validate_references()                  │
 │                                                              │
 │  → Ok(program) ou Err(errors)                                │
 └──────────────────────────────────────────────────────────────┘
```

### 3.4 Pipeline codegen actuel (état du code)

```
 Compiler::compile_hir_to_module(hir, ctx, name, meta)
        │
        ▼
 HirCodegen::new(ctx, name, meta, hir)
        │
        ▼  initialize_native, set_triple, type_mapper.set_stdlib_handle_classes
 HirCodegen::compile(hir)
        │
        ▼
 ┌──────────────────────────────────────────────────────────────┐
 │ PASS 0  decl_types::declare_all(self, hir)                   │
 │         │  pour chaque (TypeId, HirTypeDef) :                │
 │         │  → context.opaque_struct_type("T.{name}")          │
 │         │  → set_body() en topological order                 │
 │                                                              │
 │ PASS 1  for f in hir.functions : functions::declare(self,f)  │
 │         │  effective_return_type(f)                          │
 │         │  type_mapper.function_type(ret, params)            │
 │         │  module.add_function(f.name, fn_ty)                │
 │         │  push sur cg.functions                             │
 │                                                              │
 │ INDEX   self.indices = TypeIndices::compute(hir)             │
 │         │  constructors / class_bases / class_defs /         │
 │         │  class_by_name                                     │
 │                                                              │
 │ PASS 2  for (i, f) in hir.functions :                        │
 │           if f.is_native { continue; }                       │
 │           functions::emit_body(self, i, f)                   │
 │           │                                                  │
 │           ├─ entry BB + position_at_end                      │
 │           ├─ reset_per_function_state() (EmitState)          │
 │           ├─ current_this  ← f.params.first().name=="self"   │
 │           ├─ current_class ← f.kind.class()                  │
 │           ├─ bind_parameters → alloca + store par param      │
 │           ├─ defer_stack.push(Vec::new())                    │
 │           ├─ stmt::lower_block(body)                         │
 │           │   └─ pour chaque stmt → stmt::lower()            │
 │           │       └─ chaque arm dispatche par HirStmtKind    │
 │           │           ├─ Return    → flush_pending_defers    │
 │           │           ├─ If        → lower_if (then/else/merge)│
 │           │           ├─ While     → loops::while_stmt       │
 │           │           ├─ DoWhile   → loops::do_while         │
 │           │           ├─ ForLoop   → loops::for_loop         │
 │           │           ├─ ForOf     → loops::for_of_range OU  │
 │           │           │              lower_degenerate_loop   │
 │           │           ├─ Switch    → lower_switch            │
 │           │           ├─ Throw     → exceptions::throw_stmt  │
 │           │           ├─ TryCatch  → exceptions::try_catch   │
 │           │           ├─ Sync      → synchronized            │
 │           │           ├─ SuperCall → misc::super_call         │
 │           │           ├─ Defer     → push sur defer_stack    │
 │           │           └─ Free / Block / VariableDecl …       │
 │           ├─ if !terminated : flush_pending_defers + default │
 │           └─ defer_stack.pop()                               │
 │                                                              │
 │ → Ok(())                                                     │
 └──────────────────────────────────────────────────────────────┘
```

### 3.5 Forces actuelles (à PRÉSERVER)

L'architecture actuelle a des **bonnes propriétés** qu'il faut
expressément ne pas casser pendant le refactor :

1. **Dispatchers exhaustifs sans `_` wildcard** sur `HirExprKind`,
   `HirStmtKind`, `HirCallTarget`. La règle `wildcard_enum_match_arm
   = "deny"` au niveau workspace force tout nouveau variant à être
   géré explicitement dans chaque consommateur. **C'est le principal
   garde-fou anti-régression du compilateur.**

2. **`HirVisit` partout** comme glue de walking. Tous les checkers
   sema et tous les analysers (escape, ownership, exception, type,
   flow) rident le même trait — ajouter une variante HIR brise le
   build dans tous les consommateurs jusqu'à traitement explicite.

3. **Centralisations existantes solides** :
   - `axle_common::abi::{stdlib_symbol, stdlib_naming, mod_path,
     fn_name, symbol, printf_spec, RUNTIME_FUNCTIONS}` — cf.
     §3.1 du present rapport
   - `axle_codegen::labels` — 60+ constantes + factories pour les
     labels LLVM
   - `axle_codegen::error::msg` + `axle_sema::SemanticError::*`
     factories pour les messages d'erreur
   - `axle_hir::naming` pour les conventions de nom HIR

4. **Phase pré-pass à 3 passes (RegisterVisitor / SignatureVisitor
   / LowerVisitor)** réussit à découpler la déclaration de la
   définition, ce qui rend la compilation **indépendante de l'ordre
   de déclaration** dans le source. Forward-references et
   mutuellement-récursives marchent.

5. **`HirAllocBuilder` + `RuntimeCall` builder** unifient les patterns
   d'allocation et d'appel runtime — `Heap`/`Stack`/`Arena`/`Shared`
   passent par le même chemin avec un seul `kind` qui pilote le
   strategy.

6. **`build_entry_alloca`** force chaque alloca dans le bloc d'entrée
   de la fonction LLVM, ce qui est la condition sine qua non pour
   `mem2reg` et évite les overflows de stack dans les boucles
   (BUG-CG-25 fermé).

7. **TypeIndices** précalcule en O(1) `constructors`, `class_bases`,
   `class_defs`, `class_by_name` une seule fois, et est en lecture
   seule pendant l'émission.

8. **Tests par module + samples Axle isolés** par catégorie
   (`compile_pass/{arrays, oop, control_flow, …}`,
   `compile_fail/import_errors/`, `pending_features/`, `problems/`).
   La séparation est claire — il manque juste un harness qui les
   exécute toutes (cf. §4.9).

### 3.6 Faiblesses persistantes (cibles du refactor)

Avant de plonger dans les détails (§4), résumons les axes :

| Axe | État | Ciblé par |
|---|---|---|
| `SemaCtx` god-object | `LowerCtx = SemaCtx` (alias) | §5.2 |
| `HirCodegen` god-object | `EmitState` extrait, mais pas lifetime-bound | §5.3 |
| `NamingCache` mixe Id+Sig | Split logique fait, call sites pas migrés | §5.2 |
| Doubles sources de vérité | `fn_return_types`, `stdlib_handle_classes` | §5.2 |
| `current_this` par nom de param | Comparaison string `=="self"` | §4.7 |
| `resolve_method` linear scan | O(N) par hop d'héritage | §4.2 |
| `flow.rs` ownership skeleton | 650 LOC partiellement actif | §4.4 |
| Strings inline `format!` | ~25 sites hors `error::msg` | §4.10 |
| Layer violation `codegen→ast` | Toléré + script jamais run | §4.9 + §8 |
| CI ne run pas les samples | `compile_pass`/`fail` jamais exec | §4.9 + §8 |
| Scripts garde orphelins | check_layers, check_no_dummy_span, … | §8 |
| TryCatch MVP drop catches | Roadmap Priority 1 | §4.7 |
| `bind_for_pattern` stub | Boucle exécutée 1× au lieu d'iter | §4.7 |


---

## 4. Problèmes identifiés

> Chaque problème est tagué avec un identifiant `P-SEMA-NN`,
> `P-CG-NN`, `P-CI-NN`, etc. pour pouvoir y faire référence dans la
> suite du document et dans le futur tracker.

### 4.1 Problèmes structurels — sema

#### `P-SEMA-01` — `LowerCtx` est un alias trompeur

**Constat.** Dans `crates/axle_sema/src/hir_builder/ctx.rs:136` :

```rust
pub type LowerCtx = SemaCtx;
```

Le but documenté de la vague 2.5 est de séparer phase-3
(lowering) de la persistance program-wide. Aujourd'hui, `LowerCtx`
n'est qu'un nom différent pour le même type — **aucune contrainte
de borrow ni de phase n'est exprimée**. N'importe quel sous-module
`expr/*.rs` peut muter `program.types`, `naming.ids.functions_by_name`,
`stdlib_meta`, etc. Rien ne garantit que la phase 3 ne réécrive pas
des entrées que la phase 1 avait posées.

**Impact.** Un futur contributeur peut introduire un bug subtil
en mutant accidentellement `naming.ids` pendant un lowering
d'expression — la doc dit "read-only afterwards" mais le compilateur
ne le force pas.

**Cible.** Cf. §5.2 — un vrai `LowerCtx` qui borrow `&IdTable`
read-only, possède `&mut SignatureTable + &mut HirProgram + &mut
ScopeEnv + &mut ErrorSink`.

#### `P-SEMA-02` — `SemaCtx` mixe trois cycles de vie

`SemaCtx` agrège dans la même struct :

| Cycle de vie | Champs |
|---|---|
| **Program-wide persistant** | `program`, `errors`, `naming`, `stdlib_meta`, `is_stdlib_module` |
| **Per-function transient** | `scope`, `current_locals`, `current_class`, `current_self_param`, `next_local_id`, `next_param_id` |
| **Compteur monotone** | `next_hir_node_id` |

Ils se trouvent atomiquement gérés par `save_function_state` /
`restore_function_state`. La doc le revendique comme un non-goal
(§ "Reviewer-sweep items deliberately skipped" dans
remaining.md), mais c'est exactement ce qui pousse `LowerCtx`
vers l'alias dégénéré.

**Impact.** Tout sous-module a accès à 100 % de l'état, ce qui
empêche le borrow-checker de signaler des incohérences (par exemple
un walker phase-3 qui muterait un `IdTable` censé être figé).

#### `P-SEMA-03` — `NamingCache` mixe IdTable et SignatureTable

Bien que la doc présente les deux structures séparément
(`IdTable` immutable post-pre-pass, `SignatureTable` mutable
pendant lowering), la struct enveloppante les colle dans un seul
champ. 78 call sites consomment `ctx.naming.ids.X` ou `ctx.naming.sigs.Y`
directement. Aucune fonction de phase 3 n'a `&IdTable + &mut
SignatureTable` dans sa signature — toutes prennent `&mut SemaCtx`.

**Impact.** Les invariants documentés (« `IdTable` ne grandit pas
après pre-pass ») ne sont **pas type-checkable**. Un futur
contributeur peut ajouter un `ctx.naming.ids.functions_by_name.insert(...)`
dans `expr/calls.rs` sans déclencher d'avertissement.

#### `P-SEMA-04` — Double source de vérité pour les return types

Le pre-pass `preregister_signatures` insère le return type dans
deux endroits :
- `ctx.naming.sigs.fn_return_types[fid] = ty.clone()`
- `ctx.program.functions[fid].return_type = ty`

`fn_return_type()` lit le **premier** puis fall back au second.

**Impact.** Si une passe ultérieure modifie `program.functions[fid].return_type`
sans mettre à jour `fn_return_types`, deux call sites différents
verront deux valeurs différentes. Pire : un bug de codegen pourrait
émettre une signature LLVM incompatible avec le vrai HIR car
codegen lit `f.return_type` direct.

**Solution proposée.** Une seule source — `program.functions[fid]`
— et `fn_return_types` supprimé. Le pre-pass écrit directement la
signature complète dans le placeholder.

#### `P-SEMA-05` — `stdlib_handle_classes` stocké à deux endroits

Dans `stdlib_class::synthesize` :

```rust
ctx.naming.sigs.stdlib_handle_classes.insert(type_id);
ctx.program.stdlib_handle_classes.insert(type_id);
```

Codegen lit `cg.hir.stdlib_handle_classes`, sema lit
`ctx.naming.sigs.stdlib_handle_classes`. **Aucun assert ne garantit
qu'ils restent en sync.**

**Solution proposée.** Une seule source — `program.stdlib_handle_classes`.
Sema l'utilise via `ctx.program.stdlib_handle_classes`.

#### `P-SEMA-06` — Trois walks AST séparés (préenregistrement)

Le pipeline actuel walk l'AST trois fois :
1. `preregister_ids(ctx, ast)` — RegisterVisitor
2. `preregister_signatures(ctx, ast)` — SignatureVisitor
3. `lower_declarations(ctx, ast)` — LowerVisitor

**Impact.** O(3 × N) au lieu de O(N) sur un AST de N déclarations.
Pour les deux premiers walks (qui ne touchent pas les corps), c'est
légèrement gaspilleur — ~1 ms supplémentaire sur un programme
moyen, ~30 ms sur un gros projet de 50k LOC.

**Acceptabilité.** Le coût est dominé par le walk LLVM, donc
**négligeable en pratique**. Mais la complexité conceptuelle (3
visitors qui se passent l'état de manière implicite via `SemaCtx`)
mérite peut-être une fusion en deux passes (cf. §5.2).

#### `P-SEMA-07` — `passes.rs` fait 723 lignes pour 3 visitors

Mélange : 3 fonctions d'entrée (30 L), helpers (100 L),
SignatureVisitor (110 L), RegisterVisitor (240 L), LowerVisitor
(200 L).

**Solution.** Split en `passes/{mod, helpers, register, signature,
lower}.rs`.

#### `P-SEMA-08` — `ctx.rs` fait 547 lignes pour le god-object + helpers

Mélange : définitions des structs, méthodes (alloc_*_id,
begin_function, save/restore, err, intern_string, make_expr,
make_error, lookup_*, walk_args_for_errors, type_name,
pretty_type_id, pretty_type, is_subclass_or_same,
is_assignable_in), tests.

**Solution.** Split en `ctx/{mod, naming, snapshot, lookup,
factories, scoping}.rs` selon la classification §5.2.

#### `P-SEMA-09` — `expr/mod.rs` fait 510 lignes (dispatcher + tests)

Le dispatcher `convert_expression` est exhaustif et bien rangé,
mais il occupe 165 lignes suivies de 350 lignes de tests dans le
même fichier. La doc revendique explicitement « do not split »
(reviewer-sweep S3-005), mais on peut au moins isoler les tests
dans `expr/dispatcher_tests.rs` ou un fichier voisin.

#### `P-SEMA-10` — `function.rs` (303 LOC) et `function_builder.rs` (253 LOC) — duplication

Deux fichiers nommés très proches. La distinction documentée :
- `function.rs` : `convert`, `convert_method`, `convert_constructor`,
  `convert_destructor` — chaque fonction lourde (~70 lignes), en
  partie redondantes (préambule, body lowering, locals drain).
- `function_builder.rs` : `HirFunctionBuilder` — wrapper unifié.

**Constat.** Les 4 `convert_*` font chacun :
1. `ctx.begin_function()`
2. Bind self / params
3. Lower body
4. `take_current_locals()`
5. Construire `HirFunction { ... }`

Le `HirFunctionBuilder` est censé factoriser cela mais coexiste
avec les fonctions dispersées. Cf. §7.1 doublon `D-01`.

### 4.2 Problèmes algorithmiques — sema

#### `P-SEMA-11` — `resolve_method` linear scan O(N) par hop d'héritage

Dans `crates/axle_sema/src/hir_builder/expr/calls.rs:289` :

```rust
let base = ctx.program.types.iter().find_map(|(id, def)| {
    if *id == class {
        if let HirTypeDef::Class { base, .. } = def {
            return *base;
        }
    }
    None
})?;
resolve_method(ctx, base, method)
```

Pour une chaîne d'héritage de profondeur D et N types totaux,
chaque appel a un coût O(N × D). Côté codegen, le même travail
passe déjà par `cg.indices.class_defs` en O(1).

**Solution.** Calculer un `TypeIndices` cible de sema (analogue à
celui de codegen) et l'exposer sur `ctx.program.indices` (ou une
struct dérivée). Cf. §5.2.

#### `P-SEMA-12` — `StdlibMetadata::lookup_*` O(M × F)

Signalé dans audit existant comme non bloquant tant que la stdlib
< 50 modules. Aujourd'hui : ~6 modules. Acceptable.

**À surveiller.** Quand stdlib > 30 modules, ajouter un
`HashMap<&str, &HirFunctionExport>` global et un
`HashMap<&str, &HirClassExport>` pour `find_class_any_module`.

#### `P-SEMA-13` — `flow::check_function` (ownership) walk linéaire sans fixpoint

Le tracker dans `ownership/flow.rs` documente :
> Loops walk their body once with the entry state — sufficient for a
> first iteration; full fixpoint is queued.

**Risque.** Sur une boucle qui consume un `own<T>` à l'itération N
> 1 (interdit), le walker peut louper le bug si le consume n'est
pas visible au premier passage. Inversement, peut marquer comme
`MaybeConsumed` à tort.

**Statut.** Non bloquant tant que `flow::check` est désactivé
(cf. P-SEMA-14).

### 4.3 Bugs et risques — sema

#### `P-SEMA-14` — `flow::check_function` activé alors que skeleton

Dans `ownership/mod.rs::check` :

```rust
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native { continue; }
        consume::check_function(f, errors);
        mutate::check_function(f, errors);
        flow::check_function(program, f, errors);   // ← actif !
    }
}
```

Et `flow.rs` dit :
> The current check has no false positives on the existing samples.

**Risque.** « no false positives **on the existing samples** » est
un test vide — les samples actuels ne couvrent pas les patterns
sur lesquels le walker ferait du faux positif (boucles avec
`own<T>`, branches dispermutées). Activer un walker non
fixpointé en prod est un risque de **rejet à tort** de programmes
valides chez les utilisateurs.

**Solution proposée** :
- Soit sortir `flow::check_function` derrière un feature flag
  `--check-flow-ownership` désactivé par défaut.
- Soit le retirer entièrement (option agressive) tant que la
  fixpoint analysis n'est pas landée.

#### `P-SEMA-15` — `ScopeEnv::expect("at least one frame")` en production

Dans `scope.rs:95` :

```rust
let top = self.frames.last_mut()
    .expect("ScopeEnv must always have at least one frame");
```

Invariant maintenu par convention. Aucun test ne vérifie qu'un
mauvais usage en interne ne casse l'invariant.

**Solution.** Soit retourner un `Result<(), InternalError>`, soit
laisser le `expect` mais ajouter un debug-assert au `enter`/`exit`
qui bloque en cas de pop une frame de trop.

#### `P-SEMA-16` — `var_decl::expect("initializer present")`

Dans `stmt/var_decl.rs:181`. À vérifier dans la phase de polish —
est-ce vraiment un invariant garanti par le parser ?

#### `P-SEMA-17` — `range_check` n'attrape pas `for-of` sur receivers non-Range non-iter

Le doc revendique :
> Reject standalone `a..b` — range only has a codegen lowering as
> the iterable of a for-of / for-in.

Mais dans `stmt.rs::lower_block` codegen, **toute** `ForOf` dont
l'iterable n'a pas un `HirType::Range(_)` tombe sur
`bind_for_pattern` + `lower_degenerate_loop` — qui exécute le
corps **une seule fois** (cf. P-CG-11).

**Risque.** Un programme utilisateur :

```axle
let items: ArrayList<i32> = ...;
for (const x of items) {
    println(x);
}
```

est `range_check`-OK et codegen exécute `println(x)` une seule
fois avec `x = 0`. **Bug silencieux, sans diagnostic.**

**Solution proposée.** `range_check::check` doit également
rejeter `for-of`/`for-in` sur n'importe quel receiver autre que
`Range` jusqu'à ce que le iterator-protocol soit landé. Sinon,
émettre `CodegenError::Unsupported` côté codegen pour ce cas-là.

### 4.4 Ownership et mémoire

#### `P-OWN-01` — `consume.rs` est un counter, pas une analyse de flot

Pour un `own<T>`, le counter compte les références à ce param.
L'invariant à respecter est :
> Le param est consumé **au plus une fois** sur **chaque chemin
> d'exécution**, jamais plus.

Le counter rejette à tort `if (cond) { consume(p); } else {
consume(p); }` (count = 2, mais sur chaque chemin, p est consumé
une seule fois — programme correct).

**Solution.** Soit accepter le counter avec sa limitation documentée
+ noter le faux-positif possible, soit basculer sur le lattice de
`flow.rs` (avec ses propres bugs §P-SEMA-14).

#### `P-OWN-02` — `mutate.rs` ne distingue pas les écritures conditionnelles

Le tracker compte les *occurrences syntaxiques* de mutation, pas
les chemins. `mut<T> p` muté seulement dans `if (cond) { p.x = 1; }`
est considéré « mutable utilisé », OK. Mais si la mutation est dans
une branche `unreachable` (`if (false)`), elle compte aussi.
Acceptable au sens spec, à noter.

#### `P-OWN-03` — Pas de check que `current_self_param` est le bon ParamId

`function::convert_method` set `ctx.current_self_param = Some(...)`
au top du body. Aucun walker ne vérifie qu'aucune lecture
ulterieure ne tombe sur `Param(0)` quand `current_self_param`
serait `Some(other_id)` — le contrat dépend de la convention.

**Risque.** Si jamais un futur contributeur permet de réordonner
les params, `Param(0)` ≠ self.

**Solution.** Définir un `HirSelfRef` HIR-typed plutôt que d'utiliser
un `Param(id)` brut.

#### `P-OWN-04` — `flow.rs` magic biases

```rust
const PARAM_BIAS: u64 = 1;
const LOCAL_BIAS: u64 = 1 << 32;
```

Sérialisation (kind, id) dans une seule HashMap. Devrait être une
enum ou un tuple :

```rust
#[derive(Hash, Eq, PartialEq, Clone, Copy)]
enum BindingKey { Local(u32), Param(u32) }
```

#### `P-OWN-05` — `escape::promote_stack_allocations` re-clone le program

Documenté comme « split-borrow ». À vérifier dans le code que c'est
vraiment fait. Si oui OK.

#### `P-OWN-06` — Aucun test de use-after-free de pointeur brut sur un sample

`flow.rs::check_function` est censé attraper :

```axle
let p: ptr<User> = malloc<User>(1);
free(p);
println(p[0].name);   // ← use after free attendu
```

Mais le walker n'est pas exhaustivement testé sur ce pattern.

**Solution.** Sample
`tests/samples/compile_fail/ownership/use_after_free.axle`.

#### `P-OWN-07` — `axle_arena_reset` jamais émis automatiquement

Doc 09-MEMORY §10 :
> Arena scope pinning at function entry / exit — today arenas are
> per-thread; per-request reset is wired in the HTTP runtime, but
> the compiler doesn't emit `axle_arena_reset` at request boundaries
> automatically.

**Risque.** Un programme qui fait beaucoup d'allocations arena et
ne reset jamais → fuite mémoire effective. Le runtime ne free
qu'au shutdown (`axle_arena_free_all`).

**Solution.** Roadmap (déjà tracké). À court terme, documenter
clairement dans le README utilisateur.

### 4.5 Problèmes structurels — codegen

#### `P-CG-01` — `HirCodegen` agrège program-wide + per-function

Dans `mod.rs:127` :

```rust
pub(crate) struct HirCodegen<'ctx, 'hir> {
    /* ... 9 program-wide champs ... */
    pub(crate) state: EmitState<'ctx>,   // ← per-function, inline field
}
```

`EmitState::default()` est swappé par `reset_per_function_state()`,
qui asserte que `loop_stack` et `defer_stack` sont vides. C'est
un **runtime check** — le borrow-checker ne peut pas le forcer.

**Solution.** Cf. §5.3 — extraire `ProgramCtx` (program-wide) +
`EmitFnCtx<'ef>` (per-fn) avec `'ef: 'fn-body` qui rendrait toute
fuite cross-function un compile error.

#### `P-CG-02` — `mod.rs` est gros (550 LOC) et fait trop

Mélange : structs `LoopContext`/`EmitState`/`HirCodegen` (100 L),
entry points (25 L), `impl HirCodegen::new` + `into_module` (35 L),
17 helpers (270 L), `compile()` (50 L).

**Solution.** Split en `mod.rs` (top-level) + `helpers.rs` ou
`builders/`.

#### `P-CG-03` — `current_this` tracké par nom de param

```rust
cg.state.current_this = f.params.first()
    .filter(|p| p.name == naming::SELF_PARAM_NAME)   // string compare
    .map(|p| p.id.0);
```

`SELF_PARAM_NAME = "self"`. Si un user nomme un param `self` dans
une free fn par mégarde, `current_this` est set à tort. Bug latent.

**Solution proposée** :

```rust
cg.state.current_this = if f.kind.class().is_some() {
    f.params.first().map(|p| p.id.0)
} else {
    None
};
```

Ou mieux, ajouter un champ explicite `self_param: Option<ParamId>`
sur `HirFunction` quand `kind.class().is_some()`.

#### `P-CG-04` — Pas de séparation "expressions feuilles" vs composites

`expr.rs` fait 204 lignes pour le dispatcher principal. Les
literals (Int/Float/Bool/Char/String/Null) sont lowered inline
dans `expr.rs`. Le reste delegate à des sous-modules. Inconsistant
— soit tout est inline, soit tout délégué.

**Solution.** Créer `hir_codegen/literals.rs` qui contient ces 3
fonctions. Cf. §5.3.

#### `P-CG-05` — `pending.rs` regroupe 4 variants Unsupported

Bon pattern (un seul endroit pour les TODO) — à conserver tant
que la liste reste petite.

### 4.6 Problèmes algorithmiques — codegen

#### `P-CG-06` — `bind_parameters` build_alloca direct (skip `build_entry_alloca`)

```rust
let alloca = cg.builder.build_alloca(llvm_ty, &p.name)?;
```

Devrait être `cg.build_entry_alloca` comme tous les autres sites.
À l'appel actuel, on est déjà positionné au entry BB donc OK, mais
le risque est de laisser un précédent — le futur contributeur qui
copie la fonction peut le déplacer.

**Solution.** Toujours router via `cg.build_entry_alloca` pour
respecter R-INV-04.

#### `P-CG-07` — `emit_stdlib_system_call` fall back silencieux à `unit_placeholder`

```rust
Ok(site.try_as_basic_value().left().unwrap_or_else(|| cg.unit_placeholder()))
```

Si la stdlib system fn `now()` retourne i64, mais que par bug LLVM
ne produit pas de basic value, on retourne `i8 0`. Type incohérent
silencieux.

**Solution.** Utiliser `cg.call_basic_value(site, "...")` qui
retourne `Err`.

#### `P-CG-08` — `HirCallTarget::Constructor` traité comme `heap_alloc`

Dans `calls.rs:31` :

```rust
HirCallTarget::Constructor(ty) => super::allocation::heap_alloc(cg, *ty, args),
```

Sans passer par escape analysis. Si sema avait promu la
construction en `StackAlloc`, le HIR utiliserait `HirExprKind::StackAlloc`,
pas `HirExprKind::Call(Constructor)`. **À tracer où ce variant est émis**
— si c'est synthétique pour `Foo(args)` (sans `new`), commenter.

#### `P-CG-09` — `RuntimeCall` ne supporte que ptr/int args

Le builder a `arg_ptr` et `arg_int`. Pas de `arg_float`,
`arg_struct` (par valeur). Aucun runtime symbol n'a actuellement
de tels args, donc OK — mais la limite est implicite.

**Solution.** Documenter dans le doc-comment.

### 4.7 Bugs et risques — codegen

#### `P-CG-10` — `bind_for_pattern` est un stub dégénéré

Dans `stmt.rs::lower` pour `HirStmtKind::ForOf` / `ForIn` non-range :

```rust
bind_for_pattern(cg, pattern)?;
lower_degenerate_loop(cg, body)
```

`lower_degenerate_loop` exécute le corps **une seule fois** avant
de brancher sur `exit_bb`. **Le programme utilisateur ne fait pas
ce qu'il croit** — `for (const x of items)` exécute le corps une
seule fois avec `x = 0`.

**Risque.** Bug silencieux qui peut passer en prod. Aucun
`Unsupported` n'est émis. Ce risque est documenté dans le doc-comment
mais c'est insuffisant.

**Solution proposée.**
- **Court-terme** : transformer en `CodegenError::Unsupported(
  "for-of / for-in over non-range iterable — iterator protocol
  lowering pending")`
- **Moyen-terme** : implémenter le iterator protocol via stdlib.

#### `P-CG-11` — TryCatch MVP drop les catches

Dans `exceptions::try_catch_stmt` (existant), le catch est un
stub : `__axle_throw + unreachable`. Documenté comme Priority 1
dans roadmap.

**Risque utilisateur.** Un programme utilisateur qui fait :

```axle
try {
    risky();
} catch (Foo e) {
    println("caught");
}
```

S'attend à ce que le catch soit honoré. Aujourd'hui, le throw
abort le process. **Décalage entre la sémantique source et le
comportement runtime.**

**Solution.** Soit documenter comme MVP (déjà fait), soit émettre
un warning à la compilation : « try-catch is not yet honoring
catches in this build ».

#### `P-CG-12` — `lower_int_literal` truncates `value as u64`

```rust
Ok(int_ty.const_int(value as u64, true).into())
```

Pour un `value: i64 = -1`, `value as u64 = u64::MAX`. Le 3e
argument `true` indique signed et `const_int` fait le sign-extend
ou trunc selon `int_ty.get_bit_width()`. Pour i8 / i16, le trunc
est correct au sens des bits — mais conceptuellement, `int_ty
.const_int(value as u64, true)` avec une valeur hors plage de
l'int_ty produit silencieusement une wrap.

**Solution.** Sema doit valider la plage avant codegen. Si une
sema-clean program peut quand même émettre un IntLiteral hors
plage, on a un bug sema en amont.

#### `P-CG-13` — `merge_bb` après `if` sans successeur → `unreachable`

Dans `stmt::lower_if` :

```rust
cg.builder.position_at_end(merge_bb);
if merge_bb.get_first_use().is_none() {
    cg.builder.build_unreachable()?;
}
```

OK fonctionnellement, mais ça pollue le module avec des blocs
unreachable inutiles. Le passage `mem2reg` les nettoie, donc OK
en pratique.

#### `P-CG-14` — `spawn` Method/Builtin/Lambda/Import → Unsupported

Dans `concurrency::resolve_target` :

```rust
HirCallTarget::Constructor(_)
| HirCallTarget::Method { .. }
| HirCallTarget::Builtin(_)
| HirCallTarget::Lambda(_)
| HirCallTarget::Import(_) => {
    return Err(unsupported(
        "spawn only supports top-level functions in this MVP",
    ));
}
```

Documenté en roadmap. Programmes utilisateur qui font
`spawn obj.method(args)` rejetés à juste titre.

#### `P-CG-15` — `range_binary`, `async_block`, `lambda`, `type_check` → Unsupported

Dans `pending.rs`. Documenté.

#### `P-CG-16` — `HirCallTarget::Lambda` / `Import` → `internal_err`

Dans `calls.rs:37` :

```rust
HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => Err(internal_err(
    msg::call_target_not_implemented(std::mem::discriminant(target)),
)),
```

Pour le sema, ces variants surfacent quand un import non-stdlib
est appelé (`HirCallTarget::Import(ImportId::new(0))` placeholder).
Codegen devrait alors émettre `Unsupported`, pas `Internal`. À
vérifier la classification.

#### `P-CG-17` — `RtcArgs` allocations dans `lower_args` répétées

Voir §7.1 D-04 pour la solution helper.

### 4.8 HIR et axle_common

#### `P-HIR-01` — `HirCallTarget::Import(ImportId::new(0))` placeholder

Dans `expr/calls.rs::function_call` (sema) :

```rust
HirCallTarget::Import(axle_hir::ImportId::new(0))
```

Un `ImportId` placeholder uniforme pour tout import non-stdlib.
Aucune méthode ne peut distinguer deux imports différents.

**Risque.** Si le user fait `use a::foo;` et `use b::foo as bar;`
et appelle `bar(...)`, on émet `Import(0)` — codegen ne sait pas
quel symbole appeler.

**Solution.** Allouer un vrai `ImportId` par binding et stocker
la mapping `imports_by_id: HashMap<ImportId, ResolvedImport>` sur
`HirProgram`.

#### `P-HIR-02` — `HirType::Error` peut atteindre codegen via certaines paths

Doc revendique :
> `HirType::Error` short-circuits. Once sema emits a diagnostic
> carrying `HirType::Error`, every downstream check must absorb it
> silently (no cascade). The `assert_well_formed` debug check
> enforces "no `HirType::Error` reaches codegen".

Mais `assert_well_formed` n'est appelé qu'en `debug_assertions`
(release skip). En prod-build, un bug sema qui laisse passer
`HirType::Error` peut atteindre codegen et lever un `internal_err`
runtime.

**Solution.** `assert_well_formed` doit aussi être appelé en
release, mais retourner `Err(...)` au lieu de panic.

#### `P-COMMON-01` — `binary/mod.rs` strings hardcodées

```rust
const BUILD_BASE_DIR: &str = "axle_build";
fn find_axle_lib(target, ...) → "axle_stdlib" / "axle_runtime"
                              → env: "AXLE_STDLIB" / "AXLE_RUNTIME"
```

Devraient être dans `axle_common::abi::libraries` (nouveau module)
ou un autre namespace centralisé.

### 4.9 CI/CD et tests

#### `P-CI-01` — `tools/check_layers.sh` jamais appelé en CI

Le script existe, accepte les violations légacie via
`KNOWN_VIOLATIONS`, et exit 1 si une nouvelle apparaît. **Mais aucun
job dans `.github/workflows/ci.yml` ni dans `.gitlab/ci/*.yml` ne
l'invoque.**

**Impact.** Une régression de layering passe sans alerte.

**Solution.** Ajouter un job `test:layers` dans `.gitlab/ci/test.yml`
+ une étape dans `.github/workflows/ci.yml` :

```yaml
test:layers:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  script: ./tools/check_layers.sh
```

#### `P-CI-02` — `tools/check_no_dummy_span.sh` jamais appelé

Idem. Un futur contributeur peut introduire un `Span::dummy()` en
production sans alerte. Ajouter en CI.

#### `P-CI-03` — `tools/check_no_debug_format_in_diag.sh` jamais appelé

Idem. Un `format!("{:?}", ty)` peut polluer un diagnostic
utilisateur sans alerte. Ajouter en CI.

#### `P-CI-04` — `integration_samples.rs` ne teste que lexer + parser

```rust
// Skip compile_fail samples for lexer tests
if name.contains("compile_fail") { continue; }
```

Et pas de fonction `test_samples_sema` ni `test_samples_codegen`
ni `test_samples_run`. **Trou majeur** :
- Aucun sample `compile_pass` n'est validé end-to-end
  (sema → codegen → exec).
- Aucun sample `compile_fail` n'est validé (assertion qu'il
  produit bien une erreur sema attendue).
- Aucun sample `pending_features` n'est documenté comme tel —
  un futur contributeur peut promouvoir un fichier dans
  `compile_pass` sans s'apercevoir qu'il ne marche pas.

**Solution.** Cf. §8 pour le harness complet.

#### `P-CI-05` — Pas de cache cargo sur GitHub Actions

`.github/workflows/ci.yml` n'a pas de step `cache cargo`. Chaque
run rebuild from scratch — ~10 min wallclock. GitLab CI a le cache
cargo. À porter sur GitHub.

```yaml
- uses: Swatinem/rust-cache@v2
  with:
    workspaces: ". -> target"
```

#### `P-CI-06` — Pas de `cargo-deny` / `cargo-audit`

Aucun check de vulnérabilités sur les dépendances ni de licence.

**Solution.** Ajouter un job `audit` :

```yaml
audit:
  steps:
    - uses: actions-rust-lang/audit@v1
```

#### `P-CI-07` — Pas de coverage report

Pas de `cargo-llvm-cov` ni de tarpaulin. Pour un projet public,
au moins une métrique par crate est utile pour signaler le code
mort.

**Solution.** Ajouter un job nightly + rapport dans GitLab Pages.

#### `P-CI-08` — Pas de bench scheduled (criterion)

Le workspace `Cargo.toml` mentionne criterion mais aucun job ne
le run. Un projet compilateur prod-ready a besoin de signaler les
régressions de perf (sur `cargo run -p axle_cli -- build big.axle`).

**Solution.** Job hebdomadaire qui run criterion et compare au
baseline. Hors scope court terme.

#### `P-CI-09` — `--all-targets` désactivé pour clippy

Dans `.gitlab/ci/test.yml` :

```yaml
# `--all-targets` flags pre-existing issues in some integration
# test files (unused imports, approx_constant) that aren't
# touched by the production code. Keep clippy on the library
# surface for now; clean those up in a dedicated MR before
# tightening this.
- cargo clippy --workspace -- -D warnings
```

**Trou.** Le code des tests n'est pas linted. Un futur
contributeur peut introduire un test avec `unwrap()` partout.

**Solution.** Nettoyer les warnings existants (mentionnés
explicitement) et activer `--all-targets`.

#### `P-CI-10` — GitHub Actions Windows utilise `choco` pour LLVM

```yaml
choco install llvm --version=18.1.8
```

Choco est lent et instable. Préférer un download direct depuis
`releases.llvm.org` ou un cache binary. Acceptable mais fragile.

#### `P-CI-11` — Pas de check-format isolé sur GitLab

`test:fmt` existe sur GitLab. ✅ OK.

#### `P-CI-12` — Le `compile_fail` n'est pas distingué de `compile_pass` à l'exécution

Le harness ne vérifie pas que `compile_fail/X.axle` produit
**l'erreur attendue** (par code `E0NNN`). Un sample qui bug
"n'importe comment" passe le test.

**Solution.** Annoter chaque sample `compile_fail` avec un commentaire
machine-readable :

```axle
// EXPECT_ERROR: E0002
// EXPECT_HINT: did you mean `another_function`?
fn main() : void {
    let x = unknown_function();
}
```

Et le harness parse + matche.

### 4.10 Strings hardcodées — cartographie

> Inventaire produit par grep sur `crates/axle_codegen/src` et
> `crates/axle_sema/src`. Les hits dans `mod tests`, `#[test]`, et
> les fichiers explicitement centraux (`labels.rs`, `error::msg`,
> `axle_common::abi::*`) sont exclus.

#### Sema — strings hardcodées hors centralisation

```
crates/axle_sema/src/hir_builder/ctx.rs:518   "println"  (test only — OK)
crates/axle_sema/src/hir_builder/ctx.rs:521   "__string_concat"  (test only — OK)
crates/axle_sema/src/hir_builder/ctx.rs:526   "std/io"  (test only — OK)
```

Le module sema est globalement propre côté strings. La règle
documentée « factories nommées sur SemaCtx » est respectée.

#### Codegen — strings hardcodées hors `error::msg`

| Fichier | Ligne | String | Verdict |
|---|---|---|---|
| `concurrency.rs` | 98 | `"axle_spawn_i64 must return an i64"` | À déplacer dans `error::msg` |
| `concurrency.rs` | 118 | `"axle_await_i64 must return an i64"` | À déplacer dans `error::msg` |
| `concurrency.rs` | 155 | `"spawn only supports top-level functions in this MVP"` | OK (Unsupported feature label) |
| `concurrency.rs` | 173 | `"spawn on a stdlib handle class is not supported..."` | OK (Unsupported feature label) |
| `concurrency.rs` | 199 | `"spawn expression must be a direct function call..."` | OK (Unsupported feature label) |
| `concurrency.rs` | 266 | `"axle_raw_alloc must return a pointer"` | À déplacer dans `error::msg` |
| `concurrency.rs` | 520 | `format!("await cannot yet produce {:?}", other)` | **Violation `check_no_debug_format_in_diag.sh`** — utiliser `pretty_type` |
| `allocation.rs` | 177 | `format!("cannot compute sizeof({:?}) for runtime alloc", st)` | **Violation idem**. Et inline `format!`. |
| `allocation.rs` | 188 | `format!("runtime allocator '{}' returned void", runtime_sym)` | À déplacer dans `error::msg::runtime_alloc_void` |
| `expr.rs` | 42 | `format!("<GlobalId({})>", id.0)` | OK (formatage de placeholder) |
| `expr.rs` | 160 | `format!("string id {} out of range", id)` | À déplacer dans `error::msg::string_id_out_of_range` |
| `expr.rs` | 163 | `format!("interior NUL in string literal: {}", e)` | À déplacer |
| `mod.rs` | 183 | `format!("LLVM native target init failed: {}", e)` | À déplacer |
| `functions.rs` | 121 | `"tail_returns set but body has no result expression"` | À déplacer (constant `msg::TAIL_RETURNS_NO_RESULT`) |
| `functions.rs` | 138 | `format!("param index {} missing on LLVM function", i)` | À déplacer |
| `misc.rs` | 78 | `"super(...) outside of a class method..."` | À déplacer |
| `misc.rs` | 83 | `"super(...) in a class with no base"` | À déplacer |
| `misc.rs` | 86-89 | `format!("super(...): base class TypeId({}) has no constructor", base_id.0)` | À déplacer |
| `builtins.rs` | 258 | `format!("no system signature for '{}'", other)` | À déplacer |
| `decl_types.rs` | 28 | `format!("T.{}", name)` | OK — naming LLVM convention, pas un diagnostic |
| `match_expr.rs` | 102 | `format!("match arm pattern — {}", what)` | OK — Unsupported feature label, mais pourrait être centralisé |
| `error.rs` | 302 | `"hir_codegen: call target not yet implemented: {:?}"` | À retirer le préfixe `hir_codegen:` (déjà dans le contexte) et remplacer le `{:?}` |
| `stmt.rs` | 339 | `"break outside loop"` | À déplacer |
| `stmt.rs` | 351 | `"continue outside loop"` | À déplacer |

#### `axle_common::binary` — strings hardcodées

```
crates/axle_codegen/src/binary/mod.rs:27   const BUILD_BASE_DIR: &str = "axle_build";
crates/axle_codegen/src/binary/mod.rs:309  Comment doc: stem (e.g. "axle_stdlib")
crates/axle_codegen/src/binary/mod.rs:398  find_axle_lib(target, "axle_stdlib", "AXLE_STDLIB")
crates/axle_codegen/src/binary/mod.rs:403  find_axle_lib(target, "axle_runtime", "AXLE_RUNTIME")
```

À déplacer dans un nouveau module `axle_common::abi::libraries` :

```rust
pub mod libraries {
    pub const STDLIB_LIB_STEM: &str = "axle_stdlib";
    pub const RUNTIME_LIB_STEM: &str = "axle_runtime";
    pub const STDLIB_ENV_VAR: &str = "AXLE_STDLIB";
    pub const RUNTIME_ENV_VAR: &str = "AXLE_RUNTIME";
    pub const BUILD_DIR: &str = "axle_build";
}
```

#### Total

- **Sema** : ~3 hits (tous dans des tests) — **propre**.
- **Codegen** : ~22 hits hors `labels.rs` / `error::msg` /
  `axle_common::abi::*`. À centraliser via un nouveau bloc dans
  `error::msg`.
- **`binary/mod.rs`** : 4-5 strings de noms de lib / env vars à
  remonter dans `axle_common`.

Cf. §7.3 pour la liste exhaustive des cibles + un patch d'exemple.

---

## 5. Architecture cible

### 5.1 Vue d'ensemble (avant / après)

#### Avant (actuel)

```
                  ┌──────────────────────────────────┐
                  │           SemaCtx                │
                  │  (god-object, &mut everywhere)   │
                  ├──────────────────────────────────┤
                  │  program: HirProgram             │
                  │  errors: Vec<SemanticError>      │
                  │  scope: ScopeEnv                 │
                  │  current_locals: Vec<HirLocal>   │
                  │  is_stdlib_module: bool          │
                  │  naming: NamingCache             │ ◄── Phase 1 + 2
                  │    .ids: IdTable                 │
                  │    .sigs: SignatureTable         │
                  │  stdlib_meta: StdlibMetadata     │
                  │  current_class: Option<TypeId>   │
                  │  current_self_param: ParamId     │
                  │  next_hir_node_id: u32           │
                  │  next_local_id: u32              │
                  │  next_param_id: u32              │
                  └──────────────────────────────────┘
                              ▲
                              │ &mut SemaCtx (== &mut LowerCtx alias)
                              │
        ┌─────────────┬───────┴────────┬──────────────┐
        │             │                │              │
   passes::      expr/*.rs       stmt/*.rs       function*.rs
   {register,
    signature,
    lower}.rs

   * tout le monde voit tout
   * les invariants "IdTable read-only après pre-pass" non type-checkable
   * save/restore_function_state à la main
```

#### Après (cible)

```
       ┌────────────────────────────┐    ┌──────────────────────────────┐
       │     SemaProgram            │    │     SemaPipeline             │
       │  (program-wide owned data) │    │  (orchestrator entry points) │
       ├────────────────────────────┤    ├──────────────────────────────┤
       │  program: HirProgram       │    │  fn analyze(ast, opts)       │
       │  errors: ErrorSink         │    │    → SemaProgram             │
       │  ids: IdTable              │ ←── │  fn analyze_with_stdlib(...) │
       │  sigs: SignatureTable      │    │  fn analyze_stdlib_module(...)│
       │  stdlib_meta: StdlibMeta   │    └──────────────┬───────────────┘
       │  is_stdlib_module: bool    │                   │
       └────────────────────────────┘                   │
              │                                          │
              │ ─────  pre-pass walks ────►              │
              │ (RegisterVisitor, SignatureVisitor)     │
              │   write to ids + sigs + program          │
              ▼                                          ▼
       ┌─────────────────────────┐             ┌─────────────────────────┐
       │  After pre-pass:        │             │   LowerCtx<'p>          │
       │   ids       — frozen    │   ─borrow→  │  (per-fn lowering)      │
       │   sigs      — frozen    │             ├─────────────────────────┤
       │   program   — mut       │             │ ids:    &'p IdTable     │
       │                         │             │ sigs:   &'p SigTable    │
       │                         │             │ program:&'p mut HirProg │
       └─────────────────────────┘             │ scope:  ScopeEnv        │
                                                │ locals: Vec<HirLocal>   │
                                                │ class:  Option<TypeId>  │
                                                │ self_p: Option<ParamId> │
                                                │ ids_gen:IdAllocator     │
                                                │ errors: &'p mut Sink    │
                                                └────────┬────────────────┘
                                                         │
                                  &mut LowerCtx<'p>      │
                                                         ▼
                              expr/*.rs   stmt/*.rs   function*.rs
                              type_def.rs

  * IdTable est `&` tant qu'on est en phase 3
  * SignatureTable peut rester `&` ou `&mut` selon le sous-pass
  * pas de save/restore — chaque function reçoit un fresh LowerCtx
```

### 5.2 Refonte sema — découpage

#### 5.2.1 Nouveaux fichiers / arborescence cible

```
crates/axle_sema/src/
├── lib.rs                       (5 fns publiques, ~50 LOC)
├── pipeline.rs                  (NEW — orchestre les passes)
│   pub fn run(ast, opts) → Result<HirProgram, Vec<SemanticError>>
│
├── error.rs                     (existant, ~710 LOC) — split possible :
│   ├── error/mod.rs             (struct SemanticError + ErrorCode)
│   ├── error/factories.rs       (54 factory fns)
│   └── error/sink.rs            (ErrorSink wrapper avec push/take)
│
├── pretty.rs                    (existant, OK)
├── span_index.rs                (existant, OK)
├── assignability.rs             (existant, OK)
│
└── hir_builder/
    ├── mod.rs                   (re-exports + LowerCtx + ScopeEnv)
    │
    ├── program.rs               (NEW — SemaProgram struct, owned)
    │   pub struct SemaProgram { program, errors, ids, sigs,
    │                             stdlib_meta, is_stdlib_module }
    │   impl SemaProgram { fn new() / with_stdlib(meta) / etc }
    │
    ├── tables/                  (NEW — split de NamingCache)
    │   ├── mod.rs
    │   ├── id_table.rs          (IdTable struct + helpers)
    │   ├── signature_table.rs   (SignatureTable + helpers)
    │   └── indices.rs           (TypeIndices for sema, miroir codegen)
    │
    ├── ctx/                     (split de l'ancien ctx.rs)
    │   ├── mod.rs               (LowerCtx struct)
    │   ├── factories.rs         (make_expr / make_error / make_stmt)
    │   ├── lookup.rs            (lookup_type_or_err / etc)
    │   └── scoping.rs           (begin_function / id allocators)
    │
    ├── scope.rs                 (existant)
    │
    ├── passes/                  (NEW — split de passes.rs)
    │   ├── mod.rs
    │   ├── helpers.rs           (reg_fn, reg_type, push_type, ...)
    │   ├── register.rs          (RegisterVisitor)
    │   ├── signature.rs         (SignatureVisitor)
    │   └── lower.rs             (LowerVisitor)
    │
    ├── declaration_visitor.rs   (existant)
    │
    ├── types.rs                 (existant)
    ├── type_def.rs              (existant)
    │
    ├── function/                (NEW — split de function*.rs)
    │   ├── mod.rs
    │   ├── builder.rs           (HirFunctionBuilder — la SEULE fn)
    │   ├── free.rs              (convert pour Free)
    │   ├── method.rs            (convert_method)
    │   ├── ctor.rs              (convert_constructor)
    │   └── dtor.rs              (convert_destructor)
    │
    ├── expr/                    (existant, ~22 fichiers)
    │   ├── mod.rs               (dispatcher, sans tests)
    │   ├── dispatcher_tests.rs  (tests extraits du mod.rs)
    │   └── ... (les 22 thematic files)
    │
    ├── stmt/                    (existant)
    │
    ├── flow/                    (existant)
    ├── ownership/               (existant — flow.rs derrière feature flag)
    ├── exception_check.rs
    ├── return_type.rs
    ├── range_check.rs
    ├── escape.rs
    └── stdlib_class/
```

#### 5.2.2 Signatures cibles

```rust
// pipeline.rs
pub fn run<'a>(
    ast: &Program,
    opts: AnalyzeOptions<'a>,
) -> Result<HirProgram, Vec<SemanticError>>;

// hir_builder/program.rs
pub struct SemaProgram {
    pub program:  HirProgram,
    pub errors:   ErrorSink,
    pub ids:      IdTable,
    pub sigs:     SignatureTable,
    pub stdlib:   StdlibMetadata,
    pub is_stdlib: bool,
}

impl SemaProgram {
    pub fn new() -> Self;
    pub fn with_stdlib(meta: StdlibMetadata) -> Self;
    pub fn for_stdlib_module() -> Self;

    /// Phase 1 + 2. Mutates ids and sigs.
    pub fn run_pre_pass(&mut self, ast: &Program);

    /// Phase 3. Borrows ids/sigs as `&` (frozen).
    pub fn run_lower_pass(&mut self, ast: &Program);

    /// Phase 4-9 (HIR-level checks).
    pub fn run_hir_checks(&mut self);

    pub fn finish(self) -> Result<HirProgram, Vec<SemanticError>>;
}

// hir_builder/ctx/mod.rs
pub struct LowerCtx<'p> {
    pub ids:     &'p IdTable,           // frozen
    pub sigs:    &'p SignatureTable,    // frozen for this fn
    pub program: &'p mut HirProgram,    // mutable (pour push de lambdas, strings, …)
    pub stdlib:  &'p StdlibMetadata,
    pub errors:  &'p mut ErrorSink,

    // Per-function state — owned, scoped to this LowerCtx instance:
    pub scope:           ScopeEnv,
    pub locals:          Vec<HirLocal>,
    pub current_class:   Option<TypeId>,
    pub current_self_param: Option<ParamId>,
    pub ids_gen:         FunctionIdAllocator,  // local_id, param_id, hir_node_id
    pub is_stdlib_module: bool,
}

impl<'p> LowerCtx<'p> {
    pub fn new(prog: &'p mut SemaProgram) -> Self;

    pub fn make_expr(&mut self, span, ty, kind) -> HirExpr;
    pub fn make_error(&mut self, span, ty) -> HirExpr;
    pub fn make_stmt(&self, span, kind) -> HirStmt;

    pub fn lookup_type_or_err(&mut self, name, span) -> Option<TypeId>;
    pub fn lookup_type(&self, name) -> Option<TypeId>;
    pub fn lookup_function_or_err(&mut self, name, span) -> Option<FunctionId>;

    pub fn begin_function(&mut self);
    pub fn finish_function(&mut self) -> Vec<HirLocal>;  // drains locals

    pub fn err(&mut self, e: SemanticError);
    pub fn intern_string(&mut self, s) -> StringId;
    pub fn pretty_type(&self, ty: &HirType) -> String;
}
```

#### 5.2.3 Cibles précises pour chaque problème §4

| Problème §4 | Cible §5 |
|---|---|
| P-SEMA-01 (alias `LowerCtx`) | Ce diagramme — `LowerCtx<'p>` réel avec borrows typés |
| P-SEMA-02 (3 cycles de vie mixés) | Split en `SemaProgram` (program-wide) + `LowerCtx` (per-fn) |
| P-SEMA-03 (NamingCache mixe Id+Sig) | `IdTable` et `SignatureTable` sont 2 champs séparés sur `SemaProgram`, exposés indépendamment dans `LowerCtx` |
| P-SEMA-04 (double source return type) | `fn_return_types` retiré ; lecture via `program.functions[fid]` direct |
| P-SEMA-05 (double source stdlib_handle_classes) | Stockage unique sur `program.stdlib_handle_classes` ; sema lit via `ctx.program` ; `ctx.sigs.stdlib_handle_classes` retiré |
| P-SEMA-06 (3 walks AST) | Possible fusion de PASS 1 et 2 en un seul walk avec deux phases internes (cf. §5.2.4). |
| P-SEMA-07 (`passes.rs` 723 LOC) | Split en `passes/{mod, helpers, register, signature, lower}.rs` |
| P-SEMA-08 (`ctx.rs` 547 LOC) | Split en `ctx/{mod, factories, lookup, scoping}.rs` |
| P-SEMA-09 (tests dans `expr/mod.rs`) | Extract en `expr/dispatcher_tests.rs` |
| P-SEMA-10 (function vs function_builder dup) | Renommer en `function/{mod, builder, free, method, ctor, dtor}.rs` ; `HirFunctionBuilder` est l'unique implementation, les variantes sont des wrappers minces |
| P-SEMA-11 (`resolve_method` linear scan) | Calculer `TypeIndices` pour sema dans `program.indices` |

#### 5.2.4 Fusion possible PASS 1 + 2

Au lieu de 3 walks d'AST, faire :

```rust
fn run_pre_pass(&mut self, ast: &Program) {
    // ONE walk, two recording phases per declaration.
    // Visit declarations in order; for each, record id then signature
    // before moving to the next.
    let mut visitor = PrePassVisitor {
        next_fn:   self.program.functions.len() as u32,
        next_type: self.program.types.len() as u32,
    };
    declaration_visitor::walk_declarations(self, ast, &mut visitor);
}
```

**Précondition.** Le visitor enregistre l'id PUIS la signature dans
le même tour. C'est valide car la résolution de type d'une signature
n'a besoin que des ids déjà enregistrés (parent class ID, return type
TypeId). Comme on traverse les declarations dans l'ordre du programme
mais qu'on alloue les ids au passage, la résolution forward-ref
fonctionne tant que la cible existe au point d'usage de la
signature.

**Vérification nécessaire.** Le `RegisterVisitor` actuel insère
chaque method/ctor/dtor avec un placeholder. La signature de la
méthode peut référencer le type de sa propre classe ; comme la
classe a été enregistrée juste avant les méthodes (dans le même
visitor pass), c'est OK.

**Cas problématique.** `class A { f(): B { ... } } class B { ... }`
— quand `f()` enregistre sa signature, `B` n'existe pas encore.
Mais le pass actuel a le même problème : `preregister_signatures`
voit `B` non encore lowered donc retourne `HirType::Error` ou un
sentinel. Le sample des tests ne couvre probablement pas ce cas.

**Conclusion.** **À garder en 3 walks** pour la simplicité de
forward-ref entre classes. La fusion n'est pas une victoire
majeure (~30 ms gagnées sur un programme énorme).

### 5.3 Refonte codegen — découpage

#### 5.3.1 Nouveaux fichiers / arborescence cible

```
crates/axle_codegen/src/
├── lib.rs                       (re-exports, ~30 LOC)
├── compiler.rs                  (existant — Compiler struct + entry points)
├── target.rs                    (existant)
├── error/                       (split de error.rs)
│   ├── mod.rs                   (CodegenError + From impls)
│   ├── factories.rs             (internal_err / unsupported / llvm_err / emit_err)
│   └── msg.rs                   (msg::* — 30+ string factories)
│
├── labels/                      (split de labels.rs)
│   ├── mod.rs                   (re-exports)
│   ├── core.rs                  (alloc, ctor, entry, index)
│   ├── control.rs               (if, loops, switch, match)
│   ├── ops.rs                   (arith, cmp, bit, unary, casts)
│   ├── safe.rs                  (safe_field labels)
│   └── concurrency.rs           (spawn / await labels)
│
├── abi_resolver.rs              (existant, OK)
├── runtime/mod.rs               (existant)
├── binary/mod.rs                (existant — strings à remonter dans common)
│
└── hir_codegen/
    ├── mod.rs                   (top-level, ~150 LOC max)
    │   re-exports : compile_hir_to_module, …
    │   def : LoopContext, EmitState, HirCodegen
    │   impl HirCodegen::new + into_module + compile
    │
    ├── helpers/                 (NEW — split des 17 helpers de mod.rs)
    │   ├── mod.rs
    │   ├── alloca.rs            (build_entry_alloca, as_ptr_or_spill)
    │   ├── constants.rs         (zero_of, const_bool, const_i32_zero,
    │   │                         opaque_ptr_type, unit_placeholder)
    │   ├── runtime.rs           (declare_runtime_fn, emit_memset_zero,
    │   │                         flush_pending_defers, call_basic_value)
    │   ├── resolution.rs        (resolve_function, resolve_method,
    │   │                         current_function)
    │   ├── lifecycle.rs         (reset_per_function_state)
    │   └── lowering.rs          (lower_expr, lower_args wrapper)
    │
    ├── types.rs                 (existant)
    ├── decl_types.rs            (existant)
    │
    ├── functions/               (NEW — split de functions.rs)
    │   ├── mod.rs               (declare, emit_body)
    │   ├── effective_return.rs  (effective_return_type)
    │   ├── default_return.rs    (emit_default_return)
    │   └── bind_params.rs       (bind_parameters)
    │
    ├── literals.rs              (NEW — split d'expr.rs)
    │   pub fn lower_int / lower_float / lower_string / lower_null
    │
    ├── expr.rs                  (dispatcher seul)
    ├── stmt.rs                  (dispatcher + if/for/while/switch/break)
    │
    ├── runtime_call.rs          (existant — RuntimeCall builder)
    ├── allocation.rs            (existant — HirAllocBuilder)
    ├── loops.rs                 (existant — HirLoopBuilder)
    │
    ├── aggregates.rs            (existant)
    ├── assignment.rs            (existant)
    ├── calls.rs                 (existant)
    ├── casts.rs                 (existant)
    ├── control.rs               (existant)
    ├── logic.rs                 (existant)
    ├── mem.rs                   (existant — gros, peut être split)
    ├── ops.rs                   (existant)
    ├── builtins.rs              (existant)
    ├── strings.rs               (existant)
    ├── match_expr.rs            (existant)
    ├── exceptions.rs            (existant)
    ├── synchronized.rs          (existant)
    ├── concurrency.rs           (existant)
    ├── pending.rs               (existant — variants Unsupported)
    └── misc.rs                  (existant — refcount + super)
```

#### 5.3.2 Schéma EmitState lifetime-bound (cible)

```
                       ┌────────────────────────────────────┐
                       │      ProgramCodegen<'ctx, 'hir>    │
                       │  (program-wide, lifetime du module) │
                       ├────────────────────────────────────┤
                       │  context:   &'ctx Context          │
                       │  module:    Module<'ctx>           │
                       │  builder:   Builder<'ctx>          │
                       │  type_mapper: HirTypeMapper<'ctx>  │
                       │  hir:       &'hir HirProgram       │
                       │  functions: Vec<FunctionValue>     │
                       │  indices:   TypeIndices<'hir>      │
                       │  string_globals: HashMap<...>      │
                       │  stdlib_meta: StdlibMetadata       │
                       │  thunk_counter: u32                │
                       └─────────────┬──────────────────────┘
                                     │
                                     ▼ borrow + lifetime 'ef
                       ┌────────────────────────────────────┐
                       │     EmitFnCtx<'ctx, 'hir, 'ef>     │
                       │  (per-function — lifetime 'ef      │
                       │   borné par l'appel à emit_body)   │
                       ├────────────────────────────────────┤
                       │  prog: &'ef mut Program...<'ctx,'hir>│
                       │  current_class: Option<u32>        │
                       │  current_this:  Option<u32>        │
                       │  locals:        HashMap<u32, Ptr>  │
                       │  params:        HashMap<u32, Ptr>  │
                       │  loop_stack:    Vec<LoopCtx<'ctx>> │
                       │  defer_stack:   Vec<Vec<HirStmt>>  │
                       └────────────────────────────────────┘

   * EmitFnCtx existe SEULEMENT dans la portée d'emit_body
   * impossible de fuir locals/params/loop_stack/defer_stack
     dans une autre function — borrow checker l'attrappe
   * reset_per_function_state n'existe plus : chaque fn a son
     EmitFnCtx fresh par construction
```

#### 5.3.3 Signatures cibles

```rust
// hir_codegen/mod.rs (~150 LOC)
pub struct ProgramCodegen<'ctx, 'hir> {
    pub(crate) context:    &'ctx Context,
    pub(crate) module:     Module<'ctx>,
    pub(crate) builder:    Builder<'ctx>,
    pub(crate) type_mapper: HirTypeMapper<'ctx>,
    pub(crate) hir:        &'hir HirProgram,
    pub(crate) functions:  Vec<FunctionValue<'ctx>>,
    pub(crate) indices:    TypeIndices<'hir>,
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
    pub(crate) stdlib_meta: StdlibMetadata,
    pub(crate) thunk_counter: u32,
}

pub(crate) struct EmitFnCtx<'ctx, 'hir, 'ef> {
    pub(crate) prog: &'ef mut ProgramCodegen<'ctx, 'hir>,
    pub(crate) current_class: Option<u32>,
    pub(crate) current_this:  Option<u32>,
    pub(crate) locals:        HashMap<u32, PointerValue<'ctx>>,
    pub(crate) params:        HashMap<u32, PointerValue<'ctx>>,
    pub(crate) loop_stack:    Vec<LoopContext<'ctx>>,
    pub(crate) defer_stack:   Vec<Vec<HirStmt>>,
}

impl<'ctx, 'hir, 'ef> EmitFnCtx<'ctx, 'hir, 'ef> {
    pub(crate) fn new(prog: &'ef mut ProgramCodegen<'ctx, 'hir>, f: &HirFunction)
        -> Self
    {
        Self {
            prog,
            current_class: f.kind.class().map(|tid| tid.0),
            current_this:  if f.kind.class().is_some() {
                f.params.first().map(|p| p.id.0)
            } else { None },
            locals: HashMap::new(),
            params: HashMap::new(),
            loop_stack: Vec::new(),
            defer_stack: vec![Vec::new()],
        }
    }

    // Tous les helpers actuels qui touchent au per-fn state vivent
    // ici, pas sur ProgramCodegen.
    pub(crate) fn lower_expr(&mut self, e: &HirExpr) -> Result<...>;
    pub(crate) fn build_entry_alloca(&mut self, ty, name) -> Result<...>;
    pub(crate) fn flush_pending_defers(&mut self) -> Result<...>;
    pub(crate) fn current_block_is_terminated(&self) -> bool;
    pub(crate) fn current_function(&self) -> Result<...>;
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    // Helpers program-wide.
    pub(crate) fn declare_runtime_fn(&mut self, ...) -> ...;
    pub(crate) fn resolve_function(&self, id) -> ...;
    pub(crate) fn resolve_method(&self, class, method) -> ...;
}
```

#### 5.3.4 Cibles précises pour chaque problème §4

| Problème §4 | Cible §5 |
|---|---|
| P-CG-01 (HirCodegen god-object) | `ProgramCodegen` + `EmitFnCtx<'ef>` lifetime-bound |
| P-CG-02 (`mod.rs` 550 LOC) | Split en `mod.rs` (top) + `helpers/{alloca, constants, runtime, resolution, lifecycle, lowering}.rs` |
| P-CG-03 (current_this par nom de param) | Patch §4.7 `P-CG-03` — utiliser `f.kind.class().is_some()` comme guard |
| P-CG-04 (literals inline dans expr.rs) | Split en `literals.rs` |
| P-CG-06 (bind_parameters skip build_entry_alloca) | Toujours utiliser `EmitFnCtx::build_entry_alloca` |
| P-CG-07 (emit_stdlib_system_call fall back silencieux) | Utiliser `call_basic_value` ; retourner `Err` |
| P-CG-10 (bind_for_pattern stub) | `Unsupported` immédiat, ou implem iterator protocol |
| P-CG-11 (TryCatch MVP) | LLVM landingpad — Priority 1 roadmap |
| P-CG-12 (lower_int_literal range) | Sema valide la plage en amont (ajouter check) |
| P-CG-16 (HirCallTarget::Lambda/Import → Internal) | Reclasser en `Unsupported` |

### 5.4 Découpage `axle_common::abi`

Cibles d'évolution :

```
axle_common/src/
├── lib.rs
├── span.rs (existant)
├── node_id.rs (existant)
├── lang.rs (existant — Mutability, OwnershipKind)
└── abi/
    ├── mod.rs                  (re-exports)
    ├── stdlib_symbol.rs        (mangle, mangle_method, PREFIX)
    ├── stdlib_naming.rs        (FACTORY_SUFFIX, CTOR_METHOD_*, factory_name_for)
    ├── mod_path.rs             (IO, SYSTEM, COLLECTIONS, CONCURRENT, ...)
    ├── fn_name.rs              (PRINT, EXIT, MALLOC, MUTEX_LOCK, ...)
    ├── symbol.rs               (THROW, ARENA_ALLOCATE, SPAWN_I64, ...)
    ├── printf_spec.rs          (PRINTF_D_SPEC, ...)
    ├── runtime_table.rs        (RUNTIME_FUNCTIONS [], ParamTy, ReturnTy)
    └── libraries.rs            (NEW — STDLIB_LIB_STEM, RUNTIME_LIB_STEM,
                                  STDLIB_ENV_VAR, RUNTIME_ENV_VAR, BUILD_DIR)
```

C'est **purement cosmétique** — `abi.rs` à 677 LOC est OK fonctionnellement.
Le split n'est pas urgent si le module reste lisible.

### 5.5 Modèle de phase typé (sema)

Pour rendre les invariants de phase compile-checkables, introduire un
type-state pattern :

```rust
// hir_builder/program.rs

pub struct PrePass;
pub struct Lowered;
pub struct Checked;

pub struct SemaProgram<Stage = PrePass> {
    program:  HirProgram,
    errors:   ErrorSink,
    ids:      IdTable,
    sigs:     SignatureTable,
    stdlib:   StdlibMetadata,
    is_stdlib: bool,
    _stage:   PhantomData<Stage>,
}

impl SemaProgram<PrePass> {
    pub fn new() -> Self;
    pub fn run_pre_pass(self, ast: &Program) -> SemaProgram<Lowered>;
}

impl SemaProgram<Lowered> {
    pub fn run_hir_checks(self) -> SemaProgram<Checked>;
}

impl SemaProgram<Checked> {
    pub fn finish(self) -> Result<HirProgram, Vec<SemanticError>>;
}
```

Avantage : `LowerVisitor` ne peut être appelé que sur un `&mut
SemaProgram<PrePass>` qui transitionne vers `Lowered`. Toute la
phase 3 a accès aux deux tables, mais `IdTable` est exposé en
read-only à partir de `Lowered`.

**Coût.** Un peu plus de generics dans les signatures, plus difficile
à grasper pour un nouveau contributeur.

**Alternative pragmatique.** Garder `SemaProgram` plat, mais marquer
`IdTable` avec un flag interne `frozen: bool` qui produit un
`debug_assert!(!self.frozen)` à chaque mutation après `freeze()`.
Plus simple, mais moins prouvable.

**Recommandation.** Commencer par l'alternative pragmatique
(`debug_assert`), puis migrer vers le type-state si la dette se
révèle critique.

### 5.6 Modèle de phase typé (codegen)

Idem, codegen pourrait :

```rust
pub struct Declared;
pub struct Indexed;
pub struct Emitted;

pub struct ProgramCodegen<'ctx, 'hir, Stage = Declared> { ... }

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir, Declared> {
    pub fn declare_types_and_functions(self, hir) -> ProgramCodegen<..., Indexed>;
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir, Indexed> {
    pub fn emit_bodies(self, hir) -> ProgramCodegen<..., Emitted>;
    pub fn emit_function_body<'ef>(&'ef mut self, f) -> EmitFnCtx<'ctx, 'hir, 'ef>;
}
```

Mêmes trade-offs que sema.

### 5.7 Constantes et naming centralisés (cible)

Ce qui doit absolument être en `axle_common` :

```rust
// axle_common/src/abi/runtime_messages.rs (NEW)
pub mod runtime_msg {
    pub const SPAWN_I64_MUST_RETURN_I64: &str = "axle_spawn_i64 must return an i64";
    pub const AWAIT_I64_MUST_RETURN_I64: &str = "axle_await_i64 must return an i64";
    pub const RAW_ALLOC_MUST_RETURN_PTR: &str = "axle_raw_alloc must return a pointer";
}
```

Mais ces messages sont **internes** au codegen (sortie utilisateur :
`CodegenError::Internal(msg)`). Ils sont mieux placés dans
`axle_codegen::error::msg` :

```rust
// axle_codegen/src/error/msg.rs
pub const SPAWN_I64_MUST_RETURN_I64: &str = "axle_spawn_i64 must return an i64";
pub const AWAIT_I64_MUST_RETURN_I64: &str = "axle_await_i64 must return an i64";
pub const RAW_ALLOC_MUST_RETURN_PTR: &str = "axle_raw_alloc must return a pointer";
pub const TAIL_RETURNS_NO_RESULT: &str = "tail_returns set but body has no result expression";
pub const SUPER_OUTSIDE_CLASS: &str = "super(...) outside of a class method (no enclosing class)";
pub const SUPER_NO_BASE: &str = "super(...) in a class with no base";

pub fn super_no_ctor_in_base(base_id: TypeId) -> String {
    format!("super(...): base class TypeId({}) has no constructor", base_id.0)
}
pub fn no_system_signature(name: &str) -> String {
    format!("no system signature for `{}`", name)
}
pub fn string_id_out_of_range(id: u32) -> String {
    format!("string id {} out of range", id)
}
pub fn interior_nul_in_string(e: impl Display) -> String {
    format!("interior NUL in string literal: {}", e)
}
pub fn llvm_native_init_failed(e: impl Display) -> String {
    format!("LLVM native target init failed: {}", e)
}
pub fn param_index_missing(i: usize) -> String {
    format!("param index {} missing on LLVM function", i)
}
pub fn cannot_compute_sizeof(st: &str) -> String {
    format!("cannot compute sizeof({}) for runtime alloc", st)
}
pub fn runtime_allocator_returned_void(sym: &str) -> String {
    format!("runtime allocator `{}` returned void", sym)
}
```

Ce qui **doit absolument être en `axle_common`** car partagé entre
`axle_codegen` et le `binary/` pour le linker :

```rust
// axle_common/src/abi/libraries.rs (NEW)
pub mod libraries {
    pub const STDLIB_LIB_STEM:   &str = "axle_stdlib";
    pub const RUNTIME_LIB_STEM:  &str = "axle_runtime";
    pub const STDLIB_ENV_VAR:    &str = "AXLE_STDLIB";
    pub const RUNTIME_ENV_VAR:   &str = "AXLE_RUNTIME";
    pub const BUILD_DIR:         &str = "axle_build";

    /// Compose the platform-specific filename:
    ///   linux   → libaxle_stdlib.a
    ///   windows → axle_stdlib.lib
    pub fn lib_filename(stem: &str, target: &TargetSpec) -> String { ... }
}
```


---

## 6. Plan algorithmique complet

> Cette section décrit l'arbre d'appel complet du compilateur, de
> l'entrée CLI à l'émission binaire, avec les fonctions nommées
> sémantiquement et la garantie d'exhaustivité (chaque variant HIR
> a un handler nommé).

### 6.1 Arbre d'appel — vue de haut

```
axle_cli::main()
 └─ Compiler::build(source_path, output_path, opts)
     ├─ axle_lexer::tokenize(source) → Result<Vec<Token>, …>
     ├─ axle_parser::parse(tokens) → Result<Program, …>
     ├─ axle_sema::analyze_with_stdlib(program, stdlib_meta)
     │   └─ pipeline::run(ast, opts)
     │      └─ § 6.2 (sema)
     ├─ axle_codegen::Compiler::compile_hir_to_binary(hir, output)
     │   └─ § 6.3 (codegen) → § 6.4 (link)
     └─ Ok(output_path)
```

### 6.2 Arbre d'appel — sema (cible)

```
pipeline::run(ast, opts)
 └─ SemaProgram::with_stdlib(opts.stdlib_meta).is_stdlib(opts.is_stdlib)
     │
     ├─ stdlib_class::synthesize_imports(&mut prog, ast)
     │   for each `use` decl, leaf-walk:
     │     stdlib_class::synthesize(prog, leaf_name, span)
     │       │
     │       ├─ if name already in ids.types_by_name → return existing
     │       ├─ stdlib_class::free_function::synthesize(...)  // try as fn first
     │       └─ otherwise:
     │           lower_fields(prog, class_export, span)
     │           prog.program.push_type(HirTypeDef::Class { ... })
     │           register_methods(prog, type_id, ...)
     │           register_synthetic_ctor(prog, type_id, class_name)
     │
     ├─ prog.run_pre_pass(ast)
     │   ├─ passes::register::run(&mut prog, ast)
     │   │   ── DeclarationVisitor implémenté par RegisterVisitor ──
     │   │   for each decl in ast.declarations:
     │   │     match decl.kind:
     │   │       Function   → on_function   → take_fn + reg_fn
     │   │       Struct     → on_struct     → take_type + reg_type
     │   │       Class      → on_class      → take_type + reg_type +
     │   │                                     {take_fn + reg_fn} per method/ctor/dtor
     │   │       Interface  → on_interface  → take_type + reg_type
     │   │       Enum       → on_enum       → take_type + reg_type
     │   │       TypeAlias  → on_type_alias → take_type + reg_type
     │   │       ImplBlock  → on_impl_block → for each method: take_fn + reg_fn
     │   │       Use        → on_use        → register_import_binding
     │   │       Variable   → on_variable   → push HirGlobal
     │   │
     │   └─ passes::signature::run(&mut prog, ast)
     │       ── DeclarationVisitor implémenté par SignatureVisitor ──
     │       for each decl in ast.declarations:
     │         match decl.kind:
     │           Function   → record(name, return_ty, params, span)
     │           Class      → for each method/ctor/dtor: record(qualified, ...)
     │           ImplBlock  → for each method: record(qualified, ...)
     │
     ├─ prog.freeze_ids()  ← debug_assert post-condition
     │
     ├─ prog.run_lower_pass(ast)
     │   ── DeclarationVisitor implémenté par LowerVisitor ──
     │   for each decl:
     │     Function   → function::free::lower(ctx, f, span)
     │                  └─ HirFunctionBuilder::build_free(ctx, f)
     │     Struct     → type_def::struct_def(ctx, id, s, span)
     │     Class      → type_def::class_def(ctx, id, c, span)
     │                  for each member:
     │                    Method      → function::method::lower(ctx, MethodCtx{class_name, class_type_id}, f)
     │                                  └─ HirFunctionBuilder::build_method(...)
     │                    Constructor → function::ctor::lower(ctx, class_name, ctor)
     │                                  └─ HirFunctionBuilder::build_ctor(...)
     │                    Destructor  → function::dtor::lower(ctx, class_name, body)
     │                                  └─ HirFunctionBuilder::build_dtor(...)
     │     Interface  → type_def::interface_def(ctx, i)
     │     Enum       → type_def::enum_def(ctx, e)
     │     TypeAlias  → type_def::alias_def(ctx, a)
     │     ImplBlock  → for each method: function::method::lower OR function::free::lower
     │
     │   ─── pendant chaque lower_function, on appelle ───
     │   stmt::lower_block(ctx, body)
     │     for each stmt: stmt::convert_statement(ctx, stmt)
     │       match stmt.kind:
     │         If(...)         → stmt::if_stmt::convert(...)
     │         While(...)      → stmt::loops::while_stmt(...)
     │         DoWhile(...)    → stmt::loops::do_while(...)
     │         ForLoop(...)    → stmt::loops::for_loop(...)
     │         ForOf(...)      → stmt::loops::for_of(...)
     │         ForIn(...)      → stmt::loops::for_in(...)
     │         Switch(...)     → stmt::switch::convert(...)
     │         Block(...)      → stmt::block::convert(...)
     │         Return(...)     → stmt::return_stmt::convert(...)
     │         Throw(...)      → stmt::exceptions::throw(...)
     │         TryCatch(...)   → stmt::exceptions::try_catch(...)
     │         TryResources(.) → stmt::exceptions::try_resources(...)
     │         Synchronized(.) → stmt::misc::synchronized(...)
     │         Defer(...)      → stmt::misc::defer(...)
     │         SuperCall(...)  → stmt::misc::super_call(...)
     │         Free(...)       → stmt::misc::free(...)
     │         Unset(...)      → stmt::misc::unset(...)
     │         NestedItem(.)   → stmt::misc::nested(...)
     │         VariableDecl(.) → stmt::var_decl::convert(...)
     │         Expression(e)   → expr::convert_expression(ctx, e)
     │         Break / Continue → emit HirStmtKind verbatim
     │
     │   ─── chaque expression passe par expr::convert_expression ───
     │   match expr.kind:
     │     IntLiteral(v)            → expr::literals::int_literal
     │     FloatLiteral(v)          → expr::literals::float_literal
     │     BoolLiteral(b)           → expr::literals::bool_literal
     │     CharLiteral(c)           → expr::literals::char_literal
     │     StringLiteral(s)         → expr::literals::string_literal
     │     NullLiteral              → expr::literals::null_literal
     │     Identifier(name)         → expr::identifier::check
     │     This                     → expr::this_expr::check
     │     ScopedPath {ns, name}    → expr::scoped_path::check
     │     Unary {op, op}           → expr::unary::check
     │     Binary {op, l, r}        → dispatch_binary:
     │                                  Add → route_add (string concat OR arith)
     │                                  Sub/Mul/Div/Mod → expr::arith_binary::check
     │                                  Eq/NotEq → expr::cmp_binary::equality
     │                                  Less/LessEq/Greater/GreaterEq
     │                                            → expr::cmp_binary::ordering
     │                                  And/Or → expr::logic_binary::check
     │                                  BitAnd/Or/Xor/ShiftL/ShiftR
     │                                            → expr::bit_binary::check
     │                                  Range/RangeIncl → expr::range_binary::check
     │     StringInterpolation(p)   → expr::string_concat::from_interpolation
     │     ArrayInit / ArrayRepeat  → expr::collections::array_*
     │     TupleInit                → expr::collections::tuple_init
     │     IndexAccess              → expr::collections::index_access
     │     AddressOf / Dereference  → expr::pointer_ops::address_of / dereference
     │     Spawn / Await            → expr::concurrency::spawn / await_expr
     │     RefcountInc / Dec        → expr::pointer_ops::refcount_*
     │     Block / AsyncBlock       → expr::control::{block_expr, async_block}
     │     Ternary                  → expr::control::ternary
     │     Cast / TypeCheck         → expr::type_ops::cast / type_check
     │     Assignment / Compound /
     │       Pre/Post Inc/Dec       → expr::assignment::{assign, compound, inc_dec}
     │     FieldAccess /
     │       SafeFieldAccess        → expr::access::field_access /
     │                                  safe_field_access
     │     FunctionCall              → expr::calls::function_call
     │     MethodCall                → expr::calls::method_call
     │     New / ArenaAllocate /
     │       Malloc / StructInit    → expr::allocation::*
     │     Match                     → expr::match_expr::check
     │     Lambda                    → expr::lambda::check
     │     Error                     → expr::error_placeholder
     │
     ├─ if !errors.is_empty() → return Err
     │
     ├─ prog.run_hir_checks()  // toutes utilisent HirVisit
     │   ├─ escape::promote_stack_allocations(&mut program)
     │   │   ├─ EscapeCollector       (HirVisit, collects escape sites)
     │   │   └─ StackPromoter         (HirVisitMut, rewrites HeapAlloc → StackAlloc)
     │   │
     │   ├─ ownership::check(&program, errors)
     │   │   ├─ consume::check_function (HirVisit ParamCounter) — E0280
     │   │   ├─ mutate::check_function  (HirVisit MutationTracker) — E0281
     │   │   └─ flow::check_function (gated par feature flag, voir P-SEMA-14)
     │   │       └─ Tracker (HirVisit + meet @ branches) — E0501-E0508
     │   │
     │   ├─ exception_check::check(&program, errors)
     │   │   └─ ExceptionVisitor (HirVisit + catch_stack)
     │   │       For HirStmtKind::TryCatch → push set + walk + pop
     │   │       For HirExprKind::Call(Function(fid)) → propagate throws
     │   │       Emits E0005 if uncaught and uncovered.
     │   │
     │   ├─ flow::check(&program, errors)
     │   │   ├─ bool_condition::check_function   — E0001 if/while non-Bool
     │   │   ├─ break_continue::check_function   — E0008/E0013
     │   │   ├─ bare_return::check_function      — E0009
     │   │   └─ reachable_return::check_function — E0001 missing return
     │   │
     │   ├─ return_type::check(&program, errors)
     │   │   └─ ReturnTypeChecker (HirVisit) — E0001 return expr type mismatch
     │   │
     │   └─ range_check::check(&program, errors)
     │       └─ RangeChecker (HirVisit) — rejette `a..b` standalone
     │       (cible §4.7 P-SEMA-17 : ajouter rejet for-of non-Range)
     │
     └─ if cfg(debug_assertions):
            program.assert_well_formed();
            program.validate_references();
        prog.finish() → Result<HirProgram, Vec<SemanticError>>
```

### 6.3 Arbre d'appel — codegen (cible)

```
Compiler::compile_hir_to_binary(hir, output)
 └─ Context::create()
     │
     ├─ ProgramCodegen::new(ctx, name, stdlib_meta, hir)
     │   ├─ Target::initialize_native(...)
     │   ├─ context.create_module(name) + set_triple
     │   ├─ HirTypeMapper::new(ctx) + set_stdlib_handle_classes
     │   └─ Self { ... } (12 champs)
     │
     ├─ ProgramCodegen::compile(hir)
     │   │
     │   ├─ PASS 0  decl_types::declare_all(self, hir)
     │   │   for (id, def) in hir.types in topological order:
     │   │     ctx.opaque_struct_type("T.{name}")
     │   │     resolve fields → set_body(...)
     │   │
     │   ├─ PASS 1  for f in hir.functions:
     │   │           functions::declare(self, f)
     │   │             effective_return = effective_return_type(f)
     │   │             param_types = f.params → HirType
     │   │             fn_ty = type_mapper.function_type(...)
     │   │             llvm_fn = module.add_function(f.name, fn_ty)
     │   │             self.functions.push(llvm_fn)
     │   │
     │   ├─ INDEX  self.indices = TypeIndices::compute(hir)
     │   │
     │   └─ PASS 2  for (i, f) in hir.functions:
     │              if f.is_native { continue; }
     │              {
     │                  let mut emit = EmitFnCtx::new(&mut self, f);
     │                  functions::emit_body(&mut emit, i, f)
     │              }
     │              ↑ EmitFnCtx dropped here, locals/params drained
     │
     │       functions::emit_body(emit, index, f)
     │         ├─ entry_bb = ctx.append_basic_block(llvm_fn, "entry")
     │         ├─ builder.position_at_end(entry_bb)
     │         ├─ functions::bind_params::bind(emit, llvm_fn, &f.params)
     │         │   for each (i, p):
     │         │     llvm_ty = type_mapper.map(&p.ty)
     │         │     alloca = build_entry_alloca(llvm_ty, &p.name)
     │         │     incoming = llvm_fn.get_nth_param(i)
     │         │     builder.build_store(alloca, incoming)
     │         │     emit.params.insert(p.id.0, alloca)
     │         │
     │         ├─ functions::lower_body::run(emit, f)
     │         │   if has implicit tail expression:
     │         │     stmt::lower_block_no_tail(emit, &f.body)
     │         │     v = expr::lower(emit, &tail)
     │         │     flush_pending_defers + build_return(Some(v))
     │         │   else:
     │         │     stmt::lower_block(emit, &f.body)
     │         │       for each stmt: stmt::lower(emit, stmt)
     │         │
     │         └─ if !current_block_terminated():
     │              flush_pending_defers
     │              functions::default_return::emit(emit, f, effective_ret)
     │
     │       stmt::lower(emit, stmt)
     │         match stmt.kind:
     │           Return(opt)      → stmt::return_::lower(...)
     │           Expression(e)    → expr::lower(...) (discard)
     │           VariableDecl(v)  → stmt::var_decl::lower(...)
     │           If(i)            → stmt::if_::lower(...)
     │           While(w)         → loops::while_stmt(...)
     │           DoWhile(dw)      → loops::do_while(...)
     │           Break / Continue → stmt::break_continue::lower(...)
     │           Block(b)         → stmt::lower_block(...)
     │           ForLoop(fl)      → loops::for_loop(...)
     │           ForOf(fo)        → if Range → loops::for_of_range
     │                              else      → CodegenError::Unsupported
     │                                          ← cible §4.7 P-CG-10
     │           ForIn(fi)        → idem
     │           Switch(s)        → stmt::switch::lower(...)
     │           Throw(e)         → exceptions::throw_stmt(...)
     │           Free(e)          → misc::free_stmt(...)
     │           TryCatch(tc)     → exceptions::try_catch_stmt(...) (MVP)
     │           TryResources(.)  → CodegenError::Unsupported
     │           Synchronized(.)  → synchronized::synchronized_stmt(...)
     │           Defer(s)         → push onto emit.defer_stack
     │           SuperCall(args)  → misc::super_call(emit, args)
     │           Unset(_)         → CodegenError::Unsupported
     │           NestedItem(it)   →
     │              Function(_) → no-op (lifted)
     │              Type(_)     → CodegenError::Unsupported
     │           Error            → CodegenError::Internal
     │
     │       expr::lower(emit, expr)
     │         match expr.kind:
     │           IntLiteral(v)        → literals::int(emit, v, &expr.ty)
     │           FloatLiteral(v)      → literals::float(emit, v, &expr.ty)
     │           BoolLiteral(b)       → literals::bool_(emit, b)
     │           CharLiteral(c)       → literals::char_(emit, c)
     │           StringLiteral(id)    → literals::string(emit, id.0)
     │           NullLiteral          → literals::null_(emit)
     │           Local(id)            → expr::load_local(emit, id, &expr.ty)
     │           Param(id)            → expr::load_param(emit, id, &expr.ty)
     │           Global(id)           → CodegenError::Unsupported (TODO)
     │           ArithBinary(b)       → ops::arith(emit, b.op, l, r, ty)
     │           CmpBinary(b)         → ops::cmp(emit, b.op, l, r)
     │           BitBinary(b)         → ops::bit(emit, b.op, l, r)
     │           Unary(u)             → ops::unary(emit, u.op, op, ty)
     │           LogicBinary(b)       → logic::logic(emit, b.op, l, r)
     │           Call(c)              → calls::lower_call(emit, &c.target, &c.args, ty)
     │             match c.target:
     │               Function(id)     → resolve_function + lower_llvm_call
     │               Builtin(id)      → builtins::lower_builtin_call
     │               Method(c, m)     → resolve_method + lower_llvm_call
     │               Constructor(t)   → allocation::heap_alloc(emit, t, args)
     │               Lambda(_)        → CodegenError::Unsupported (cible §4.7 P-CG-16)
     │               Import(_)        → CodegenError::Unsupported (cible §4.7 P-CG-16)
     │           Assign(a)            → assignment::assign(...)
     │           Compound(c)          → assignment::compound(...)
     │           IncDec(d)            → assignment::inc_dec(...)
     │           AddrOf(e)            → assignment::addr_of(...)
     │           Deref(e)             → assignment::deref(...)
     │           Ternary(c)           → control::ternary(...)
     │           If(c)                → control::if_expr(...)
     │           Block(b)             → control::block_expr(...)
     │           Cast(c)              → casts::lower(...)
     │           TupleInit / ArrayInit/ArrayRepeat → aggregates::*
     │           This                 → aggregates::this_expr(...)
     │           ScopedPath           → aggregates::scoped_path(...)
     │           Field(f)             → mem::field(...)
     │           SafeField(f)         → mem::safe_field(...)
     │           Index(i)             → mem::index(...)
     │           StructInit(s)        → mem::struct_init(...)
     │           HeapAlloc(a)         → allocation::heap_alloc(...)
     │           StackAlloc(a)        → allocation::stack_alloc(...)
     │           ArenaAlloc(a)        → allocation::arena_alloc(...)
     │           SharedAlloc(a)       → allocation::shared_alloc(...)
     │           MallocArray(m)       → mem::malloc_array(...)
     │           RefcountInc(e)       → misc::refcount_inc(...)
     │           RefcountDec(e)       → misc::refcount_dec(...)
     │           RangeBinary(r)       → CodegenError::Unsupported (Range stdlib)
     │           StringConcat {parts} → strings::string_concat(...)
     │           Spawn(e)             → concurrency::spawn_expr(...)
     │           AsyncBlock(b)        → CodegenError::Unsupported
     │           Await(a)             → concurrency::await_expr(...)
     │           TypeCheck(_)         → CodegenError::Unsupported (RTTI)
     │           Match(m)             → match_expr::match_expr(...)
     │           Lambda(_)            → CodegenError::Unsupported
     │           Error                → CodegenError::Internal
     │
     └─ binary::module_to_binary(module, output_path, target)
         ├─ TargetMachine::write_to_file(module, FileType::Object, tmp_path)
         └─ Spawn ld.lld / lld-link with object + axle_runtime.a + axle_stdlib.a
```

### 6.4 Tableau de couverture des cas

#### `HirExprKind` — 39 variants — couverture cible

| Variant | Sema convertor | Codegen lowerer | Status cible |
|---|---|---|---|
| `IntLiteral` | `expr::literals::int_literal` | `literals::int` | ✅ |
| `FloatLiteral` | `expr::literals::float_literal` | `literals::float` | ✅ |
| `BoolLiteral` | `expr::literals::bool_literal` | `literals::bool_` | ✅ |
| `CharLiteral` | `expr::literals::char_literal` | `literals::char_` | ✅ |
| `StringLiteral` | `expr::literals::string_literal` | `literals::string` | ✅ |
| `NullLiteral` | `expr::literals::null_literal` | `literals::null_` | ✅ |
| `Local` | (créé en var_decl) | `expr::load_local` | ✅ |
| `Param` | (créé en function::lower) | `expr::load_param` | ✅ |
| `Global` | `passes::register::on_variable` | `Unsupported` (TODO) | ⏳ Roadmap |
| `ArithBinary` | `expr::arith_binary::check` | `ops::arith` | ✅ |
| `CmpBinary` | `expr::cmp_binary::*` | `ops::cmp` | ✅ |
| `BitBinary` | `expr::bit_binary::check` | `ops::bit` | ✅ |
| `LogicBinary` | `expr::logic_binary::check` | `logic::logic` | ✅ |
| `Unary` | `expr::unary::check` | `ops::unary` | ✅ |
| `Call` | `expr::calls::function_call` / `method_call` | `calls::lower_call` | ✅ pour Function/Method/Builtin/Ctor ; ⏳ Lambda/Import |
| `Assign` | `expr::assignment::assign` | `assignment::assign` | ✅ |
| `Compound` | `expr::assignment::compound` | `assignment::compound` | ✅ |
| `IncDec` | `expr::assignment::inc_dec` | `assignment::inc_dec` | ✅ |
| `AddrOf` | `expr::pointer_ops::address_of` | `assignment::addr_of` | ✅ |
| `Deref` | `expr::pointer_ops::dereference` | `assignment::deref` | ✅ |
| `Ternary` | `expr::control::ternary` | `control::ternary` | ✅ |
| `If` | `expr::control::if_expr` | `control::if_expr` | ✅ |
| `Block` | `expr::control::block_expr` | `control::block_expr` | ✅ |
| `Cast` | `expr::type_ops::cast` | `casts::lower` | ✅ |
| `TupleInit` | `expr::collections::tuple_init` | `aggregates::tuple_init` | ✅ |
| `ArrayInit` | `expr::collections::array_init` | `aggregates::array_init` | ✅ |
| `ArrayRepeat` | `expr::collections::array_repeat` | `aggregates::array_repeat` | ✅ |
| `This` | `expr::this_expr::check` | `aggregates::this_expr` | ✅ |
| `ScopedPath` | `expr::scoped_path::check` | `aggregates::scoped_path` | ✅ |
| `Field` | `expr::access::field_access` | `mem::field` | ✅ |
| `SafeField` | `expr::access::safe_field_access` | `mem::safe_field` | ✅ |
| `Index` | `expr::collections::index_access` | `mem::index` | ✅ |
| `StructInit` | `expr::allocation::struct_init` | `mem::struct_init` | ✅ |
| `HeapAlloc` | `expr::allocation::new_expr` | `allocation::heap_alloc` | ✅ |
| `StackAlloc` | (généré par escape pass) | `allocation::stack_alloc` | ✅ |
| `ArenaAlloc` | `expr::allocation::arena_allocate` | `allocation::arena_alloc` | ✅ |
| `SharedAlloc` | (généré par escape ou explicite) | `allocation::shared_alloc` | ✅ |
| `MallocArray` | `expr::allocation::malloc` | `mem::malloc_array` | ✅ |
| `RefcountInc` | `expr::pointer_ops::refcount_inc` | `misc::refcount_inc` | ✅ |
| `RefcountDec` | `expr::pointer_ops::refcount_dec` | `misc::refcount_dec` | ✅ |
| `RangeBinary` | `expr::range_binary::check` | `Unsupported` | ⏳ Stdlib Range pending |
| `StringConcat` | `expr::string_concat::*` | `strings::string_concat` | ✅ |
| `Spawn` | `expr::concurrency::spawn` | `concurrency::spawn_expr` | ✅ Function/Constructor ; ⏳ Method/Builtin/Lambda |
| `AsyncBlock` | `expr::control::async_block` | `Unsupported` | ⏳ State-machine async |
| `Await` | `expr::concurrency::await_expr` | `concurrency::await_expr` | ✅ |
| `TypeCheck` | `expr::type_ops::type_check` | `Unsupported` | ⏳ RTTI pending |
| `Match` | `expr::match_expr::check` | `match_expr::match_expr` | ✅ |
| `Lambda` | `expr::lambda::check` | `Unsupported` | ⏳ Closure conv pending |
| `Error` | `expr::error_placeholder` | `Internal` | ✅ (sentinel) |

#### `HirStmtKind` — 17 variants

| Variant | Sema convertor | Codegen lowerer | Status |
|---|---|---|---|
| `Expression(e)` | (statement wrapper) | `expr::lower` (discard) | ✅ |
| `Return(opt)` | `stmt::return_stmt::convert` | `stmt::return_::lower` | ✅ |
| `VariableDecl(v)` | `stmt::var_decl::convert` | `stmt::var_decl::lower` | ✅ |
| `If(i)` | `stmt::if_stmt::convert` | `stmt::if_::lower` | ✅ |
| `While(w)` | `stmt::loops::while_*` | `loops::while_stmt` | ✅ |
| `DoWhile(dw)` | `stmt::loops::do_while_*` | `loops::do_while` | ✅ |
| `ForLoop(fl)` | `stmt::loops::for_loop_*` | `loops::for_loop` | ✅ |
| `ForOf(fo)` | `stmt::loops::for_of_*` | range OK ; **autres → Unsupported (cible §4.7)** | ⚠️ |
| `ForIn(fi)` | `stmt::loops::for_in_*` | range OK ; **autres → Unsupported** | ⚠️ |
| `Switch(s)` | `stmt::switch::convert` | `stmt::switch::lower` | ✅ |
| `Block(b)` | `stmt::block::convert` | `stmt::lower_block` | ✅ |
| `Throw(e)` | `stmt::exceptions::throw_*` | `exceptions::throw_stmt` | ✅ |
| `TryCatch(tc)` | `stmt::exceptions::try_catch` | `exceptions::try_catch_stmt` (MVP — drop catches) | ⚠️ Roadmap Priority 1 |
| `TryResources(.)` | `stmt::exceptions::try_resources` | `Unsupported` | ⏳ |
| `Synchronized(.)` | `stmt::misc::synchronized` | `synchronized::synchronized_stmt` | ✅ |
| `Defer(s)` | `stmt::misc::defer` | push onto defer_stack | ✅ |
| `SuperCall(args)` | `stmt::misc::super_call` | `misc::super_call` | ✅ |
| `Free(e)` | `stmt::misc::free` | `misc::free_stmt` | ✅ |
| `Unset(_)` | `stmt::misc::unset` | `Unsupported` | ⏳ |
| `NestedItem(.)` | (lifted at HIR build) | no-op for Function ; Unsupported for Type | ✅ |
| `Break / Continue` | (HIR direct) | `stmt::break_continue::lower` | ✅ |
| `Error` | | `Internal` | ✅ (sentinel) |

#### `HirCallTarget` — 6 variants

| Variant | Sema émetteur | Codegen lowerer |
|---|---|---|
| `Function(FunctionId)` | identifier resolution | `resolve_function + lower_llvm_call` |
| `Method { class, method }` | method_call resolution | `resolve_method + lower_llvm_call` |
| `Constructor(TypeId)` | (à tracer — voir §4.6 P-CG-08) | `allocation::heap_alloc` |
| `Builtin(BuiltinId)` | builtin name lookup | `builtins::lower_builtin_call` |
| `Lambda(LambdaId)` | lambda capture | `Unsupported` (cible §4.7 P-CG-16) |
| `Import(ImportId)` | non-stdlib `use` target | `Unsupported` (cible §4.7 P-CG-16) |

### 6.5 Invariants à enforcer dans les CI

#### Invariants compilateur

- **`R-INV-01`** Aucun dispatcher (`expr::lower`, `stmt::lower`,
  `convert_expression`, `convert_statement`, `lower_call`) n'a de
  bras `_ => ...`. Enforcement : `wildcard_enum_match_arm = "deny"`
  workspace-wide ✅.
- **`R-INV-02`** Tous les checkers HIR (escape, ownership, exception,
  flow, return_type, range_check) implémentent `HirVisit`. Aucun
  walker ad-hoc avec un `match` cascade.
- **`R-INV-03`** Toute LLVM label vient de `crates/axle_codegen/src/labels.rs`.
  Enforcement : grep `format!(".str.` returns 0 matches outside `labels.rs` ✅
  → étendre à `format!("if.then"`, `"while.header"`, etc.
- **`R-INV-04`** Toute alloca vient de `cg.build_entry_alloca` ou
  `EmitFnCtx::build_entry_alloca`. Enforcement : grep
  `builder\.build_alloca` returns 0 matches outside helpers + tests.
- **`R-INV-05`** Toute déclaration runtime vient de `RuntimeCall` ou
  `cg.declare_runtime_fn`. Pas de `module.add_function(symbol, ...)`
  inline.
- **`R-INV-06`** Tout symbole runtime vient de `axle_common::abi::symbol`.
  Pas de string `"axle_*"` litérale dans `axle_codegen`.
- **`R-INV-07`** Toute string d'erreur vient de
  `axle_codegen::error::msg::*` ou `SemanticError::*`. Pas de
  `format!("...")` inline au site du diagnostic.
- **`R-INV-08`** `Span::dummy()` interdit hors tests. Enforcement :
  `tools/check_no_dummy_span.sh` ← **à appeler en CI**.
- **`R-INV-09`** `format!("{:?}", *_ty)` interdit dans les diagnostics.
  Enforcement : `tools/check_no_debug_format_in_diag.sh` ← **à
  appeler en CI**.
- **`R-INV-10`** Layering L1-L4 respecté. Enforcement :
  `tools/check_layers.sh` ← **à appeler en CI**.
- **`R-INV-11`** Pas de `panic!` / `unwrap()` / `expect()` hors
  tests sans justification commentée `// SAFETY:` ou `// PRECOND:`.
  Enforcement : un nouveau script `tools/check_no_unwrap.sh`.
- **`R-INV-12`** `IdTable` n'est jamais muté après pre-pass. Enforcement :
  type-state ou debug_assert dans `IdTable::insert` après freeze.
- **`R-INV-13`** Aucun sentinel `TypeId::new(0)` / `FunctionId::new(0)`
  hors `#[cfg(test)]`. Enforcement : `tools/check_no_zero_id.sh`.
- **`R-INV-14`** Tous les samples `compile_pass` doivent
  effectivement compiler et linker (sema → codegen → exec exit 0).
  Enforcement : harness §8.
- **`R-INV-15`** Tous les samples `compile_fail` doivent émettre le
  code d'erreur déclaré dans leur en-tête `// EXPECT_ERROR: E0NNN`.
  Enforcement : harness §8.


---

## 7. Polish — doublons, helpers, constantes

> Cette section liste les patterns dupliqués, les helpers manquants
> à créer, les strings à centraliser, et le code mort à
> supprimer. Chaque item est tagué `D-NN` (doublon), `H-NN`
> (helper à créer), `S-NN` (string à centraliser),
> `M-NN` (code mort).

### 7.1 Doublons et patterns à factoriser

#### `D-01` — `function::convert*` vs `HirFunctionBuilder` (sema)

**Constat.** Dans `crates/axle_sema/src/hir_builder/function.rs` (303 LOC),
les 4 fonctions `convert`, `convert_method`, `convert_constructor`,
`convert_destructor` font chacune ~70 lignes de préambule + body
lowering + locals drain. À côté, `function_builder.rs` (253 LOC)
définit un `HirFunctionBuilder` avec `build_free`, `build_method`,
`build_ctor`, `build_dtor`. **Les deux coexistent.**

**Cible.** Garder uniquement `HirFunctionBuilder`. Les 4 entry
points sema deviennent des wrappers minces de 5 lignes :

```rust
// hir_builder/function/free.rs
pub fn lower(ctx: &mut LowerCtx, ast_fn: &AstFunction, span: Span) -> HirFunction {
    HirFunctionBuilder::for_free(ctx, ast_fn, span).build()
}

// hir_builder/function/method.rs
pub fn lower(ctx: &mut LowerCtx, mctx: MethodCtx, ast_fn: &AstFunction) -> HirFunction {
    HirFunctionBuilder::for_method(ctx, mctx, ast_fn).build()
}
// idem ctor/dtor
```

**Gain.** -200 LOC, contradiction supprimée, point unique de mutation
des invariants (current_class / current_self_param / locals).

#### `D-02` — `for arg in args { lowered.push(cg.lower_expr(a)?.into()); }` (codegen)

**Constat.** Pattern répété **5+ fois** dans `calls.rs:50`,
`builtins.rs:230`, `allocation.rs:122`, `allocation.rs:206`,
`concurrency.rs` (multiple sites).

```rust
let mut lowered: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len());
for a in args {
    lowered.push(cg.lower_expr(a)?.into());
}
```

**Cible.** Helper `EmitFnCtx::lower_args` :

```rust
// hir_codegen/helpers/lowering.rs
impl<'ctx, 'hir, 'ef> EmitFnCtx<'ctx, 'hir, 'ef> {
    pub(crate) fn lower_args(
        &mut self,
        args: &[HirExpr],
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            out.push(self.lower_expr(a)?.into());
        }
        Ok(out)
    }

    /// Variante qui prepend un argument (typique des appels de méthode
    /// où le receiver vient en premier).
    pub(crate) fn lower_args_prepended(
        &mut self,
        first: BasicValueEnum<'ctx>,
        args: &[HirExpr],
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
        let mut out = Vec::with_capacity(args.len() + 1);
        out.push(first.into());
        for a in args {
            out.push(self.lower_expr(a)?.into());
        }
        Ok(out)
    }
}
```

**Gain.** -30 LOC répartis sur 5+ sites, lecture plus claire.

#### `D-03` — `try_as_basic_value().left().ok_or_else(...)` (codegen)

**Constat.** `cg.call_basic_value(site, "...")` existe, mais 3+
sites font le pattern manuellement :

- `concurrency.rs:98` — `axle_spawn_i64` return
- `concurrency.rs:118` — `axle_await_i64` return
- `concurrency.rs:266` — `axle_raw_alloc` return
- `allocation.rs:188` — runtime allocator return
- `builtins.rs:240` — fall back silencieux à `unit_placeholder`

**Cible.** Migrer tous les sites vers `cg.call_basic_value(site, msg)`
qui retourne `Err(internal_err(msg))` au lieu de fall back.

#### `D-04` — `mk` test helper redéfini par fichier (codegen)

**Constat.** Dans `crates/axle_codegen/src/hir_codegen/calls.rs:86`,
`builtins.rs:277`, `aggregates.rs:264`, `mem.rs:469`, etc. —
chaque fichier de test redéfinit son propre helper de
construction `HirFunction` ou `HirExpr` :

```rust
fn mk(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction { ... }
fn empty_function(name: &str, body: Vec<HirStmt>, ret: HirType) -> HirFunction { ... }
fn int_lit(v: i64) -> HirExpr { ... }
```

**Cible.** Un module test-only partagé :

```rust
// crates/axle_codegen/src/hir_codegen/test_helpers.rs (cfg(test))
#[cfg(test)]
pub(crate) fn empty_fn(name: &str, ret: HirType) -> HirFunction { ... }
#[cfg(test)]
pub(crate) fn int_lit(v: i64) -> HirExpr { ... }
#[cfg(test)]
pub(crate) fn call_function(fid: u32, args: Vec<HirExpr>, ret: HirType) -> HirExpr { ... }
#[cfg(test)]
pub(crate) fn span() -> Span { Span::dummy() }
```

**Gain.** -100 LOC de duplication test, consistance des shapes
HIR utilisés dans les tests.

#### `D-05` — `build_entry_alloca` puis `build_store` non factorisé (codegen)

**Constat.** Pattern répété pour les params, locals tmp, spill
allocas :

```rust
let alloca = cg.build_entry_alloca(ty, name)?;
cg.builder.build_store(alloca, value)?;
```

5+ sites dans `bind_parameters`, `as_ptr_or_spill`, divers
init de locals.

**Cible.** Helper composite :

```rust
impl<'ctx, ...> EmitFnCtx<'ctx, ...> {
    pub(crate) fn entry_alloca_init(
        &mut self,
        ty: BasicTypeEnum<'ctx>,
        value: BasicValueEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let alloca = self.build_entry_alloca(ty, name)?;
        self.builder.build_store(alloca, value)?;
        Ok(alloca)
    }
}
```

#### `D-06` — `ctx.naming.ids.X.get(name).copied()` + fallback (sema)

**Constat.** Pattern de lookup-or-error très répété :

```rust
if let Some(id) = ctx.naming.ids.functions_by_name.get(name).copied() {
    HirCallTarget::Function(id)
} else if let Some(orig) = ctx.naming.ids.imports_by_name.get(name).cloned() {
    if let Some(id) = builtins::lookup(&orig) {
        HirCallTarget::Builtin(id)
    } else if let Some(id) = ctx.naming.ids.functions_by_name.get(&orig).copied() {
        HirCallTarget::Function(id)
    } else {
        HirCallTarget::Import(axle_hir::ImportId::new(0))
    }
} else {
    ctx.err(SemanticError::undefined_variable(name, callee.span));
    return ctx.make_error(span, HirType::Unit);
}
```

**Cible.** Méthode haut-niveau sur `LowerCtx` :

```rust
impl<'p> LowerCtx<'p> {
    pub fn resolve_callable_target(&self, name: &str) -> CallableResolution {
        if let Some(bid) = builtins::lookup(name) { return CallableResolution::Builtin(bid); }
        if let Some(fid) = self.ids.functions_by_name.get(name) {
            return CallableResolution::Function(*fid);
        }
        if let Some(orig) = self.ids.imports_by_name.get(name) {
            if let Some(bid) = builtins::lookup(orig) { return CallableResolution::Builtin(bid); }
            if let Some(fid) = self.ids.functions_by_name.get(orig) {
                return CallableResolution::Function(*fid);
            }
            return CallableResolution::OpaqueImport;
        }
        CallableResolution::Unknown
    }
}

pub enum CallableResolution {
    Builtin(BuiltinId),
    Function(FunctionId),
    OpaqueImport,
    Unknown,
}
```

**Gain.** Le call site `function_call` passe de 25 à ~10 lignes,
et la résolution est testable indépendamment.

#### `D-07` — `f.params.iter().filter().for_each()` (sema ownership)

**Constat.** Pattern de "filter par OwnershipKind, agrège, error si
> 1" répété en `consume.rs` et `mutate.rs`.

```rust
let owned: Vec<_> = f.params.iter()
    .filter(|p| p.ownership == OwnershipKind::Owned).collect();
```

**Cible.** Trait helper sur `HirFunction` :

```rust
impl HirFunction {
    pub fn owned_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params.iter().filter(|p| p.ownership == OwnershipKind::Owned)
    }
    pub fn mut_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params.iter().filter(|p| matches!(p.mutability, Mutability::Mutable))
    }
}
```

#### `D-08` — `match wildcard for single variant` patterns (sema, codegen)

**Constat.** Le lint `match_wildcard_for_single_variants = "deny"`
est activé workspace-wide, donc OK. Mais grep révèle que dans
**les tests**, beaucoup de pattern matchings utilisent `_ =>
panic!()`. Acceptable en test, mais on perd la couverture
exhaustive si on ajoute un variant.

**Cible.** Tests qui doivent vérifier un variant précis devraient
utiliser `let X(...) = ... else { panic!(...) };` ou un `assert!(matches!(...))`.

### 7.2 Helpers à créer

| ID | Nom proposé | Module | Bénéfice |
|---|---|---|---|
| `H-01` | `EmitFnCtx::lower_args` | `helpers/lowering.rs` | Élimine D-02 |
| `H-02` | `EmitFnCtx::lower_args_prepended` | `helpers/lowering.rs` | Idem méthode call |
| `H-03` | `EmitFnCtx::entry_alloca_init` | `helpers/alloca.rs` | Élimine D-05 |
| `H-04` | `LowerCtx::resolve_callable_target` | `ctx/lookup.rs` | Élimine D-06 |
| `H-05` | `HirFunction::owned_params` / `mut_params` | `axle_hir::program` | Élimine D-07 |
| `H-06` | `EmitFnCtx::declare_extern_fn(name, ret, args)` | `helpers/runtime.rs` | Centralise add_function |
| `H-07` | `EmitFnCtx::call_unit_returning(target, args, label)` | `helpers/lowering.rs` | Évite la dance unit_placeholder |
| `H-08` | `LowerCtx::push_class_scope(class_id, self_param)` | `ctx/scoping.rs` | Remplace les `current_class = ...; current_self_param = ...` manuels |
| `H-09` | `LowerCtx::push_loop_frame()` / `pop_loop_frame()` | `ctx/scoping.rs` | Idem pour break/continue |
| `H-10` | `ProgramCodegen::class_def(id) -> &HirTypeDef` | `helpers/resolution.rs` | Tire parti de TypeIndices, évite linear scan |
| `H-11` | `ProgramCodegen::method_function_id(class, method) -> Option<FunctionId>` | `helpers/resolution.rs` | Encapsule la lookup |
| `H-12` | `ErrorSink::take()` / `is_empty()` / `len()` | `error/sink.rs` | API plus propre que `Vec<SemanticError>` exposé |

#### Snippets cibles pour les helpers majeurs

```rust
// helpers/runtime.rs
impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Idempotent extern declaration. Reuses existing if present.
    pub(crate) fn declare_extern_fn(
        &mut self,
        symbol: &str,
        ret: ReturnTy<'ctx>,
        args: &[BasicMetadataTypeEnum<'ctx>],
    ) -> FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function(symbol) {
            return f;
        }
        let fn_ty = match ret {
            ReturnTy::Void    => self.context.void_type().fn_type(args, false),
            ReturnTy::Basic(b) => b.fn_type(args, false),
        };
        self.module.add_function(symbol, fn_ty, None)
    }
}
```

### 7.3 Strings à centraliser

> Cible : zéro `format!("...")` ou string literal dans les call
> sites de diagnostics. Tout passe par `error::msg::*`.

#### `S-01` à `S-22` — codegen

Dans `axle_codegen/src/error/msg.rs`, ajouter :

```rust
// Constants for fixed messages
pub const TAIL_RETURNS_NO_RESULT: &str =
    "tail_returns set but body has no result expression";
pub const SUPER_OUTSIDE_CLASS: &str =
    "super(...) outside of a class method (no enclosing class)";
pub const SUPER_NO_BASE: &str =
    "super(...) in a class with no base";
pub const SPAWN_I64_MUST_RETURN_I64: &str =
    "axle_spawn_i64 must return an i64";
pub const AWAIT_I64_MUST_RETURN_I64: &str =
    "axle_await_i64 must return an i64";
pub const RAW_ALLOC_MUST_RETURN_PTR: &str =
    "axle_raw_alloc must return a pointer";
pub const BREAK_OUTSIDE_LOOP: &str = "break outside loop";
pub const CONTINUE_OUTSIDE_LOOP: &str = "continue outside loop";

// Factories paramétrées
pub fn super_no_ctor_in_base(base_id: TypeId) -> String {
    format!("super(...): base class TypeId({}) has no constructor", base_id.0)
}
pub fn no_system_signature(name: &str) -> String {
    format!("no system signature for `{}`", name)
}
pub fn string_id_out_of_range(id: u32) -> String {
    format!("string id {} out of range", id)
}
pub fn interior_nul_in_string(e: impl Display) -> String {
    format!("interior NUL in string literal: {}", e)
}
pub fn llvm_native_init_failed(e: impl Display) -> String {
    format!("LLVM native target init failed: {}", e)
}
pub fn param_index_missing(i: usize) -> String {
    format!("param index {} missing on LLVM function", i)
}
pub fn cannot_compute_sizeof(st_name: &str) -> String {
    format!("cannot compute sizeof({}) for runtime alloc", st_name)
}
pub fn runtime_allocator_returned_void(sym: &str) -> String {
    format!("runtime allocator `{}` returned void", sym)
}
pub fn await_unsupported_result_type(pretty_ty: &str) -> String {
    format!("await cannot yet produce {}", pretty_ty)
}
```

**Migration.** Remplacer les `format!("...")` inline par
`crate::error::msg::FOO` ou `crate::error::msg::foo(...)` selon
le cas. Ce travail est mécanique, ~25 sites.

#### `S-23` à `S-27` — `binary/mod.rs` → `axle_common::abi::libraries`

Cf. §5.7. Créer un nouveau module dans `axle_common/src/abi/libraries.rs` :

```rust
pub mod libraries {
    pub const STDLIB_LIB_STEM:  &str = "axle_stdlib";
    pub const RUNTIME_LIB_STEM: &str = "axle_runtime";
    pub const STDLIB_ENV_VAR:   &str = "AXLE_STDLIB";
    pub const RUNTIME_ENV_VAR:  &str = "AXLE_RUNTIME";
    pub const BUILD_DIR:        &str = "axle_build";
}
```

Et migrer les usages dans `axle_codegen/src/binary/mod.rs`.

### 7.4 Code mort potentiel à supprimer

| ID | Cible | Motif |
|---|---|---|
| `M-01` | `crates/axle_sema/src/hir_builder/ownership/flow.rs` (650 LOC) | Skeleton non wired, n'émet en pratique qu'E0506 ; soit feature-flag soit retirer (cf. §4.4 P-OWN-04) |
| `M-02` | `axle_sema::error::ErrorCode::E0007`, `E0010-E0012` | Doc commentary dit « retired » — à supprimer ou réutiliser |
| `M-03` | `axle_sema::SemanticError::stdlib_method_missing_metadata` | Si jamais déclenché ailleurs, à grep |
| `M-04` | Comments `// Vague N` partout | Une fois la vague terminée, nettoyer pour ne pas polluer le code à publier |
| `M-05` | Sentinelles `TypeId::new(0)` / `FunctionId::new(0)` dans tests | À remplacer par des constantes nommées (`pub const TEST_CLASS_ID: TypeId = TypeId::new(0);`) ou par des allocations réelles via builder |
| `M-06` | `axle_codegen::hir_codegen::pending::*` | Conserver tant que les features sont en cours ; **migrer vers le module logique** quand chaque feature est implémentée |

### 7.5 Pointeurs / ownership — observations

- **`Box<T>` peu utilisé** dans le compilateur (audité par grep) —
  l'AST/HIR utilisent `Vec<T>` et des borrows. ✅
- **`Rc<T>` / `Arc<T>` zéro occurrences** dans sema/codegen audité. ✅
- **`*const T` / `*mut T` raw pointers zéro occurrences** dans sema. ✅
  Codegen utilise `inkwell::values::PointerValue` qui est safe.
- **`unsafe` blocs** :
  - `crates/axle_codegen/src/hir_codegen/mem.rs` ligne 80 :
    `unsafe { build_in_bounds_gep(...) }` — c'est l'API LLVM, OK.
  - Audit V4 §H2 a déjà certifié les unsafe utilisés (cf. doc).
- **`String::clone` répété** : observé dans le code. Acceptable —
  les strings de noms d'identifiers et types restent courtes.
  Optimisation O3 possible avec un interner (`Lasso` ou
  `string_cache`) si le profiling le justifie. Hors scope court terme.

### 7.6 Tests à ajouter (pour cadrer les bugs de §4)

| Test | Sample / harness | Cible |
|---|---|---|
| `T-01` | `tests/samples/compile_fail/control_flow/for_of_non_range.axle` | P-CG-10 / P-SEMA-17 — vérifier qu'un for-of sur ArrayList émet `Unsupported` ou diagnostic sema |
| `T-02` | `tests/samples/compile_fail/ownership/use_after_free.axle` | P-OWN-06 — programme qui free puis read |
| `T-03` | `tests/samples/compile_fail/ownership/conditional_consume.axle` | P-OWN-01 — `if cond consume(p) else consume(p)` doit passer (counter dit non) |
| `T-04` | `tests/sample compile_fail/ownership/double_consume_in_branch.axle` | P-OWN-04 — flow lattice vraiment testé |
| `T-05` | Test sema unit pour `ImportId` distinct par binding | P-HIR-01 — chaque `use as` produit un `ImportId` unique |
| `T-06` | Test codegen unit : `current_this` reste `None` quand `f.kind = Free` même si param[0].name = "self" | P-CG-03 |
| `T-07` | Test sema unit : `IdTable::insert` après `freeze()` panique en debug | P-SEMA-03 |
| `T-08` | Test codegen unit : `EmitFnCtx::Drop` purge `loop_stack` | P-CG-01 |
| `T-09` | Test sema : `NamingCache::sigs.fn_return_types` retiré → analyze produit le même résultat | P-SEMA-04 |
| `T-10` | Test codegen : MVP TryCatch émet warning compilateur | P-CG-11 |


---

## 8. CI/CD — améliorations requises

> Cette section liste les améliorations concrètes au CI/CD avec
> les YAML cibles. Chaque item correspond à un `P-CI-NN` du §4.9.

### 8.1 Activer les 3 scripts de garde (P-CI-01/02/03)

#### `.gitlab/ci/test.yml` — additions

```yaml
test:layers:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  script:
    - bash tools/check_layers.sh

test:no-dummy-span:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  script:
    - bash tools/check_no_dummy_span.sh

test:no-debug-format-in-diag:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  script:
    - bash tools/check_no_debug_format_in_diag.sh
```

Ces 3 jobs :
- N'ont **aucune dépendance LLVM** → 5 secondes chacun.
- N'utilisent **pas le cache cargo** → idéal pour fail-fast.
- Sont déclenchés sur tout MR / push sur main / tag.

#### `.github/workflows/ci.yml` — étape ajoutée

```yaml
  guards:
    name: Guard scripts
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: bash tools/check_layers.sh
      - run: bash tools/check_no_dummy_span.sh
      - run: bash tools/check_no_debug_format_in_diag.sh
```

### 8.2 Harness samples end-to-end (P-CI-04, P-CI-12)

C'est **la priorité majeure** du CI. Aujourd'hui les 90+ samples
ne sont pas exécutés.

#### Format des samples annotés

Chaque sample `compile_fail/*.axle` reçoit un en-tête machine-readable :

```axle
// EXPECT_ERROR: E0002
// EXPECT_HINT_CONTAINS: did you mean
// Test: undefined symbol used in main.

fn main() : void {
    let x = nonexistent_function(42);
}
```

Convention :
- `EXPECT_ERROR: E0NNN` — le code d'erreur attendu (au moins un).
- `EXPECT_HINT_CONTAINS: <substring>` — facultatif, vérifie que
  le hint contient cette substring.
- `EXPECT_ERROR_COUNT: N` — facultatif, exact count.

#### Harness Rust

```rust
// tests/integration_samples.rs (refonte)

use std::path::Path;
use std::process::Command;

#[test]
fn compile_pass_samples_compile_and_link() {
    for sample in walk_dir("tests/samples/compile_pass") {
        let output = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg("build")
            .arg(&sample)
            .arg("-o").arg(scratch_path(&sample))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "compile_pass sample failed: {}\nstdout: {}\nstderr: {}",
            sample.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        // Optional: run the binary if it has a main and check exit
        if has_main(&sample) {
            let run = Command::new(scratch_path(&sample)).output().unwrap();
            assert!(run.status.success(), "compile_pass binary exit non-zero");
        }
    }
}

#[test]
fn compile_fail_samples_emit_expected_error() {
    for sample in walk_dir("tests/samples/compile_fail") {
        let expectations = parse_expect_header(&sample);
        let result = run_sema(&sample);
        match result {
            Ok(_) => panic!("compile_fail sample passed sema: {}", sample.display()),
            Err(errors) => {
                for code in &expectations.expect_error {
                    assert!(
                        errors.iter().any(|e| &e.code.to_string() == code),
                        "expected {} in {}", code, sample.display(),
                    );
                }
                if let Some(needle) = &expectations.expect_hint_contains {
                    assert!(
                        errors.iter().any(|e| matches_hint(e, needle)),
                        "expected hint containing `{}` in {}", needle, sample.display(),
                    );
                }
            }
        }
    }
}
```

#### `.gitlab/ci/test.yml` — addition

```yaml
test:samples:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  cache:
    key:
      files:
        - Cargo.lock
    paths:
      - .cargo/registry/index
      - .cargo/registry/cache
      - .cargo/git/db
      - target/
    policy: pull-push
  variables:
    LLVM_SYS_180_PREFIX: /usr/lib/llvm-18
  script:
    - cargo build --release --bin axle
    - cargo test --release --test integration_samples
```

#### Migration des samples existants

90+ fichiers à scanner. Pour les `compile_fail`, ajouter
manuellement l'en-tête `EXPECT_ERROR: ...` à partir du nom de
fichier ou du commentaire existant. Exemples :

- `compile_fail/import_errors/undefined_import.axle` →
  `EXPECT_ERROR: E0002`
- `compile_fail/control_flow/break_outside_loop.axle` →
  `EXPECT_ERROR: E0008`
- `compile_fail/ownership/use_after_free.axle` (à créer) →
  `EXPECT_ERROR: E0506`

### 8.3 Cache cargo sur GitHub Actions (P-CI-05)

`.github/workflows/ci.yml` — ajouter à chaque job qui run cargo :

```yaml
      - uses: Swatinem/rust-cache@v2
        with:
          workspaces: ". -> target"
          shared-key: "${{ matrix.os }}"
```

**Gain estimé** : run de 10 min → 3-4 min.

### 8.4 Audit dépendances (P-CI-06)

```yaml
audit:
  name: Cargo audit + deny
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
    - uses: dtolnay/rust-toolchain@stable
    - uses: EmbarkStudios/cargo-deny-action@v1
    - uses: rustsec/audit-check@v1
      with:
        token: ${{ secrets.GITHUB_TOKEN }}
```

Plus un fichier `deny.toml` à la racine du workspace :

```toml
[graph]
all-features = true

[bans]
multiple-versions = "warn"
deny = []

[licenses]
allow = ["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC",
         "Unicode-DFS-2016", "CC0-1.0", "Zlib"]
confidence-threshold = 0.93

[sources]
unknown-registry = "deny"
unknown-git = "deny"
allow-registry = ["https://github.com/rust-lang/crates.io-index"]
```

### 8.5 Coverage report (P-CI-07)

```yaml
coverage:
  name: Code coverage
  runs-on: ubuntu-latest
  if: github.ref == 'refs/heads/main'
  steps:
    - uses: actions/checkout@v4
    - uses: dtolnay/rust-toolchain@stable
      with:
        components: llvm-tools-preview
    - run: cargo install cargo-llvm-cov --locked
    - run: cargo llvm-cov --workspace --html --output-dir coverage
    - uses: actions/upload-artifact@v4
      with:
        name: coverage
        path: coverage/
```

Hors scope court terme — peut attendre la 1.0.

### 8.6 Activer `--all-targets` clippy (P-CI-09)

Pré-requis :
1. Nettoyer les warnings dans les tests existants (mentionnés
   dans le commentaire de `.gitlab/ci/test.yml`) — ~30 min de
   travail.
2. Activer :

```yaml
test:clippy:
  script:
    - cargo clippy --workspace --all-targets -- -D warnings
```

### 8.7 Récapitulatif `.github/workflows/ci.yml` cible

```yaml
name: CI

on:
  push:
    branches: [main]
  pull_request:
    branches: [main]

env:
  CARGO_TERM_COLOR: always
  RUST_BACKTRACE: 1

jobs:
  guards:
    name: Guard scripts
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: bash tools/check_layers.sh
      - run: bash tools/check_no_dummy_span.sh
      - run: bash tools/check_no_debug_format_in_diag.sh

  fmt:
    name: Rustfmt
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with: { components: rustfmt }
      - run: cargo fmt --all -- --check

  clippy:
    name: Clippy
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with: { components: clippy }
      - uses: Swatinem/rust-cache@v2
      - name: Install LLVM
        run: |
          wget https://apt.llvm.org/llvm.sh
          chmod +x llvm.sh
          sudo ./llvm.sh 18
          echo "LLVM_SYS_180_PREFIX=/usr/lib/llvm-18" >> $GITHUB_ENV
      - run: cargo clippy --workspace --all-targets -- -D warnings

  test:
    name: Test ${{ matrix.os }}
    runs-on: ${{ matrix.os }}
    strategy:
      matrix:
        os: [ubuntu-latest, macos-latest, windows-latest]
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
        with: { shared-key: "${{ matrix.os }}" }
      - name: Install LLVM (Ubuntu)
        if: runner.os == 'Linux'
        run: |
          wget https://apt.llvm.org/llvm.sh
          chmod +x llvm.sh
          sudo ./llvm.sh 18
          echo "LLVM_SYS_180_PREFIX=/usr/lib/llvm-18" >> $GITHUB_ENV
      - name: Install LLVM (macOS)
        if: runner.os == 'macOS'
        run: |
          brew install llvm@18
          echo "LLVM_SYS_180_PREFIX=$(brew --prefix llvm@18)" >> $GITHUB_ENV
      - name: Install LLVM (Windows)
        if: runner.os == 'Windows'
        run: |
          choco install llvm --version=18.1.8
          echo "LLVM_SYS_180_PREFIX=C:\Program Files\LLVM" >> $env:GITHUB_ENV
      - run: cargo build --workspace --verbose
      - run: cargo test --workspace --no-fail-fast
      - run: cargo test --doc --workspace

  samples:
    name: Sample harness
    runs-on: ubuntu-latest
    needs: [test]
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - name: Install LLVM
        run: |
          wget https://apt.llvm.org/llvm.sh
          chmod +x llvm.sh
          sudo ./llvm.sh 18
          echo "LLVM_SYS_180_PREFIX=/usr/lib/llvm-18" >> $GITHUB_ENV
      - run: cargo build --release --bin axle
      - run: cargo test --release --test integration_samples

  audit:
    name: Audit deps
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: EmbarkStudios/cargo-deny-action@v1
```

### 8.8 Récapitulatif `.gitlab/ci/test.yml` cible

```yaml
test:fmt:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  script: cargo fmt --all -- --check

test:layers:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  script: bash tools/check_layers.sh

test:no-dummy-span:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  script: bash tools/check_no_dummy_span.sh

test:no-debug-format-in-diag:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  script: bash tools/check_no_debug_format_in_diag.sh

test:clippy:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  cache: *cargo-cache
  variables: { LLVM_SYS_180_PREFIX: /usr/lib/llvm-18 }
  script:
    # Once warnings cleaned, switch to --all-targets
    - cargo clippy --workspace --all-targets -- -D warnings

test:unit:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  cache: *cargo-cache
  variables: { LLVM_SYS_180_PREFIX: /usr/lib/llvm-18 }
  script: cargo test --workspace --no-fail-fast

test:samples:
  stage: test
  rules: [!reference [.rules-mr-or-default-branch, rules]]
  cache: *cargo-cache
  variables: { LLVM_SYS_180_PREFIX: /usr/lib/llvm-18 }
  needs: [test:unit]
  script:
    - cargo build --release --bin axle
    - cargo test --release --test integration_samples
```

### 8.9 Tableau de couverture CI cible

| Item | Avant | Après | Gain |
|---|---|---|---|
| Layer rules | jamais run | run sur chaque MR | bloque les régressions de layering |
| Span::dummy() | jamais run | run sur chaque MR | force `Span::Source` / `Inherited` / `RuntimeSynth` |
| `{:?}` types in diag | jamais run | run sur chaque MR | force `pretty_type` |
| Samples compile_pass | non testés | run sur chaque MR | confirme end-to-end exec |
| Samples compile_fail | skippés | run sur chaque MR + EXPECT_ERROR | force le bon code d'erreur |
| Cargo cache GitHub | pas en place | rust-cache | -7 min par build |
| cargo-deny | pas en place | tous les builds | bloque les depCVE |
| `--all-targets` clippy | désactivé | activé après cleanup | lint des tests aussi |
| Coverage | non | nightly main | métrique publique |

### 8.10 Trois priorités si on ne fait que le minimum

Si le temps disponible est limité, **les trois changements à faire
en priorité** :

1. **Activer `tools/check_layers.sh` + `check_no_dummy_span.sh` +
   `check_no_debug_format_in_diag.sh` en CI.** Coût : 5 lignes
   de YAML × 2 plateformes. Gain : régressions immédiates bloquées.

2. **Réécrire `tests/integration_samples.rs` pour exécuter sema +
   codegen sur tous les `compile_pass`** (sans même run l'exe).
   Coût : ~1 jour. Gain : 90+ samples deviennent un filet de
   sécurité.

3. **Annoter les samples `compile_fail` avec `EXPECT_ERROR: E0NNN`
   et ajouter le test correspondant.** Coût : ~1 jour pour
   parcourir tous les samples + le harness. Gain : régressions sur
   les codes d'erreur attrapées.


---

## 7. Polish

> Cette section liste les patches concrets : doublons à éliminer,
> helpers à introduire, strings à centraliser, code mort à
> supprimer, et patterns d'ownership à raffermir.

### 7.1 Doublons et patterns à factoriser

#### `D-01` — Quatre `convert_*` redondants pour les fonctions

**Constat.** `function.rs` contient `convert`, `convert_method`,
`convert_constructor`, `convert_destructor`. Chacune fait :

```rust
ctx.begin_function();
// bind self / params (4 variantes très proches)
let body = stmt::lower_block(ctx, &raw_body);
let locals = ctx.take_current_locals();
HirFunction { kind, id, name, params, return_type, body, locals, ... }
```

Le `HirFunctionBuilder` (`function_builder.rs`) factorise déjà ça,
mais les 4 fns ne l'utilisent pas systématiquement.

**Solution.** Refactor en :

```rust
// function/builder.rs
pub struct HirFunctionBuilder<'a, 'p> {
    ctx: &'a mut LowerCtx<'p>,
    kind: HirFunctionKind,
    name: String,
    return_type: HirType,
    params: Vec<HirParameter>,
    span: Span,
}

impl<'a, 'p> HirFunctionBuilder<'a, 'p> {
    pub fn new(ctx, kind, name, return_type, span) -> Self;
    pub fn with_params(self, params) -> Self;
    pub fn with_self_param(self, class_id, ownership) -> Self;
    pub fn build(self, body: &[Statement]) -> HirFunction;
}

// function/free.rs
pub fn lower(ctx, f, span) -> HirFunction {
    HirFunctionBuilder::new(ctx, HirFunctionKind::Free, &f.name, …)
        .with_params(lower_params(ctx, &f.params))
        .build(&f.body)
}

// function/method.rs idem mais .with_self_param + kind=Method
// function/ctor.rs  idem
// function/dtor.rs  idem
```

**Bénéfice.** ~150 LOC en moins, et `begin_function`/`take_current_locals`
encapsulés dans le builder.

#### `D-02` — `try_as_basic_value().left().ok_or_else(...)` répété

**Constat.** `cg.call_basic_value(site, "msg")` existe (helper
unique sur `HirCodegen`), mais 3+ sites évitent l'helper et codent
le pattern à la main :

- `concurrency.rs:98, 118, 266` (spawn_i64, await_i64, raw_alloc)
- `allocation.rs:188` (runtime_alloc retournant void)
- `builtins.rs:240` (`unwrap_or_else(|| cg.unit_placeholder())`)

**Solution.** Forcer l'usage du helper. Pour le cas où le fallback
unit_placeholder est légitime (callee void connu en advance),
ajouter un helper :

```rust
impl<'ctx, 'hir, 'ef> EmitFnCtx<'ctx, 'hir, 'ef> {
    /// Variant qui retourne `unit_placeholder()` quand l'appelé est
    /// void par sa signature LLVM. Utiliser uniquement quand le
    /// caller HIR a `ty: Unit`.
    pub fn call_or_unit(&self, site: CallSiteValue<'ctx>, ctx: &str)
        -> Result<BasicValueEnum<'ctx>, CodegenError>
    {
        match site.try_as_basic_value().left() {
            Some(v) => Ok(v),
            None    => Ok(self.unit_placeholder()),
        }
    }
}
```

#### `D-03` — Construction d'args pour `build_call`

**Constat.** Le pattern suivant apparaît 5+ fois :

```rust
let mut lowered: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len());
for a in args {
    lowered.push(cg.lower_expr(a)?.into());
}
```

(`calls.rs:49`, `allocation.rs:121`, `concurrency.rs:160`,
`misc.rs:141`, `builtins.rs:230`)

**Solution.** Helper :

```rust
impl<'ctx, 'hir, 'ef> EmitFnCtx<'ctx, 'hir, 'ef> {
    /// Lower a slice of HIR args to LLVM metadata values, ready for
    /// `build_call`.
    pub fn lower_args(&mut self, args: &[HirExpr])
        -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError>
    {
        let mut out = Vec::with_capacity(args.len());
        for a in args { out.push(self.lower_expr(a)?.into()); }
        Ok(out)
    }
}
```

**Bénéfice.** ~30 LOC en moins, lisibilité ++.

#### `D-04` — `build_entry_alloca` + `build_store` sans helper

**Constat.** Pattern :

```rust
let alloca = cg.build_entry_alloca(ty, name)?;
cg.builder.build_store(alloca, value)?;
```

apparaît dans `bind_parameters`, `var_decl::lower`, `as_ptr_or_spill`,
plusieurs sites de mem.rs.

**Solution.** Helper :

```rust
impl<'ctx, 'hir, 'ef> EmitFnCtx<'ctx, 'hir, 'ef> {
    /// Spill a value to a fresh entry-BB alloca and return the
    /// pointer to the slot.
    pub fn spill_to_alloca(
        &mut self, value: BasicValueEnum<'ctx>, name: &str
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let ty = value.get_type();
        let slot = self.build_entry_alloca(ty, name)?;
        self.builder.build_store(slot, value)?;
        Ok(slot)
    }
}
```

`as_ptr_or_spill` peut alors déléguer à `spill_to_alloca`.

#### `D-05` — `mk` test-helper redéfini dans chaque fichier de test codegen

**Constat.** `calls.rs:86`, `functions.rs:195`, `aggregates.rs:264`,
`mem.rs:469`, `assignment.rs:371`, `builtins.rs:277`, … Chacun
définit un `fn mk(name: &str, ret: HirType, stmts) -> HirFunction`
ou un équivalent.

**Solution.** Module `tests/helpers.rs` partagé :

```rust
// crates/axle_codegen/src/test_helpers.rs (sous #[cfg(test)])
#[cfg(test)]
pub mod test_helpers {
    use axle_diagnostics::Span;
    use axle_hir::*;

    pub fn sp() -> Span { Span::dummy() }

    pub fn empty_function(name: &str, body: Vec<HirStmt>, ret: HirType) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id:   FunctionId::new(0),
            name: name.into(),
            params: vec![], return_type: ret,
            body: HirBlock::new(body, sp()),
            throws: vec![], is_async: false, is_native: false,
            locals: vec![], span: sp(),
        }
    }

    pub fn int_lit(v: i64) -> HirExpr { ... }
    pub fn bool_lit(b: bool) -> HirExpr { ... }
    // ... etc
}
```

#### `D-06` — Lookup ID + fallback identique répété

**Constat.** Pattern dans sema :

```rust
ctx.naming.ids.functions_by_name.get(name).copied().or_else(|| {
    /* try imports */
    ctx.naming.ids.imports_by_name.get(name).cloned().and_then(|orig| {
        ctx.naming.ids.functions_by_name.get(&orig).copied()
    })
})
```

**Solution.** Helper sur `IdTable` :

```rust
impl IdTable {
    /// Resolve a name to a function id, following import aliases.
    pub fn lookup_function_thru_imports(&self, name: &str) -> Option<FunctionId> {
        if let Some(id) = self.functions_by_name.get(name).copied() { return Some(id); }
        let original = self.imports_by_name.get(name)?;
        self.functions_by_name.get(original).copied()
    }
}
```

#### `D-07` — `find_class_any_module` répété

`StdlibMetadata::find_class_any_module(name)` parcourt toutes les
modules. Appelé dans `stdlib_class::synthesize` plus deux autres
sites. OK aujourd'hui (~6 modules), à indexer si stdlib > 30.

#### `D-08` — `walk_args_for_errors` reproduit du walker normal

`LowerCtx::walk_args_for_errors(args)` existe pour collecter des
erreurs sans produire de HirExpr. Appelé dans 3+ paths d'erreur de
`expr/calls.rs`. C'est correct mais signal qu'on devrait avoir un
sub-walker explicite plutôt que d'oublier de l'appeler.

**Solution.** Sur le path d'erreur d'un call, factoriser :

```rust
fn make_error_call(ctx, callee, args, span) -> HirExpr {
    let _ = convert_expression(ctx, callee);
    ctx.walk_args_for_errors(args);
    ctx.make_error(span, HirType::Unit)
}
```

#### `D-09` — Boilerplate `for s in &block.stmts: stmt::lower(...)`

**Constat.** `stmt::lower_block` fait déjà ça, mais certains sites
codegen (concurrency.rs::spawn_thunk, exceptions::try_catch_stmt,
synchronized) le re-codent à la main pour avoir un comportement
légèrement différent (ex: pas de defer flush).

**Solution.** Conserver la duplication tant qu'elle est explicite et
documentée — chaque site a une raison de ne pas utiliser
`lower_block`. Mais ajouter un commentaire référant la raison.

### 7.2 Helpers à créer (récap)

#### Sema

| Nom | Module | Signature | Remplace |
|---|---|---|---|
| `lookup_function_thru_imports` | `IdTable` | `(&self, name) -> Option<FunctionId>` | D-06 |
| `class_def_for(id)` | `TypeIndices` | `(&self, id) -> Option<&HirTypeDef>` | P-SEMA-11 (resolve_method linear scan) |
| `make_error_call(ctx, callee, args, span)` | `expr/calls.rs` | helper privé | D-08 |
| `freeze_ids(&mut self)` | `SemaProgram` | `&mut self` | P-SEMA-03 (forcer le freeze de IdTable) |
| `pretty_type(types, ty)` | déjà existant | - | (rappel — déjà central) |

#### Codegen

| Nom | Module | Signature | Remplace |
|---|---|---|---|
| `lower_args(args)` | `EmitFnCtx` | `(&mut self, &[HirExpr]) -> Result<Vec<BasicMetadataValueEnum>>` | D-03 |
| `spill_to_alloca(val, name)` | `EmitFnCtx` | `(&mut self, BasicValueEnum, &str) -> Result<PointerValue>` | D-04 |
| `call_or_unit(site, ctx)` | `EmitFnCtx` | `(&self, CallSiteValue, &str) -> Result<BasicValueEnum>` | D-02 partiel |
| `current_self_id()` | `EmitFnCtx` | `(&self) -> Option<u32>` (encapsule le tracking propre) | P-CG-03 |
| `class_index(id)` | `TypeIndices` | `(&self, TypeId) -> &HirTypeDef` | P-SEMA-11 (côté codegen, déjà là) |

### 7.3 Strings à centraliser

#### Cibles dans `axle_codegen/src/error/msg.rs`

À ajouter au fichier existant :

```rust
// === Top-level constants ===
pub const TAIL_RETURNS_NO_RESULT: &str =
    "tail_returns set but body has no result expression";
pub const SUPER_OUTSIDE_CLASS: &str =
    "super(...) outside of a class method (no enclosing class)";
pub const SUPER_NO_BASE: &str =
    "super(...) in a class with no base";
pub const SPAWN_I64_MUST_RETURN_I64: &str =
    "axle_spawn_i64 must return an i64";
pub const AWAIT_I64_MUST_RETURN_I64: &str =
    "axle_await_i64 must return an i64";
pub const RAW_ALLOC_MUST_RETURN_PTR: &str =
    "axle_raw_alloc must return a pointer";
pub const BREAK_OUTSIDE_LOOP: &str = "break outside loop";
pub const CONTINUE_OUTSIDE_LOOP: &str = "continue outside loop";

// === Format helpers ===
pub fn super_no_ctor_in_base(base_id: TypeId) -> String {
    format!("super(...): base class TypeId({}) has no constructor", base_id.0)
}
pub fn no_system_signature(name: &str) -> String {
    format!("no system signature for `{}`", name)
}
pub fn string_id_out_of_range(id: u32) -> String {
    format!("string id {} out of range", id)
}
pub fn interior_nul_in_string<E: std::fmt::Display>(e: E) -> String {
    format!("interior NUL in string literal: {}", e)
}
pub fn llvm_native_init_failed<E: std::fmt::Display>(e: E) -> String {
    format!("LLVM native target init failed: {}", e)
}
pub fn param_index_missing(i: usize) -> String {
    format!("param index {} missing on LLVM function", i)
}
pub fn cannot_compute_sizeof_st<S: std::fmt::Debug>(st: S) -> String {
    format!("cannot compute sizeof({:?}) for runtime alloc", st)
}
pub fn runtime_allocator_returned_void(sym: &str) -> String {
    format!("runtime allocator `{}` returned void", sym)
}
pub fn await_cannot_produce(ty_pretty: &str) -> String {
    format!("await cannot yet produce {}", ty_pretty)
    //                              ^ pretty_type, pas {:?}
}
```

#### Cible dans `axle_common/src/abi/libraries.rs` (NEW)

```rust
//! Library names and environment variable keys used by the linker.
//!
//! Centralised here so `axle_codegen::binary` and `axle_cli::build`
//! reference the same identifiers — renaming a lib (e.g.
//! `axle_runtime` → `axle_rt`) is a one-line change.

pub const STDLIB_LIB_STEM: &str  = "axle_stdlib";
pub const RUNTIME_LIB_STEM: &str = "axle_runtime";
pub const STDLIB_ENV_VAR: &str   = "AXLE_STDLIB";
pub const RUNTIME_ENV_VAR: &str  = "AXLE_RUNTIME";
pub const BUILD_DIR_NAME: &str   = "axle_build";
```

`axle_codegen/src/binary/mod.rs` consomme ces constantes au lieu
de les hardcoder.

### 7.4 Suppression de code mort

#### `M-01` — `ownership/flow.rs` (650 LOC) si non activé

Si on choisit de désactiver `flow::check_function` (cf.
P-SEMA-14), la décision binaire :

- **Option A (conservatrice)** : sortir derrière un feature flag
  désactivé par défaut. Le code reste, le walker n'est appelé que
  si l'utilisateur passe `--check-flow-ownership` au CLI.
- **Option B (agressive)** : supprimer le module entièrement, et
  re-créer plus tard quand la fixpoint analysis sera réelle. Le
  module a coûté un audit énorme (P-18 → V4 §16) mais il n'apporte
  pas de valeur tant qu'il n'est pas terminé.

**Recommandation.** Option A pour la 1.0 publique — la suppression
brutale risque de re-introduire la dette plus tard.

#### `M-02` — `pending.rs` (60 LOC, 4 stubs)

À garder. Le pattern « un seul endroit pour les TODO codegen »
est précieux.

#### `M-03` — `naming::strip_qualifier`

Vérification : `grep -rn "strip_qualifier"` montre que la fn n'est
appelée nulle part en prod (uniquement testée). À retirer si non
utilisée.

```bash
$ grep -rn "strip_qualifier" crates/ | grep -v "fn strip_qualifier\|test_"
# (no output → unused)
```

À confirmer puis retirer.

#### `M-04` — Tests dupliqués entre fichiers de codegen

Plusieurs tests vérifient exactement la même propriété (un literal
int retourne le bon BasicValueEnum). Pas critique ; à passer en
revue si on veut serrer le runtime des tests.

### 7.5 Pointeurs et ownership — cleanup

#### `O-01` — Magic biases dans `flow.rs`

```rust
const PARAM_BIAS: u64 = 1;
const LOCAL_BIAS: u64 = 1 << 32;
```

À remplacer par une vraie enum :

```rust
#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
enum BindingKey {
    Local(u32),
    Param(u32),
}
```

#### `O-02` — `current_self_param` typed

Au lieu de `Option<u32>` (id brut), ajouter un newtype :

```rust
#[derive(Clone, Copy)]
pub struct SelfParamId(pub ParamId);

// Sur LowerCtx:
pub current_self_param: Option<SelfParamId>,
```

Empêche de confondre avec un autre `Param(id)`.

#### `O-03` — `Free` doit invalider le binding dans `flow.rs`

Quand `Free(local_id)` est lowered, le tracker doit basculer le
binding en `Consumed::Freed`. Aujourd'hui à vérifier — si oui OK,
sinon ajouter le test.

#### `O-04` — `Defer` doit conserver l'ownership state au pop

Quand on pop le `defer_stack` à la sortie d'une fonction, les
statements deferred sont lowered dans l'ordre LIFO. Si un defer
contient `free(p)`, l'ownership tracker sema doit voir ce free
comme étant à la fin. La sema ne walk pas le defer comme un statement
post-body — à vérifier.

---

## 8. CI/CD — améliorations requises

### 8.1 Jobs à ajouter sur GitLab

#### `test:layers` — appeler `tools/check_layers.sh`

```yaml
# .gitlab/ci/test.yml — ajouter:
test:layers:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  script:
    - ./tools/check_layers.sh
```

Pas besoin de cache cargo — le script ne fait que parser des
`Cargo.toml`. ~2 secondes wallclock.

#### `test:no-dummy-span` — appeler `tools/check_no_dummy_span.sh`

```yaml
test:no-dummy-span:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  script:
    - ./tools/check_no_dummy_span.sh
```

#### `test:no-debug-format-in-diag`

```yaml
test:no-debug-format:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  script:
    - ./tools/check_no_debug_format_in_diag.sh
```

#### `test:samples-pass` — exécuter tous les samples compile_pass

```yaml
test:samples-pass:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  cache: *cargo-cache
  variables:
    LLVM_SYS_180_PREFIX: /usr/lib/llvm-18
  script:
    - cargo build --release -p axle_cli
    - cargo test --release --test integration_samples_pass
```

Le test `integration_samples_pass.rs` (NEW, cf. §8.3) compile chaque
sample avec `axle build`, exécute le binaire, et vérifie exit 0.

#### `test:samples-fail` — vérifier que compile_fail produit la bonne erreur

```yaml
test:samples-fail:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  cache: *cargo-cache
  script:
    - cargo test --release --test integration_samples_fail
```

#### `test:audit` — `cargo-deny` + `cargo-audit`

```yaml
test:audit:
  stage: test
  rules:
    - !reference [.rules-mr-or-default-branch, rules]
  image: rustlang/rust:nightly  # cargo-deny needs nightly for some feats
  before_script:
    - cargo install cargo-deny
  script:
    - cargo deny check
```

Avec un fichier `deny.toml` à la racine :

```toml
[advisories]
yanked = "deny"
[bans]
multiple-versions = "warn"
[licenses]
allow = ["MIT", "Apache-2.0", "BSD-3-Clause", "ISC", "Unicode-DFS-2016"]
```

### 8.2 Jobs à ajouter sur GitHub Actions

#### Cache cargo

```yaml
# .github/workflows/ci.yml
- uses: Swatinem/rust-cache@v2
  with:
    workspaces: ". -> target"
    shared-key: "axle-${{ matrix.os }}"
```

Réduit le temps de build de ~10 min à ~3 min sur PR triviales.

#### Scripts de garde

```yaml
guard-scripts:
  name: Architectural guards
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
    - run: ./tools/check_layers.sh
    - run: ./tools/check_no_dummy_span.sh
    - run: ./tools/check_no_debug_format_in_diag.sh
```

### 8.3 Refonte du harness `integration_samples`

Aujourd'hui `tests/integration_samples.rs` ne fait que lexer +
parser et skip les `compile_fail`. **À remplacer par 3 fichiers**
distincts pour 3 phases de validation :

#### `tests/integration_samples_lex_parse.rs` (existant — gardé)

```rust
// Vérifie que tous les .axle de compile_pass et pending_features
// passent au lexer + parser sans erreur.
```

#### `tests/integration_samples_pass.rs` (NEW)

```rust
//! Run every `compile_pass/**/*.axle`:
//!   1. Compile via `axle build`.
//!   2. Execute the produced binary.
//!   3. Assert exit code 0.
//!
//! Skips `pending_features/` (those are documented WIP).

use std::process::Command;

fn iter_compile_pass_samples() -> impl Iterator<Item=PathBuf> { ... }

#[test]
fn all_compile_pass_samples_run_successfully() {
    for sample in iter_compile_pass_samples() {
        let out = compile_and_run(&sample);
        assert_eq!(
            out.status, Some(0),
            "{}: expected exit 0, got {:?}\nstderr: {}",
            sample.display(), out.status, out.stderr
        );
    }
}
```

#### `tests/integration_samples_fail.rs` (NEW)

```rust
//! Run every `compile_fail/**/*.axle`:
//!   1. Parse `// EXPECT_ERROR: E0NNN` header.
//!   2. Run sema/codegen, expect Err.
//!   3. Assert at least one diagnostic with the expected code.

#[derive(Debug)]
struct Expectation { code: ErrorCode, hint: Option<String> }

fn parse_expectation(source: &str) -> Option<Expectation> {
    // Look for `// EXPECT_ERROR: E0002`
    // and optional `// EXPECT_HINT: ...`
}

#[test]
fn all_compile_fail_samples_produce_expected_error() {
    for sample in iter_compile_fail_samples() {
        let source = std::fs::read_to_string(&sample).unwrap();
        let expectation = parse_expectation(&source)
            .unwrap_or_else(|| panic!("missing EXPECT_ERROR in {}", sample.display()));
        let result = compile_to_hir(&source);
        let errors = result.expect_err(&format!("{} expected to fail", sample.display()));
        assert!(
            errors.iter().any(|e| e.code == expectation.code),
            "{}: expected error {} in [{}]",
            sample.display(), expectation.code,
            errors.iter().map(|e| e.code.to_string()).collect::<Vec<_>>().join(", "),
        );
    }
}
```

Et chaque sample existant dans `compile_fail/` reçoit un en-tête :

```axle
// EXPECT_ERROR: E0002
// EXPECT_HINT: did you mean `another_function`?
fn main() : void {
    let x = unknown_function();
}
```

### 8.4 Métriques de qualité (long terme)

- **Coverage** : `cargo-llvm-cov` sur cron nightly, rapport
  exporté dans GitLab Pages.
- **Bench** : `criterion` sur cron hebdo, comparaison au baseline
  via `critcmp`.
- **Build matrix** : étendre à `aarch64-unknown-linux-gnu` et
  `aarch64-apple-darwin` avant la 1.0 (Mac M1+).
- **Doc** : `cargo doc --workspace` publié sur GitLab Pages avec
  tests dans la sidebar.

### 8.5 Récap matrice

| Check | GitLab CI | GitHub Actions | Fréquence |
|---|---|---|---|
| `cargo fmt --check` | ✅ | ✅ | every push |
| `cargo clippy --all-targets -D warnings` | ⚠️ no `--all-targets` | ✅ | every push |
| `cargo test --workspace` | ✅ | ✅ matrix 3 OS | every push |
| `cargo doc-test` | ❌ | ✅ | every push |
| `tools/check_layers.sh` | ❌ → **ADD** | ❌ → **ADD** | every push |
| `tools/check_no_dummy_span.sh` | ❌ → **ADD** | ❌ → **ADD** | every push |
| `tools/check_no_debug_format_in_diag.sh` | ❌ → **ADD** | ❌ → **ADD** | every push |
| `integration_samples_pass` | ❌ → **ADD** | ❌ → **ADD** | every push |
| `integration_samples_fail` | ❌ → **ADD** | ❌ → **ADD** | every push |
| `cargo deny check` | ❌ → **ADD** | ❌ → **ADD** | every push |
| Cache cargo | ✅ | ❌ → **ADD** | every push |
| Coverage | ❌ → schedule | ❌ → schedule | nightly |
| Criterion bench | ❌ → schedule | ❌ → schedule | weekly |
| `cargo-audit` | ❌ → **ADD** | ❌ → **ADD** | daily |

---

## 9. Plan de migration en vagues

> Chaque vague est conçue pour être landable indépendamment, avec
> un build vert à la fin. Les contraintes du §10 (tests, samples,
> API publique) sont préservées tout au long.

### Vague 1 — Sécuriser le CI (2-3 jours)

**Objectif** : aucune régression d'invariant ne peut désormais
passer en silence.

- [ ] Ajouter les 3 jobs `test:layers`, `test:no-dummy-span`,
  `test:no-debug-format` sur GitLab + GitHub.
- [ ] Réécrire `tests/integration_samples.rs` en 3 harnesses
  (lex_parse, pass, fail).
- [ ] Annoter chaque `compile_fail/**/*.axle` avec un en-tête
  `// EXPECT_ERROR: E0NNN`.
- [ ] Ajouter le cache cargo sur GitHub Actions.
- [ ] Ajouter `cargo-deny` + fichier `deny.toml`.
- [ ] Activer `--all-targets` sur clippy (et nettoyer les warnings
  pré-existants des intégrations tests).

**Critère de fin** : un PR qui introduit un `Span::dummy()` en prod
échoue. Un sample `compile_fail` sans `EXPECT_ERROR` échoue. Un
sample `compile_pass` qui produit un binaire qui exit 1 échoue.

### Vague 2 — Découper `SemaCtx` → `SemaProgram` + `LowerCtx<'p>` (1 sem)

**Objectif** : invariants de phase type-checkables.

- [ ] Créer `crates/axle_sema/src/hir_builder/program.rs` avec
  `SemaProgram` struct (champ `program`, `errors`, `ids`, `sigs`,
  `stdlib_meta`, `is_stdlib`).
- [ ] Promouvoir `IdTable` et `SignatureTable` en sous-modules
  séparés (`tables/id_table.rs`, `tables/signature_table.rs`).
- [ ] Réécrire `LowerCtx` comme un vrai struct avec lifetime `'p`,
  borrow `&IdTable`, `&SignatureTable`, `&mut HirProgram`,
  `&mut ErrorSink`.
- [ ] Migrer `passes/{register,signature,lower}.rs` pour qu'ils
  prennent les borrows typés.
- [ ] Migrer chaque fichier `expr/*.rs` et `stmt/*.rs` pour
  utiliser `&mut LowerCtx<'p>` plutôt que `&mut SemaCtx`.
- [ ] Ajouter `freeze_ids()` debug-asserted post pre-pass.
- [ ] Supprimer la double source de vérité `fn_return_types`
  (lecture via `program.functions[fid].return_type`).
- [ ] Supprimer la double source `stdlib_handle_classes`
  (uniquement `program.stdlib_handle_classes`).

**Critère de fin** : compile vert, 100% des tests passent, le
borrow checker rejette toute mutation de `IdTable` après
`freeze_ids()`.

### Vague 3 — Découper `HirCodegen` → `ProgramCodegen` + `EmitFnCtx<'ef>` (1 sem)

**Objectif** : aucune fuite cross-function du per-function state.

- [ ] Renommer `HirCodegen` → `ProgramCodegen<'ctx, 'hir>` et
  retirer le champ `state`.
- [ ] Créer `EmitFnCtx<'ctx, 'hir, 'ef>` qui borrow
  `&'ef mut ProgramCodegen<'ctx, 'hir>`.
- [ ] Migrer chaque helper qui touchait au per-function state vers
  `EmitFnCtx` (`build_entry_alloca`, `flush_pending_defers`,
  `current_block_is_terminated`, `current_function`,
  `as_ptr_or_spill`).
- [ ] Migrer `functions::emit_body` pour construire un
  `EmitFnCtx` localement et le passer aux sous-modules
  (`stmt::lower`, `expr::lower`).
- [ ] Supprimer `reset_per_function_state` (devenu inutile).
- [ ] Patcher P-CG-03 : `current_this` basé sur `f.kind.class()`,
  pas sur le nom du param.
- [ ] Split `mod.rs` : helpers en sous-modules (cf. §5.3.1).

**Critère de fin** : compile vert, tests passent, debug-assert
sur loop_stack/defer_stack non vide ne tombe jamais.

### Vague 4 — Centraliser strings + ajouter helpers (3-4 jours)

**Objectif** : zéro `format!` inline pour des diagnostics.

- [ ] Étendre `axle_codegen::error::msg` avec les 12 nouvelles
  constantes/factories listées en §7.3.
- [ ] Créer `axle_common::abi::libraries`.
- [ ] Migrer `binary/mod.rs` pour utiliser `libraries::*`.
- [ ] Migrer `concurrency.rs`, `allocation.rs`, `expr.rs`,
  `functions.rs`, `misc.rs`, `builtins.rs`, `mod.rs` pour utiliser
  `error::msg::*`.
- [ ] Ajouter helpers `EmitFnCtx::lower_args`,
  `EmitFnCtx::spill_to_alloca`, `EmitFnCtx::call_or_unit`.
- [ ] Refactor `D-01` (4 `convert_*` redondants) en
  `HirFunctionBuilder` unique.
- [ ] Supprimer code mort `M-03` (`naming::strip_qualifier` si
  vraiment unused).

**Critère de fin** : `grep -rn 'format!(' crates/axle_codegen/src/`
hors `error/msg.rs` et `labels.rs` ne montre plus de hits inline
diagnostic. `wc -l` du codegen baisse de ~150 lignes.

### Vague 5 — Implémenter TryCatch + Range + élargir spawn (2-3 sem)

**Objectif** : éliminer 4-5 Unsupported visibles utilisateur.

- [ ] **TryCatch real** : LLVM landingpad + personality function
  + `__axle_throw` qui propage. Modifier
  `exceptions::try_catch_stmt`, ajouter le runtime `axle_personality`.
  Sample test `try_catch_caught.axle`.
- [ ] **`Range<T>` stdlib** : ajouter struct stdlib `Range<T>` avec
  `next()`/`done`. Lowering `for (const x of a..b)` via le iterator
  protocol stdlib. Désactiver la heuristique range-only dans
  `loops::for_of`.
- [ ] **iterator protocol** : interface `Iterable<T>` stdlib avec
  `iter() -> Iterator<T>`. `for-of` sur tout `Iterable<T>` lowered
  via `iter().next()`.
- [ ] **`spawn obj.method(...)`** : supporter `HirCallTarget::Method`
  dans `concurrency::spawn_expr`. Capture du receiver dans le
  thunk struct.
- [ ] **`spawn` sur `HirCallTarget::Builtin`** : décider — est-ce
  utile ? Sinon documenter comme intentionnellement non supporté.

**Critère de fin** : 4 samples nouvels qui passent (try_catch,
range_iter, iter_arraylist, spawn_method).

### Vague 6 — Closure de `axle_codegen → axle_ast` + LSP Phase 5 (2-3 sem)

**Objectif** : R-INV-10 sans `KNOWN_VIOLATIONS`.

- [ ] Auditer pourquoi `axle_codegen` a `axle_ast` en
  `[dev-dependencies]` — quels tests utilisent l'AST ?
- [ ] Si les tests construisent un AST puis le sema-low, les migrer
  pour qu'ils consomment un `HirProgram` synthétique direct (test
  helpers `D-05`).
- [ ] Retirer `axle_ast` des deps de `axle_codegen`.
- [ ] Retirer `KNOWN_VIOLATIONS=("axle_codegen:axle_ast")` du
  script `check_layers.sh`.
- [ ] **LSP Phase 5** : architecture salsa-style pour incrémentalité.
  Hors scope core, voir audit existant §3.

**Critère de fin** : `tools/check_layers.sh` passe sans
`KNOWN_VIOLATIONS`. R-06 du spec 00-SETUP est strictement vrai.

### Récap timeline

```
Sem 1     [VAGUE 1]   CI gates  ━━━━━━━━━━━━━━━━━━━━
Sem 2-3   [VAGUE 2]   SemaCtx split  ━━━━━━━━━━━━━━━━
Sem 4     [VAGUE 3]   HirCodegen split  ━━━━━━━━━━━━━
Sem 5     [VAGUE 4]   Strings + helpers  ━━━━━━━━━━━━
Sem 6-8   [VAGUE 5]   TryCatch + Range + spawn  ━━━━━
Sem 9-11  [VAGUE 6]   Layer closure + LSP  ━━━━━━━━━━

Effort total : 6-8 semaines à plein temps
```

---

## 10. Contraintes à conserver

> Pendant tout le refactor, les invariants suivants ne doivent pas
> être cassés. Chaque vague de §9 inclut une étape de validation.

### 10.1 Tests unitaires

- **Tous les tests existants doivent rester verts**. La règle est :
  refactor d'abord, supprime ensuite. Si un test devient
  obsolète parce qu'il testait un détail d'impl qui change, ne
  pas le supprimer dans la même PR — d'abord migrer le test pour
  qu'il continue de passer (même si peut-être trivialement), puis
  supprimer dans une PR séparée.
- **Pas de skip non documenté**. Si un test devient flaky pendant
  une vague, l'ignorer avec un `#[ignore = "VAGUE-N: ..."]` qui
  référence le ticket de la vague qui l'a cassé.
- **Coverage par module ne diminue pas**. Tracker pré- et
  post-vague.

### 10.2 Samples Axle

- **Tous les `compile_pass/**/*.axle` qui passent aujourd'hui
  doivent continuer à passer**. Le harness §8.3 `integration_samples_pass`
  est la garantie.
- **Tous les `compile_fail/**/*.axle` qui échouent aujourd'hui
  avec un certain code d'erreur doivent continuer à échouer avec
  ce code**. Annotation `EXPECT_ERROR: E0NNN` sur chaque sample
  + harness `integration_samples_fail`.
- **`pending_features/**/*.axle`** : ces samples ne sont jamais
  censés passer. Ne pas les bouger ou les promouvoir sans s'assurer
  que la feature manquante est landée.

### 10.3 API publique

- **`axle_sema::analyze` / `analyze_with_stdlib` / `analyze_stdlib_module`**
  restent disponibles avec leur signature actuelle. Si la migration
  `LowerCtx` change l'impl interne, l'API reste stable.
- **`axle_codegen::Compiler` et `compile_hir_to_module` /
  `compile_hir_to_binary`** restent disponibles avec leur signature
  actuelle.
- **`axle_hir::HirProgram`** : la structure est mutable (refactor en
  vague 2 va peut-être ajouter ou réagencer), mais le contrat
  `analyze(...) → Result<HirProgram, ...>` reste stable.
- **CLI** : `axle build`, `axle run`, `axle check` (et les flags
  documentés) restent identiques. Les nouveaux flags
  (`--check-flow-ownership` cf. §7.4) sont **opt-in**.

### 10.4 Conventions de nommage

- **`naming::SELF_PARAM_NAME = "self"`** : ne pas changer (impact
  sur les programmes utilisateur qui dépendent de `this` lowering).
- **`fn_name::*` constantes** : ne pas renommer (ABI stdlib).
- **`stdlib_symbol::mangle()`** : ne pas changer la convention
  `__axle_stdlib_<module>_<name>` (impact sur le lien stdlib
  pré-compilée).
- **`naming::CTOR_SUFFIX = "::__ctor"` / `DTOR_SUFFIX`** : ne pas
  changer (impact sur le re-targeting des `super(...)`).

### 10.5 Layout LLVM

- **L'ABI émise pour les classes** ne doit pas changer entre la
  refonte et avant — programs déjà compilés avec stdlib bitcode
  pré-compilée doivent continuer de linker.
- **`axle_runtime.a` / `axle_stdlib.a`** : signatures C des symboles
  exportés sont gravées. Les renommages de symboles internes Rust
  sont OK tant que le `extern "C"` reste identique.

### 10.6 Documentation

- **`.claude/docs/00-SETUP.md`** : à mettre à jour si on retire la
  KNOWN_VIOLATIONS `axle_codegen:axle_ast` (vague 6).
- **`.claude/docs/04-SEMA.md`** : à mettre à jour si on landait le
  split SemaProgram + LowerCtx — décrire la nouvelle architecture.
- **`.claude/docs/06-CODEGEN.md`** : à mettre à jour si on landait
  le split ProgramCodegen + EmitFnCtx.
- **`CLAUDE.md`** : règles 1-9 restent inchangées. Ajouter une
  règle 10 « strings d'erreur via `error::msg` ».

---

## 11. Annexes

### 11.1 Inventaire des fichiers > 300 lignes

> Sources de complexité — candidats prioritaires au split.

#### `axle_sema`

| Fichier | LOC | Statut |
|---|---|---|
| `error.rs` | 711 | OK (factories), split optionnel en `error/{mod, factories, sink}.rs` |
| `tests/core.rs` | 1286 | OK (tests par catégorie) |
| `tests/error_cases.rs` | 290 | OK |
| `hir_builder/passes.rs` | 723 | **À split** (P-SEMA-07) — `passes/{mod, helpers, register, signature, lower}.rs` |
| `hir_builder/ctx.rs` | 547 | **À split** (P-SEMA-08) — `ctx/{mod, factories, lookup, scoping}.rs` |
| `hir_builder/expr/mod.rs` | 510 | Tests à extraire (P-SEMA-09) |
| `hir_builder/ownership/flow.rs` | 649 | Skeleton (P-SEMA-14) — feature flag ou suppr |
| `hir_builder/stdlib_class/mod.rs` | 455 | OK |
| `hir_builder/function.rs` | 303 | À fusionner avec `function_builder.rs` (D-01) |
| `hir_builder/types.rs` | ~280 | OK |
| `hir_builder/return_type.rs` | 59 | OK (petit) |

#### `axle_codegen`

| Fichier | LOC | Statut |
|---|---|---|
| `hir_codegen/mod.rs` | 550 | **À split** (P-CG-02) — `mod.rs` (top) + `helpers/{...}.rs` |
| `hir_codegen/concurrency.rs` | 523 | OK (cohérent) |
| `hir_codegen/match_expr.rs` | ~480 | OK |
| `hir_codegen/builtins.rs` | 458 | OK |
| `hir_codegen/error.rs` | 409 | OK (factories) |
| `hir_codegen/functions.rs` | 355 | À split en `functions/{mod, bind_params, default_return}.rs` |
| `hir_codegen/expr.rs` | 204 | OK ; literals à extraire (P-CG-04) |
| `hir_codegen/stmt.rs` | ~440 | OK (dispatcher) |
| `hir_codegen/mem.rs` | 666 | À évaluer (mémoire à thèmes — peut être split) |
| `hir_codegen/aggregates.rs` | ~500 | OK |
| `hir_codegen/calls.rs` | 137 | OK |
| `hir_codegen/runtime_call.rs` | 104 | OK |
| `hir_codegen/allocation.rs` | 213 | OK |
| `hir_codegen/abi_resolver.rs` | 180 | OK |
| `hir_codegen/labels.rs` | ~300 | OK (split optionnel par thème) |
| `hir_codegen/binary/mod.rs` | ~600 | strings à remonter (P-COMMON-01) |

#### `axle_common`

| Fichier | LOC | Statut |
|---|---|---|
| `abi.rs` | 677 | OK ; split optionnel cf. §5.4 |

### 11.2 Inventaire des `Unsupported`

> Liste des `CodegenError::Unsupported` actifs en codegen — chacun
> est documenté dans la roadmap.

| Site | Feature | Roadmap |
|---|---|---|
| `pending::range_binary` | `a..b` standalone (Range stdlib) | Vague 5 |
| `pending::async_block` | `async { ... }` blocks | Vague 5+ (closure conv) |
| `pending::type_check` | `x is T` (RTTI) | Roadmap moyen-terme |
| `pending::lambda` | `\|x\| x + 1` capture | Vague 5+ |
| `concurrency::spawn` Method/Builtin | spawn non-Function | Vague 5 |
| `concurrency::spawn` stdlib_handle | spawn `new HandleClass()` | Vague 5+ (different FFI shape) |
| `match_expr::*` certains patterns | match ranges, guards | Roadmap |
| `stmt::TryResources` | try-with-resources | Roadmap |
| `stmt::Unset` | `unset(x)` | Bas priorité |
| `stmt::NestedItem(Type)` | nested type decl | Roadmap |
| `expr::Global` | global variables | Vague 5+ |
| `loops::for_of` non-Range | iterable protocol | Vague 5 (P-CG-10) |
| `loops::for_in` non-Range | idem | Vague 5 |
| `calls::Lambda/Import` | lambda/import call | Vague 5+ |

### 11.3 Inventaire des `unwrap` / `expect` en production

> Cibles pour le futur script `tools/check_no_unwrap.sh` (R-INV-11).
> La plupart sont légitimes (invariant garanti par construction) mais
> certains sont fragiles.

#### `axle_sema`

| Site | Justification | Fragilité |
|---|---|---|
| `scope.rs:95` `expect("at least one frame")` | Maintenu par convention `enter`/`exit` | ⚠️ Moyenne (P-SEMA-15) |
| `stmt/var_decl.rs:181` `expect(...)` | À investiguer | ⚠️ À auditer |

#### `axle_codegen`

| Site | Justification | Fragilité |
|---|---|---|
| `mod.rs:reset_per_function_state` | `debug_assert!` sur loop_stack/defer_stack vide — runtime check | ✅ OK |
| Tests : `Span::dummy()` partout | Permis sous `#[cfg(test)]` | ✅ OK |

**Verdict.** Globalement, le codebase est **propre côté unwrap** —
les seuls `unwrap`/`expect` survivants en production sont sur des
invariants documentés. Le futur script `check_no_unwrap.sh` peut
whitelister ces 2-3 sites.

### 11.4 Inventaire des sentinelles `Id::new(0)`

> `TypeId::new(0)` / `FunctionId::new(0)` hors tests.

```bash
$ grep -rn "TypeId::new(0)\|FunctionId::new(0)" crates/ \
   | grep -v "mod tests\|#\[test\]\|#\[cfg(test)\]"
# Tous les hits sont dans les blocs `#[cfg(test)]` au sein des
# fichiers de production. ✅ OK.
```

Aucun usage en production. Les `placeholder ID(0)` cités dans
l'audit sont historiques, déjà nettoyés. ✅

### 11.5 Mapping problèmes → vagues

| ID | Description | Vague |
|---|---|---|
| P-CI-01 à P-CI-12 | CI gates manquants | **Vague 1** |
| P-SEMA-01, 02, 03, 04, 05 | SemaCtx god-object + double sources | **Vague 2** |
| P-SEMA-06 | 3 walks AST (option) | Pas urgent |
| P-SEMA-07, 08, 09, 10 | Splits sema | **Vague 2** |
| P-SEMA-11 | resolve_method linear scan | **Vague 2** |
| P-SEMA-12 | StdlibMetadata lookup | Pas urgent |
| P-SEMA-13 | flow.rs sans fixpoint | **Vague 5** (impl real) |
| P-SEMA-14 | flow.rs activé alors que skeleton | **Vague 1** (feature flag) |
| P-SEMA-15, 16 | expect en prod | **Vague 4** |
| P-SEMA-17 | range_check incomplet | **Vague 1** (sema-side reject for-of non-Range) |
| P-OWN-01, 02 | counter limites documentées | **Vague 5** (real flow) |
| P-OWN-03 | self_param typed | **Vague 4** |
| P-OWN-04 | magic biases | **Vague 4** |
| P-OWN-05, 06, 07 | Tests + roadmap | Vague 5+ |
| P-CG-01 | HirCodegen god-object | **Vague 3** |
| P-CG-02 | mod.rs trop gros | **Vague 3** |
| P-CG-03 | current_this par nom | **Vague 3** |
| P-CG-04 | literals inline | **Vague 4** |
| P-CG-05 | pending.rs OK | À garder |
| P-CG-06 | bind_params skip helper | **Vague 3** |
| P-CG-07 | fall back silencieux | **Vague 4** |
| P-CG-08, 09 | Constructor/RuntimeCall args | À documenter, vague 4 |
| P-CG-10 | bind_for_pattern stub | **Vague 1** (Unsupported) + Vague 5 (real iter) |
| P-CG-11 | TryCatch MVP | **Vague 5** |
| P-CG-12 | int literal range | À auditer côté sema, vague 4 |
| P-CG-13 | merge_bb unreachable | OK fonctionnel |
| P-CG-14 | spawn limité | **Vague 5** |
| P-CG-15 | Pending unsupported | **Vague 5** |
| P-CG-16 | Lambda/Import → Internal | **Vague 4** (reclasser Unsupported) |
| P-HIR-01 | Import placeholder | **Vague 5** |
| P-HIR-02 | HirType::Error → codegen | **Vague 4** (release-build assert) |
| P-COMMON-01 | binary strings | **Vague 4** |

### 11.6 Référence rapide — ABI centralisée

> Inventaire des centralisations qu'il faut **ne pas dupliquer** —
> tout passage par ces modules.

#### Stdlib FFI (`axle_common::abi`)

```rust
stdlib_symbol::PREFIX                        // "__axle_stdlib_"
stdlib_symbol::mangle(module, name)          // → "__axle_stdlib_io___println"
stdlib_symbol::mangle_method(module,c,m)     // → "__axle_stdlib_io_FileWriter_close"

stdlib_naming::FACTORY_SUFFIX                // "Factory"
stdlib_naming::CTOR_METHOD_SUFFIX            // "_new"
stdlib_naming::factory_name_for(class)       // "MutexFactory" pour "Mutex"

mod_path::IO                                 // "io"
mod_path::SYSTEM                             // "system"
mod_path::COLLECTIONS                        // "collections"
mod_path::CONCURRENT                         // "concurrent"
// ... (à étendre selon stdlib)

fn_name::PRINT / PRINTLN / EXIT / SLEEP / NOW
fn_name::THROW / FREE / MALLOC
fn_name::ARENA_ALLOCATE / ARENA_RESET
fn_name::REFCOUNT_INCREMENT / DECREMENT
fn_name::SHARED_ALLOC / SHARED_FREE
fn_name::MUTEX_LOCK / MUTEX_UNLOCK
// ... (à compléter)

symbol::THROW                                // "__axle_throw"
symbol::ARENA_ALLOCATE                       // "axle_arena_allocate"
symbol::SHARED_ALLOC                         // "axle_shared_alloc"
symbol::SPAWN_I64 / AWAIT_I64
// ... (constantes pour TOUTES les FFI runtime)

printf_spec::PRINTF_D_SPEC / PRINTF_F_SPEC / PRINTF_S_SPEC / ...
// (fmt-string + wrapper-symbol pour chaque type printf)

RUNTIME_FUNCTIONS: &[RuntimeFunction]
// table déclarative de tous les symboles runtime (nom + params + return)
```

#### Naming HIR (`axle_hir::naming`)

```rust
QUALIFIED_SEP   = "::"
CTOR_SUFFIX     = "::__ctor"
DTOR_SUFFIX     = "::__dtor"
LLVM_SEP        = "."
INTERNAL_PREFIX = "__"
SELF_PARAM_NAME = "self"
FUTURE_TYPE_NAME = "Future"
ASYNC_FUTURE_TYPE_NAME = "AsyncFuture"

ctor_of(class)       // "Box::__ctor"
dtor_of(class)       // "Box::__dtor"
qualify(class, m)    // "Counter::inc"
strip_qualifier(s)   // ("Counter", "inc")
llvm_name(c, m)      // "Counter.inc"
is_internal(name)    // true si commence par "__"
```

#### Labels LLVM (`axle_codegen::labels`)

60+ constantes (`LL_ENTRY_BB`, `LL_RECV_TMP`, `LL_FIELD_LOAD`,
`LL_HEAP_ALLOC`, …) et factories (`ll_field_gep(i)`,
`ll_system_call(name)`, …). **Aucun label LLVM ne devrait être
construit en `format!` au site d'usage.**

#### Erreurs codegen (`axle_codegen::error::msg`) — à **étendre** §7.3

Constantes + factories pour tous les messages d'erreur internes
(non-utilisateur). Chaque `internal_err(...)` du codegen doit
référencer une de ces fonctions.

#### Erreurs sema (`axle_sema::SemanticError::*`) — déjà OK

54 factories nommées. Chaque diagnostic sema utilise un de ces
constructeurs — pas de `format!` inline.

---

## Conclusion

Le compilateur Axle a un **socle architectural solide** : pipeline
bien séparé, dispatchers exhaustifs, centralisations ABI/labels
existantes, audit interne v4-v5 ayant déjà landé un grand nombre de
réfactorings. Mais pour atteindre la qualité production publique,
**3 chantiers structurants** restent à mener :

1. **Sécuriser les invariants** au niveau CI (3 scripts orphelins,
   harness samples manquant) — Vague 1, **3 jours**.
2. **Finaliser les splits god-object** (`SemaCtx`, `HirCodegen`)
   pour rendre les invariants type-checkables — Vagues 2 + 3,
   **2 semaines**.
3. **Combler les Unsupported visibles utilisateur** (TryCatch
   real, Range stdlib, iterator protocol, spawn élargi) —
   Vague 5, **2-3 semaines**.

Les Vagues 4 et 6 (polish + closure layer violation) sont des
finitions de **3-4 jours + 2-3 semaines** qui peuvent partiellement
chevaucher.

**Effort total estimé : 6-8 semaines à plein temps** d'un
développeur senior.

Le rapport ne propose **aucune cassure** des contrats existants : les
signatures publiques de `analyze_*`, `Compiler::compile_*`, le CLI
et les conventions de naming HIR sont préservées. Les tests unitaires
et samples Axle restent verts à chaque vague.

À l'arrivée, le compilateur sera :
- **Type-safe par phase** (impossible de muter une `IdTable` figée)
- **Lifetime-safe par fonction** (impossible de fuir le state d'une
  `EmitFnCtx`)
- **Testé end-to-end** (90+ samples vérifiés à chaque PR)
- **Garde-fou-protégé** (3 scripts CI + R-INV-01 à R-INV-15)
- **Prêt pour l'open source**.

*— Fin du rapport.*
