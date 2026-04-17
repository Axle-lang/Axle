# RAPPORT D'ARCHITECTURE — HIÉRARCHIE, RESPONSABILITÉS, COUPLAGE

> **Portée** : l'ensemble des 9 crates du workspace Axle, vus sous l'angle de
> leur organisation interne, de leur hiérarchie modulaire, et de la distribution
> des responsabilités.
>
> **Complémentaire à** `AXLE_SEMA_CODEGEN_REARCHITECTURE.md` (qui traitait des
> bugs structurels sema/codegen). Ce rapport se concentre sur **l'architecture
> du code elle-même** : topologie des crates, hiérarchie des modules, fonctions
> mal placées, monolithes à découper, dispatches impurs, code legacy cohabitant
> avec du code actif.
>
> **Thèse centrale** : un projet bien architecturé est plus facile à maintenir,
> à déboguer, à faire évoluer. Axle a des poches d'excellente structure
> (`pass2_resolution/` avec ses 19 fichiers thématiques) qui cohabitent avec des
> zones de chaos (`ir/structs.rs` labellisé *GOD MODULE* par son propre README).
> Cette incohérence est elle-même le principal problème : les conventions ne
> sont pas appliquées uniformément.

---

## TABLE DES MATIÈRES

1. [Synthèse exécutive](#1-synthèse-exécutive)
2. [Topologie des crates](#2-topologie-des-crates)
   - 2.1. [Graphe de dépendances actuel](#21-graphe-de-dépendances-actuel)
   - 2.2. [Dépendances problématiques](#22-dépendances-problématiques)
   - 2.3. [Cohabitation de deux analyses mémoire](#23-cohabitation-de-deux-analyses-mémoire)
   - 2.4. [Topologie cible](#24-topologie-cible)
3. [Hiérarchie des modules — incohérences](#3-hiérarchie-des-modules--incohérences)
   - 3.1. [Poches de bonne organisation](#31-poches-de-bonne-organisation)
   - 3.2. [Refonte parallèle inachevée dans axle_codegen](#32-refonte-parallèle-inachevée-dans-axle_codegen)
   - 3.3. [Structure asymétrique du parser](#33-structure-asymétrique-du-parser)
   - 3.4. [Module "legacy" cohabitant avec son remplaçant](#34-module-legacy-cohabitant-avec-son-remplaçant)
   - 3.5. [Dossier `analyzer/` plat mélangeant passes et helpers](#35-dossier-analyzer-plat-mélangeant-passes-et-helpers)
4. [Fonctions au mauvais endroit](#4-fonctions-au-mauvais-endroit)
   - 4.1. [Primitives de basic-block coincées dans `loops.rs`](#41-primitives-de-basic-block-coincées-dans-loopsrs)
   - 4.2. [`TypeMapper` : god object à éclater](#42-typemapper--god-object-à-éclater)
   - 4.3. [`structs.rs` : huit responsabilités en un seul module](#43-structsrs--huit-responsabilités-en-un-seul-module)
   - 4.4. [`stdlib_loader` dans sema fait du parsing](#44-stdlib_loader-dans-sema-fait-du-parsing)
   - 4.5. [`synthesize_class_members` : logique de codegen dans sema](#45-synthesize_class_members--logique-de-codegen-dans-sema)
   - 4.6. [Quatre points d'entrée redondants dans `axle_codegen/lib.rs`](#46-quatre-points-dentrée-redondants-dans-axle_codegenlibrs)
5. [Gros blocs en vrac dans les match](#5-gros-blocs-en-vrac-dans-les-match)
   - 5.1. [`type_walk.rs::infer_statement_types` — branche Declaration](#51-type_walkrsinfer_statement_types--branche-declaration)
   - 5.2. [`type_check.rs::check_statement` — branches inline](#52-type_checkrscheck_statement--branches-inline)
   - 5.3. [`map_type` — 117 lignes de match](#53-map_type--117-lignes-de-match)
   - 5.4. [`codegen_for_of` — une fonction, huit étapes](#54-codegen_for_of--une-fonction-huit-étapes)
   - 5.5. [`codegen_expression` — dispatch mélangé avec logique](#55-codegen_expression--dispatch-mélangé-avec-logique)
6. [Monolithes à découper](#6-monolithes-à-découper)
7. [Code mort, legacy, TODO cachés](#7-code-mort-legacy-todo-cachés)
8. [Dispatches impurs](#8-dispatches-impurs)
9. [Architecture cible — nouvelle arborescence complète](#9-architecture-cible--nouvelle-arborescence-complète)
10. [Conventions à adopter et à enforcer](#10-conventions-à-adopter-et-à-enforcer)
11. [Plan de migration architectural](#11-plan-de-migration-architectural)
12. [Annexes](#12-annexes)

---

## 1. Synthèse exécutive

Le diagnostic de cette seconde passe se résume en **sept dettes architecturales
majeures**, distinctes de celles du premier rapport :

| # | Dette architecturale                                    | Preuve concrète                                                  |
|---|---------------------------------------------------------|------------------------------------------------------------------|
| 1 | **Deux analyses mémoire parallèles** qui ne communiquent pas | `axle_sema/pass5_ownership/` + `axle_safety/analysis/` (7 passes CFG) |
| 2 | **Un vrai CFG existe mais n'est pas réutilisé**         | `axle_safety/src/cfg.rs` (458 lignes) ignoré par sema            |
| 3 | **`axle_sema` fait du parsing**                         | `stdlib_loader.rs` tokenize/parse des `.axle`                    |
| 4 | **Refonte parallèle inachevée**                         | Dossiers `ir/` ET `emit/` dans `axle_codegen/src/`               |
| 5 | **God objects identifiés et documentés mais non corrigés** | `structs.rs` "GOD MODULE" (son propre README le dit), `TypeMapper` 20 fonctions 9 responsabilités |
| 6 | **Asymétrie d'organisation**                            | `pass2_resolution/` : 19 fichiers thématiques. `type_walk.rs` (Pass 3 équivalent) : monolithe de 549 lignes |
| 7 | **Legacy cohabite avec son remplaçant**                 | `type_inference/` marqué "sera supprimé en Phase F" mais toujours en production |

Autres observations importantes :

- **Quatre points d'entrée redondants** dans `axle_codegen/lib.rs` :
  `compile_program`, `compile_typed_program`, `compile_and_emit`,
  `compile_typed_program_to_binary`. Trois variantes du même builder.
- **`axle_ast` dépend de `axle_lexer`**. Pourquoi un AST aurait-il besoin
  d'un lexer ? L'AST devrait être un type pur, indépendant des tokens.
- **Parser asymétrique** : `declarations/` est un dossier de 5 fichiers (bien
  découpé). `statements/mod.rs` = 1000 lignes, `expressions.rs` = 893 lignes
  (monolithes).
- **Dispatch impur** : `statements.rs` contient un match où 2 branches
  (`Expression` et `Synchronized`) ont de la logique inline de 5 et 8 lignes.
- **`throw_ctx_stack` dans `Analyzer`** existe pour contourner l'absence de
  Pass 4 exception-check. Un contournement maintenu en permanence.
- **`panic!` dans `Analyzer::new()`**. Sur l'enregistrement des builtins. Le
  commentaire justifie : "une erreur ici serait un bug programmeur". Mais la
  fonction `register_builtins` retourne un `Result` — signature qui ment.

La thèse : **on peut éliminer la plupart de ces dettes par un effort
d'hygiène architecturale**, sans réécrire la logique métier. Les règles
existent (`rules/core.md` § 3.3 interdit les wildcards, § 5.3 limite les
fonctions), il manque leur application uniforme.

---

## 2. Topologie des crates

### 2.1. Graphe de dépendances actuel

```
                                     ┌──────────────────┐
                                     │   axle_common    │
                                     │  Span, NodeId,   │
                                     │  abi, stdlib def │
                                     └─────┬────────────┘
                                           │
         ┌───────────────────────┬─────────┼─────────┬────────────────┐
         │                       │         │         │                │
         ▼                       ▼         ▼         ▼                ▼
  ┌──────────────┐      ┌──────────────┐   │   ┌──────────────┐   ┌──────────────┐
  │  axle_lexer  │◄─────│   axle_ast   │   │   │ axle_runtime │   │ axle_stdlib  │
  │   tokens     │  ??  │ AST + visit  │   │   │   FFI impl   │   │ .axle files  │
  └──────────────┘      └──────────────┘   │   └──────────────┘   └──────────────┘
         ▲                       ▲          │
         │                       │          │
         └─────────┬─────────────┘          │
                   │                        │
                   ▼                        │
           ┌──────────────┐                 │
           │ axle_parser  │                 │
           │ tokens → AST │                 │
           └──────┬───────┘                 │
                  │                         │
                  │ (dev-dep) ┌─────────────┘
                  │           │
                  ▼           ▼
           ┌──────────────────────┐
           │     axle_sema        │◄── dépend de axle_parser + axle_lexer (!)
           │  4-6 passes          │    parce que stdlib_loader tokenize/parse
           │  + TypedProgram      │
           │  + pass5_ownership   │◄── analyse mémoire #1 (sans CFG)
           └──────┬───────────────┘
                  │
                  ├────────────────────────┐
                  ▼                        ▼
           ┌──────────────┐         ┌──────────────┐
           │ axle_codegen │         │ axle_safety  │
           │ AST → LLVM   │         │ 7 passes CFG │◄── analyse mémoire #2
           │              │         │              │    (AVEC CFG, elle)
           └──────┬───────┘         └──────┬───────┘
                  │                        │
                  └─────────┬──────────────┘
                            │
                            ▼
                     ┌──────────────┐
                     │  axle_cli    │
                     │   pipeline   │◄── oriente sema PUIS safety
                     │   5 passes   │    (non coordonnées)
                     └──────────────┘
```

### 2.2. Dépendances problématiques

#### D1 — `axle_ast → axle_lexer`

```toml
# crates/axle_ast/Cargo.toml
[dependencies]
axle_common = { path = "../axle_common" }
axle_lexer = { path = "../axle_lexer" }
```

**Pourquoi c'est un problème** : un AST est, par définition, **indépendant**
des tokens qui l'ont produit. C'est le résultat de la traduction lexer+parser.
Un AST doit pouvoir être construit à la main (tests unitaires, outils de
transformation, macros), sans jamais importer de lexer.

En cherchant : `axle_ast/src/lib.rs` re-exporte `axle_lexer::tokenize` :

```rust
pub use axle_lexer::{tokenize, LexerError};
```

C'est purement une **facilité pour les callers**, qui devrait vivre dans
`axle_cli` ou dans un crate `axle_frontend` dédié. Pollue la structure.

#### D2 — `axle_sema → axle_parser + axle_lexer`

```toml
# crates/axle_sema/Cargo.toml
axle_parser = { path = "../axle_parser" }  # for stdlib module loading
axle_lexer = { path = "../axle_lexer" }    # for stdlib module loading
```

Le commentaire dit la vérité : le sema **re-tokenize et re-parse** les fichiers
`.axle` du stdlib. Extrait de `stdlib_loader.rs:50-70` :

```rust
pub fn load_module(&mut self, source: &str) -> Result<&Program, StdlibLoadError> {
    // ...
    let source_code = std::fs::read_to_string(&path)...;
    let tokens = axle_lexer::tokenize(&source_code)...;
    let program = axle_parser::parse(tokens)...;
    self.cache.insert(source.to_string(), program);
    Ok(&self.cache[source])
}
```

**Pourquoi c'est un problème** :

1. **Violation de séparation des préoccupations** : sema ne devrait connaître
   que l'AST, pas les bytes ni les tokens.
2. **Cache non invalidé** : si la stdlib change pendant une longue session IDE,
   le cache est périmé.
3. **I/O bloquante dans l'analyseur** : impossible d'utiliser sema dans un
   contexte asynchrone ou parallèle propre.
4. **Lecture de fichier dépendante du CWD** : `PathBuf::from("crates/axle_stdlib/src")`
   comme fallback — fragile, assume un CWD donné.
5. **Couplage avec le layout du repo** : la stdlib doit vivre à `crates/axle_stdlib/src/`
   ou l'env var doit être correctement fixée.

**Solution cible** : un crate `axle_frontend` qui orchestre
lex+parse+resolve-imports, alimente un `ModuleGraph`, puis passe ce graphe
déjà résolu à sema. Sema n'a plus besoin de lexer/parser.

#### D3 — `axle_codegen → axle_sema`

Documenté dans le premier rapport (§S1.8). Rappel :

```toml
[dependencies]
axle_sema = { path = "../axle_sema" }
```

Codegen importe `axle_sema::ir::{CallGraph, FieldResolution, OwnershipMap}`.
Ces types devraient vivre dans un crate partagé (`axle_hir`) dont dépendent
*les deux*. Couplage en amont au lieu d'un contrat côte à côte.

#### D4 — `axle_safety → axle_sema`

```toml
# crates/axle_safety/Cargo.toml
axle_sema = { path = "../axle_sema" }
```

Safety consume `TypedProgram`, comme codegen. Normal en soi, mais si Safety et
Sema devraient fusionner (§2.3), cette dépendance disparaît.

### 2.3. Cohabitation de deux analyses mémoire

**C'est le problème architectural #1 du projet.**

Deux crates font de l'analyse mémoire avec des philosophies opposées :

| Aspect                          | `axle_sema/pass5_ownership/`        | `axle_safety/analysis/`                 |
|---------------------------------|-------------------------------------|-----------------------------------------|
| **Approche**                    | Walkers hand-roll sur AST           | CFG formel (`axle_safety/src/cfg.rs`)   |
| **Analyses**                    | move_analysis, borrow_check, storage_strategy | auto_defer, escape, use_after_free, double_free, null_safety, bounds_checking, data_race |
| **Granularité**                 | Identifier counting                 | Data-flow sur basic blocks              |
| **Précision**                   | Conservative, over-approximative    | Précise, CFG-based                      |
| **État actuel**                 | MVP : "tout Heap"                   | Implémentations partielles, 7 passes    |
| **Input**                       | `&mut Program` (mute l'AST)         | `&TypedProgram` (read-only)             |
| **Output**                      | `OwnershipMap`                      | `Vec<SafetyError>`                      |
| **Utilisation par codegen**     | ✅ via `load_typed_program`         | ❌ aucune                               |

**Pipeline actuel** (`axle_cli/src/pipeline.rs:27-63`) :

```rust
fn run_analysis_pipeline(source, path) {
    tokens    = tokenize(...);
    program   = parse(tokens);
    typed     = axle_sema::analyze(&program);     // ← pass5_ownership ici
    safety    = SafetyAnalyzer::new();
    safety.analyze(&typed);                        // ← 7 passes CFG ici
    // rien n'est fusionné, rien ne remonte en codegen
}
```

Autrement dit : **safety est exécutée mais ses résultats ne sont utilisés par
personne**. Elle émet des erreurs si elle en trouve, mais :

- Elle n'alimente pas la décision d'allocation de codegen.
- Elle ne corrige pas les faux positifs du `move_analysis` de sema.
- Ses `DeferInstruction`s (cf. `auto_defer.rs:25`) sont commentées
  `TODO(05-SAFETY.md): Will be used when codegen integrates defers into AST`.

**La conséquence pratique** :

1. Sema décide "tout Heap" → codegen émet `malloc`.
2. Safety détecte qu'une variable n'escape pas → émet un `DeferInstruction`.
3. Mais codegen n'a jamais vu cette instruction. La variable reste mallocée
   sans free.

**La solution cible** — fusion :

```
axle_memory/   (nouveau crate, ou module dédié dans axle_sema)
├── cfg/                         ← déplacer depuis axle_safety/src/cfg.rs
├── dataflow/                    ← liveness, reaching defs, dominance
├── escape/                      ← déplacer axle_safety/analysis/escape.rs
├── ownership/                   ← déplacer axle_sema/pass5_ownership/
├── storage/                     ← storage_strategy, cible Stack/Arena/Heap
├── borrow/                      ← borrow_check (version CFG-based)
├── move_check/                  ← version CFG-based
├── auto_defer/                  ← déplacer axle_safety/analysis/auto_defer.rs
├── use_after_free/              ← déplacer
├── double_free/                 ← déplacer
├── null_safety/                 ← déplacer
├── bounds_checking/             ← déplacer
└── data_race/                   ← déplacer
```

Un seul CFG construit par fonction, utilisé par **toutes** les analyses. Les
décisions d'allocation (auto_defer, storage) alimentent codegen. Les analyses
de sécurité (use-after-free, …) émettent des erreurs sur le même CFG.

### 2.4. Topologie cible

```
                       ┌──────────────────┐
                       │   axle_common    │
                       │ SourceId, Span,  │
                       │ NodeId, ABI      │
                       └────────┬─────────┘
                                │
          ┌─────────────────────┼─────────────────────┐
          │                     │                     │
          ▼                     ▼                     ▼
   ┌──────────────┐      ┌──────────────┐      ┌──────────────┐
   │  axle_ast    │      │ axle_lexer   │      │ axle_runtime │
   │ pure AST     │      │ tokens       │      │ FFI impl     │
   │ NO lexer dep │      └──────┬───────┘      └──────────────┘
   └──────┬───────┘             │
          │                     │
          └─────────┬───────────┘
                    ▼
             ┌──────────────┐
             │ axle_parser  │
             │ tokens → AST │
             └──────┬───────┘
                    │
                    ▼
             ┌──────────────┐
             │axle_frontend │  ← NOUVEAU : orchestre lex+parse+imports
             │ lex+parse+   │
             │ resolve mods │
             └──────┬───────┘
                    ▼
             ┌──────────────┐
             │  axle_hir    │  ← NOUVEAU : IR typé, contrat sema↔codegen
             │ HirProgram   │
             └──────┬───────┘
                    │ ▲
          ┌─────────┼─┼──────────────┐
          │         │ │              │
          ▼         ▼ │              ▼
   ┌──────────────┐   │       ┌──────────────┐
   │  axle_sema   ├───┘       │ axle_memory  │  ← NOUVEAU : fusion safety+pass5
   │ AST → HIR    │           │ CFG + 10     │
   │ typecheck    │◄──────────┤ passes mém.  │
   └──────┬───────┘           └──────┬───────┘
          │                          │
          └─────────┬────────────────┘
                    ▼
             ┌──────────────┐
             │ axle_codegen │
             │  HIR → LLVM  │
             └──────┬───────┘
                    ▼
             ┌──────────────┐
             │  axle_cli    │
             │  pipeline    │
             └──────────────┘
```

**Flèches clés** :

- `axle_ast` **ne dépend plus** de `axle_lexer`.
- `axle_sema` **ne dépend plus** de `axle_parser`/`axle_lexer` : c'est
  `axle_frontend` qui orchestre.
- `axle_codegen` **ne dépend plus** de `axle_sema` : il dépend de `axle_hir`
  (contrat partagé).
- `axle_safety` **disparaît** : fusionné avec `pass5_ownership` dans
  `axle_memory`.
- `axle_memory` expose un pipeline CFG → data-flow → 10 analyses.

Gain : graphe strictement DAG conforme à l'intention, zéro cycle conceptuel,
chaque crate a **une seule responsabilité**.

---

## 3. Hiérarchie des modules — incohérences

### 3.1. Poches de bonne organisation

Pour être honnête, le projet contient **des exemples de bonne structure** qu'il
faudrait répliquer partout. Deux en particulier :

#### `axle_sema/src/analyzer/pass2_resolution/`

```
pass2_resolution/
├── mod.rs                           (32 lignes — pur dispatch)
├── expr_array_init.rs
├── expr_assignment.rs
├── expr_binary_arith.rs
├── expr_binary_bitwise.rs
├── expr_binary_cmp.rs
├── expr_binary_logic.rs
├── expr_binary_range.rs
├── expr_call.rs
├── expr_field_access.rs
├── expr_identifier.rs
├── expr_index_access.rs
├── expr_literals.rs
├── expr_malloc.rs
├── expr_match.rs
├── expr_method_call.rs
├── expr_new.rs
├── expr_string_concat.rs
├── expr_ternary.rs
└── expr_unary.rs
```

**19 fichiers thématiques**, un par `ExpressionKind` ou groupe cohérent.
`mod.rs` est un simple index. C'est **exactement** la structure recommandée.
Lecture : ~ 50-150 lignes par fichier, chaque sujet est isolable, testable,
lisible.

#### `axle_parser/src/declarations/`

```
declarations/
├── mod.rs
├── annotations.rs
├── functions.rs
├── imports.rs
└── structs.rs
```

Moins granulaire mais bon : un dossier par catégorie de déclaration. Contraste
frappant avec `statements/` et `expressions.rs`.

### 3.2. Refonte parallèle inachevée dans `axle_codegen`

```
axle_codegen/src/
├── codegen.rs
├── error.rs
├── lib.rs
├── scope.rs
├── target.rs
├── types.rs
├── emit/           ← REFONTE (récent, ne contient que binary emission)
│   ├── README.md
│   └── mod.rs
├── ir/             ← ANCIEN (refonte attendue vers emit/)
│   ├── README.md
│   ├── arrays.rs
│   ├── assignment.rs
│   ├── casts.rs
│   ├── closures.rs
│   ├── concurrency.rs
│   ├── control_flow.rs
│   ├── destructuring.rs
│   ├── error_messages.rs
│   ├── exceptions.rs
│   ├── expressions.rs
│   ├── functions.rs
│   ├── labels.rs
│   ├── loops.rs
│   ├── memory.rs
│   ├── mod.rs
│   ├── operators.rs
│   ├── output.rs
│   ├── patterns.rs
│   ├── statements.rs
│   ├── strings.rs
│   ├── structs.rs       ← "GOD MODULE" (son propre README le dit)
│   └── variables.rs
└── runtime/
    └── ...
```

**Nommage trompeur** : `emit/` et `ir/` suggèrent deux pipelines. En réalité :

- `emit/mod.rs` : convertit LLVM Module → binaire (étape **finale**).
- `ir/*.rs` : toute la génération d'IR LLVM (étape **principale**).

Les noms devraient être inversés ou clarifiés :

```
axle_codegen/src/
├── llvm_emit/                 ← nouveau: génération d'IR LLVM (actuel ir/)
└── binary_emit/               ← nouveau: IR → binaire (actuel emit/)
```

Ou mieux, suivre la structure du premier rapport §3.4 :

```
axle_codegen/src/
├── pipeline/                  ← passes p1-p4
├── emit/
│   ├── stmt/                  ← 1 fichier par StatementKind
│   └── expr/                  ← 1 fichier par HirExprKind
├── classes/
├── runtime/
└── binary/                    ← IR → binaire
```

### 3.3. Structure asymétrique du parser

```
axle_parser/src/
├── declarations/              ← 5 fichiers thématiques ✅
│   ├── annotations.rs
│   ├── functions.rs
│   ├── imports.rs
│   ├── mod.rs
│   └── structs.rs
├── statements/                ← 1 seul fichier ❌
│   └── mod.rs                 (1000 lignes, 42 fonctions)
├── expressions.rs             ← monolithe ❌ (893 lignes, 40 fonctions)
├── patterns.rs
├── types.rs
├── operator.rs
├── error.rs
├── messages.rs
├── parser.rs
└── lib.rs
```

**Pourquoi cette asymétrie est un problème** :

- Le développeur qui cherche "comment parse-t-on un `if` ?" regarde
  `statements/` → voit un dossier → ouvre → trouve un seul `mod.rs` de
  1000 lignes. Déception. Contraste avec `declarations/` où on trouve
  `functions.rs`, `imports.rs`, etc.
- **L'inverse** existe aussi : `expressions.rs` est un fichier plat.
  Pour parser un `match`, il faut chercher dans un monolithe.
- Les tests sont dedans aussi : `statements/mod.rs` a **23 fonctions `test_*`**.
  Tests et logique mélangés.

**Structure cible** :

```
axle_parser/src/
├── declarations/
│   ├── mod.rs                 (dispatcher)
│   ├── annotations.rs
│   ├── classes.rs             ← NOUVEAU : extraire de structs.rs
│   ├── enums.rs               ← NOUVEAU
│   ├── functions.rs
│   ├── imports.rs
│   ├── interfaces.rs          ← NOUVEAU
│   ├── structs.rs
│   ├── type_aliases.rs        ← NOUVEAU
│   └── variables.rs           ← NOUVEAU (globals)
│
├── statements/
│   ├── mod.rs                 (dispatcher 30 lignes)
│   ├── block.rs
│   ├── break_continue.rs
│   ├── defer.rs
│   ├── for_loops.rs           ← for, for-of, for-in groupés
│   ├── free.rs
│   ├── if_stmt.rs
│   ├── match_stmt.rs
│   ├── return_stmt.rs
│   ├── super_call.rs
│   ├── switch.rs
│   ├── synchronized.rs
│   ├── throw_try.rs           ← throw + try-catch + try-resources
│   ├── unset.rs
│   ├── variable_decl.rs
│   └── while_do_while.rs
│
└── expressions/               ← NOUVEAU dossier
    ├── mod.rs                 (dispatcher)
    ├── binary.rs              ← parse_infix_binary, parse_infix_assignment
    ├── call_args.rs
    ├── cast.rs                ← parse_infix_cast, parse_infix_type_check
    ├── identifier.rs
    ├── interpolation.rs
    ├── lambda.rs              ← try_parse_lambda_{single,multi}
    ├── literal.rs             ← array, paren, tuple
    ├── new_malloc.rs
    ├── postfix.rs             ← parse_postfix, parse_postfix_dot
    ├── pratt.rs               ← parse_expression_bp (Pratt parser core)
    ├── prefix.rs              ← parse_prefix
    ├── struct_init.rs
    ├── ternary.rs
    └── unary.rs
```

### 3.4. Module "legacy" cohabitant avec son remplaçant

Le fichier `crates/axle_sema/src/type_inference/mod.rs` :

```rust
//! Legacy `type_inference/` — now thin re-exports into the thematic
//! modules under `analyzer/pass2_resolution/`. This module will be removed
//! entirely in Phase F of the rearchitecture plan.

pub mod binary_ops;
pub mod string_ops;

pub use crate::analyzer::pass2_resolution::expr_field_access::infer_field_type;
pub use binary_ops::check_binary_op;
pub use string_ops::check_add_op;
```

Problème :

- Le module **est déclaré public** dans `lib.rs` : `pub mod type_inference;`
- Il **est exporté** : `pub use types::TypeChecker;` (dans lib.rs)
- `binary_ops.rs` contient une implémentation **complète** (150 lignes) de
  `check_binary_op`, `check_numeric_arithmetic_op`, `check_bitwise_op`, etc.
  Cette implémentation **duplique** ce qui est dans `pass2_resolution/expr_binary_*`.

Résultat : **deux implémentations de la même logique** pour les opérateurs
binaires, coexistent dans le même crate. Les bugs introduits dans l'une ne se
propagent pas à l'autre. Les dev qui cherchent "où est-ce que `+` est traité"
trouvent l'une ou l'autre selon leur chemin de recherche.

**Action** :

1. Supprimer `axle_sema/src/type_inference/` **entièrement**.
2. Migrer tous ses appelants vers `analyzer::pass2_resolution::*`.
3. Purger les re-exports dans `lib.rs`.

Durée estimée : 2 heures. Risque : nul (le module est par son propre aveu
redondant).

### 3.5. Dossier `analyzer/` plat mélangeant passes et helpers

```
axle_sema/src/analyzer/
├── README.md
├── builtins.rs                ← helper (registration des builtins)
├── context.rs                 ← helper (Ctx stacks)
├── declarations.rs            ← Pass 1
├── exception_check.rs         ← Pass 4 (stub)
├── imports.rs                 ← helper?
├── iter_element.rs            ← helper (iterator element type)
├── pass2_resolution/          ← Pass 2 (dossier thématique) ✅
├── pass5_ownership/           ← Pass 5 (dossier) ✅
├── pass6_invariants.rs        ← Pass 6
├── synthesize_class_members.rs← helper (synth ctor)
├── type_check.rs              ← Pass 2 (principal)
├── type_infer.rs              ← Pass 3 (dispatch)
└── type_walk.rs               ← Pass 3 (walker)
```

**Au même niveau** : des **passes** (`declarations`, `type_check`, `type_walk`,
`exception_check`, `pass6_invariants`, `pass2_resolution/`, `pass5_ownership/`)
et des **helpers** (`builtins`, `context`, `iter_element`,
`synthesize_class_members`). Aucune hiérarchie entre les deux.

Pire : **les passes ne sont pas numérotées uniformément**. On a :

- `declarations.rs` = Pass 1 (pas de préfixe)
- `type_check.rs` = Pass 2 (pas de préfixe)
- `pass2_resolution/` = aussi Pass 2 (préfixe `pass2_`)
- `type_walk.rs` + `type_infer.rs` = Pass 3 (pas de préfixe)
- `exception_check.rs` = Pass 4 (pas de préfixe)
- `pass5_ownership/` = Pass 5 (préfixe `pass5_`)
- `pass6_invariants.rs` = Pass 6 (préfixe `pass6_`)

Les préfixes `pass2_`, `pass5_`, `pass6_` ont été introduits **récemment** pour
les nouveaux modules, mais les anciens n'ont pas été renommés.

**Structure cible** :

```
axle_sema/src/analyzer/
├── mod.rs                     (entry : analyze())
├── shared/                    ← helpers partagés entre passes
│   ├── builtins.rs
│   ├── context.rs             (Ctx stacks)
│   ├── iter_element.rs
│   └── synthesize.rs          (ex-synthesize_class_members)
│
├── pass1_declare/             ← Pass 1 — collect declarations
│   ├── mod.rs
│   ├── functions.rs
│   ├── structs.rs
│   ├── classes.rs
│   ├── interfaces.rs
│   ├── enums.rs
│   ├── aliases.rs
│   ├── imports.rs
│   └── globals.rs
│
├── pass2_typecheck/           ← Pass 2 — typecheck + resolve (unifié avec Pass 3 actuel)
│   ├── mod.rs                 (dispatcher)
│   ├── function.rs
│   ├── stmt/                  (1 fichier / StatementKind)
│   └── expr/                  (1 fichier / ExpressionKind — ex-pass2_resolution/)
│
├── pass3_exceptions/          ← Pass 4 actuel, renommé et implémenté
│   ├── mod.rs
│   ├── throw_flow.rs
│   ├── catch_coverage.rs
│   └── propagation.rs
│
└── pass4_memory/              ← Pass 5 + Pass 6 actuels, fusionnés avec axle_safety
    ├── mod.rs
    ├── cfg/
    ├── dataflow/
    ├── escape/
    ├── ownership/
    ├── storage/
    ├── borrow/
    ├── move_check/
    ├── auto_defer/
    ├── use_after_free/
    ├── double_free/
    ├── null_safety/
    ├── bounds_checking/
    └── data_race/
```

Chaque passe a son dossier numéroté. Les helpers sont dans `shared/`. Plus
d'ambiguïté.

---

*Fin de la partie §2-§3.*

## 4. Fonctions au mauvais endroit

Des fonctions qui font le bon travail mais dans le mauvais module. Les
déplacer sans changer leur logique améliorerait drastiquement la lisibilité.

### 4.1. Primitives de basic-block coincées dans `loops.rs`

Dans `crates/axle_codegen/src/ir/loops.rs` :

```rust
fn setup_array_loop_blocks(
    &mut self,
    counter_name: &str, array_size: u64,
    cond_label: &str, body_label: &str,
    update_label: &str, exit_label: &str,
    scope_define_counter: bool,
) -> Result<(PointerValue, BasicValueEnum, BasicBlock, BasicBlock, BasicBlock), CodegenError>
```

**Ce que ça fait** : crée 4 basic blocks, initialise un counter alloca,
branch vers le cond block, position le builder. C'est une **primitive
générique de construction de boucles**, pas spécifique à `for-of`/`for-in`.

**Même module, `emit_counted_loop_update`** :

```rust
pub(crate) fn emit_counted_loop_update(
    &mut self,
    index_alloca: PointerValue, cond_bb: BasicBlock,
    update_bb: BasicBlock, exit_bb: BasicBlock,
) -> Result<(), CodegenError>
```

Incrémente le counter, branche vers cond, positionne au exit. Idem : primitive.

**Problème** : ces deux helpers sont invisibles à qui chercherait "comment
construire une boucle LLVM". Ils vivent dans `loops.rs` alors qu'ils
devraient vivre dans un module `block_builder/` ou `llvm_helpers/`.

**Action** — extraire dans un nouveau module :

```
axle_codegen/src/helpers/
├── mod.rs
├── block_builder.rs           ← primitives de basic-block
│   │   - append_basic_block_named
│   │   - setup_counted_loop_blocks     (renommé)
│   │   - emit_counter_increment
│   │   - emit_conditional_branch_to_exit
│   │   - ensure_block_terminated
├── alloca_helpers.rs          ← primitives d'alloca (entry-block hoisting)
└── call_helpers.rs            ← primitives d'appel (null-check, void handling)
```

### 4.2. `TypeMapper` : god object à éclater

Le fichier `crates/axle_codegen/src/types.rs` (520 lignes) définit un seul
struct `TypeMapper<'ctx>` avec **20 méthodes** couvrant **9 responsabilités
distinctes** :

```rust
pub struct TypeMapper<'ctx> {
    context: &'ctx Context,
    named_types: HashMap<String, StructType<'ctx>>,
    struct_fields: HashMap<String, Vec<(String, AxleType)>>,
    struct_sizes: HashMap<String, u64>,
    class_parents: HashMap<String, String>,
    class_names: HashSet<String>,
}
```

M�thodes et leurs responsabilités :

| Méthode                              | Responsabilité                   |
|--------------------------------------|----------------------------------|
| `new`                                | Construction                     |
| `register_struct`, `get_struct`      | (1) Enregistrement struct/class  |
| `register_struct_fields`             | (1) idem                         |
| `register_class_fields`              | (1) idem                         |
| `get_field_index`, `resolve_owner_and_index` | (2) Lookup d'index de champ |
| `get_field_type_by_name`             | (3) Lookup de type de champ      |
| `register_class_parent`, `get_class_parent` | (4) Héritage                  |
| `mark_as_class`, `is_class`          | (5) Marquage class vs struct     |
| `map_type`                           | (6) AxleType → LLVM type         |
| `is_integer_type`, `is_float_type`, `is_pointer_type` | (7) Prédicats     |
| `size_of_type`                       | (8) Calcul de taille             |
| `default_value`                      | (9) Valeur par défaut            |
| `function_type`                      | (6) idem (fn type)               |
| `string_struct_type`                 | (6) idem (String type)           |
| `extract_named_type_name`            | utility                          |

**Structure cible** : éclater en 4-5 modules spécialisés :

```
axle_codegen/src/types/
├── mod.rs                     (point d'entrée, expose TypeCtx)
├── type_registry.rs           ← enregistrement + lookup structs/classes
│   pub struct TypeRegistry<'ctx> {
│       named_types: HashMap<String, StructType<'ctx>>,
│       class_names: HashSet<String>,
│       class_parents: HashMap<String, String>,
│   }
│   impl TypeRegistry { fn register_struct, fn get_struct, fn is_class,
│                       fn register_class_parent, fn get_class_parent, ... }
│
├── field_layout.rs            ← tout ce qui concerne les champs
│   pub struct FieldLayout {
│       struct_fields: HashMap<String, Vec<(String, AxleType)>>,
│   }
│   impl FieldLayout { fn register_struct_fields, fn register_class_fields,
│                      fn get_field_index, fn get_field_type_by_name,
│                      fn resolve_owner_and_index, ... }
│
├── size_calculator.rs         ← calcul de tailles (pour malloc)
│   pub struct SizeCalculator { cache: HashMap<String, u64> }
│   impl SizeCalculator { fn size_of_type, fn size_of_struct, ... }
│
├── type_mapper.rs             ← AxleType → LLVM (fonctions pures)
│   pub fn map_type(registry: &TypeRegistry, ty: &AxleType) -> BasicTypeEnum
│   pub fn map_primitive, map_composite, map_named, ...
│
├── type_predicates.rs         ← is_integer, is_float, is_pointer, is_numeric…
│   pub fn is_integer_type(ty: &AxleType) -> bool   (pas besoin de self !)
│   pub fn is_float_type(ty: &AxleType) -> bool
│   pub fn is_pointer_type(ty: &AxleType) -> bool
│
└── default_values.rs          ← valeurs par défaut par type
    pub fn default_value<'ctx>(ctx: &'ctx Context, ty: &AxleType, ...)
```

Observation cruciale : **les prédicats n'ont pas besoin du `Context` LLVM**.
Pourquoi `is_integer_type` est une méthode de `TypeMapper` qui tient un
`&'ctx Context` ? C'est purement une fonction sur `AxleType`. La rendre libre
fait disparaître une dépendance inutile.

### 4.3. `structs.rs` : huit responsabilités en un seul module

Le `ir/structs.rs` (602 lignes) se proclame lui-même **GOD MODULE** dans son
propre README :

> `structs.rs` (713 lines) — struct/class type declaration, initialization,
> field access, method call, super call, destructuring **[GOD MODULE]**

Responsabilités :

| Méthode                    | Devrait vivre dans                                      |
|----------------------------|---------------------------------------------------------|
| `mangle_type_name`         | `helpers/name_mangling.rs`                              |
| `declare_struct_type`      | `pipeline/p1_declare_types.rs::declare_struct`          |
| `declare_class_type`       | `pipeline/p1_declare_types.rs::declare_class`           |
| `codegen_struct_init`      | `emit/expr/struct_init.rs`                              |
| `codegen_field_access`     | `emit/expr/field_access.rs`                             |
| `codegen_method_call`      | `emit/expr/method_call.rs`                              |
| `codegen_new`              | `emit/expr/heap_alloc.rs` (ou `new_expr.rs`)            |
| `resolve_inherited_method` | `helpers/inheritance.rs`                                |
| `find_field_index`         | `types/field_layout.rs::find_index` (déjà dans TypeMapper!) |
| `get_field_type`           | `types/field_layout.rs::field_type` (déjà!)             |
| `codegen_super_call`       | `emit/stmt/super_call.rs`                               |

Notez que `find_field_index` et `get_field_type` sont des **wrappers d'une
ligne** autour de `TypeMapper::get_field_index` et `get_field_type_by_name`.
Pure duplication. À supprimer.

### 4.4. `stdlib_loader` dans sema fait du parsing

Déjà discuté §2.2 D2. La méthode `load_module` fait :

```rust
let tokens = axle_lexer::tokenize(&source_code)...;
let program = axle_parser::parse(tokens)...;
```

**Bon emplacement cible** : `axle_frontend/src/module_graph.rs` ou
`axle_frontend/src/stdlib_loader.rs`. Le sema recevra un `ModuleGraph` déjà
résolu.

### 4.5. `synthesize_class_members` : logique de codegen dans sema

`crates/axle_sema/src/analyzer/synthesize_class_members.rs` synthétise des
`FunctionDecl` à partir d'une `ClassDecl` :

```rust
fn synth_constructors_for_class(class: &ClassDecl, class_span: Span) -> Vec<Declaration> {
    for member in &class.members {
        if let ClassMember::Constructor(ctor) = member {
            let name = format!("{}{}", class.name, CONSTRUCTOR_SUFFIX);
            // ...construit un FunctionDecl...
        }
    }
}
```

**Pourquoi c'est au mauvais endroit** :

1. Cette logique n'est pas du *type-checking*. C'est une **transformation
   AST → AST**, indépendante des types.
2. Elle **réplique** ce que devrait faire la construction de HIR (§1er rapport).
3. Le nom `synthesize` suggère une action active, mais elle est appelée
   pendant une passe "collect declarations" — un nom qui ne décrit pas cette
   action.
4. Elle mute `program.declarations` — c'est de la transformation de
   programme, pas de l'analyse sémantique.

**Bon emplacement cible** : `axle_hir/src/builders/class_members.rs`, appelée
lors de la construction du HIR. Les bodies des ctors/méthodes sont alors
normalement type-checkés par Pass 2 comme toute autre fonction — pas un cas
spécial.

### 4.6. Quatre points d'entrée redondants dans `axle_codegen/lib.rs`

```rust
pub fn compile_program(program: &Program, module_name: &str) -> Result<String, Vec<CodegenError>>
pub fn compile_typed_program(typed: &TypedProgram, module_name: &str) -> Result<String, Vec<CodegenError>>
pub fn compile_and_emit(program: &Program, module_name: &str, output: &Path) -> Result<(), Vec<CodegenError>>
pub fn compile_typed_program_to_binary(typed: &TypedProgram, module_name: &str, output: &Path) -> Result<(), Vec<CodegenError>>
```

Quatre fonctions = matrice 2×2 (AST vs TypedProgram, IR string vs binary).

**Problèmes** :

1. Le nom `compile_program` suggère "c'est la façon de compiler un programme".
   Un user novice l'appelle, obtient un résultat **sous-optimal** (pas de
   `field_resolution`, pas de `call_graph`). Il ignorera qu'il doit utiliser
   `compile_typed_program`.
2. Le commentaire dit "legacy entry point" sur le premier, mais il n'est pas
   `#[deprecated]`.
3. Aucune de ces fonctions n'accepte d'options (optim level, target override,
   verify skip). Si demain on veut ajouter `-O2`, il faut ajouter des
   surcharges ou des suffixes `_with_opts`.

**Solution cible** : un **builder** :

```rust
pub struct Compiler {
    module_name: String,
    target: TargetSpec,
    opt_level: OptLevel,
    verify: bool,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self { ... }

    pub fn with_target(mut self, target: TargetSpec) -> Self { ... }
    pub fn with_opt_level(mut self, lvl: OptLevel) -> Self { ... }
    pub fn with_verify(mut self, v: bool) -> Self { ... }

    /// Compile un HIR vers LLVM IR (string).
    pub fn compile_to_ir(&self, hir: &HirProgram) -> Result<String, Vec<CodegenError>> { ... }

    /// Compile un HIR directement vers un binaire.
    pub fn compile_to_binary(&self, hir: &HirProgram, output: &Path) -> Result<(), Vec<CodegenError>> { ... }
}
```

Usage :

```rust
let ir = Compiler::new("main").compile_to_ir(&hir)?;
// ou
Compiler::new("main")
    .with_opt_level(OptLevel::Default)
    .with_target(TargetSpec::linux_x64())
    .compile_to_binary(&hir, "./main")?;
```

Un seul type, clair, extensible. Zéro wrapping, zéro "legacy".

---

## 5. Gros blocs en vrac dans les match

Ce sont les cas les plus pénibles à lire et à maintenir : un match censé être
du **dispatch** contient en fait de la **logique métier inline** dans
certaines branches. Il faut extraire chaque branche dans sa propre fonction
nommée sémantiquement.

### 5.1. `type_walk.rs::infer_statement_types` — branche Declaration

`crates/axle_sema/src/analyzer/type_walk.rs:347-481` :

```rust
StatementKind::Declaration(decl) => {
    // Handle nested declarations (functions, structs, etc. in function bodies)
    match &mut decl.kind {
        axle_ast::DeclarationKind::Function(func) => {
            // Register nested function in current scope
            let throws = func.throws.iter()
                .filter_map(|t| match t {
                    axle_ast::AxleType::Named { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            let symbol = crate::Symbol {
                name: func.name.clone(),
                kind: crate::SymbolKind::Function { ... },
                symbol_type: axle_ast::AxleType::Function { ... },
                span: stmt_span,
                mutability: axle_ast::Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };

            if let Err(e) = self.symbol_table.define(symbol) {
                self.errors.extend(e);
            }

            // Infer types in the nested function body
            self.symbol_table.enter_function_scope(func.name.clone());

            // Register function parameters in the nested scope
            for param in &func.params {
                let symbol = crate::Symbol { ... };
                if let Err(e) = self.symbol_table.define(symbol) {
                    self.errors.extend(e);
                }
            }
            // ... 100+ more lines ...
        }
        axle_ast::DeclarationKind::Struct(s) => { ... }
        axle_ast::DeclarationKind::Class(c) => { ... }
    }
}
```

**100+ lignes** dans une branche de match. Parfaitement illisible.

**Correction** — une fonction par cas, nommée sémantiquement :

```rust
// dans type_walk.rs
StatementKind::Declaration(decl) => {
    self.infer_nested_declaration_types(decl, stmt_span)
}

// helper dispatcher — fichier séparé nested_declarations.rs
fn infer_nested_declaration_types(
    &mut self,
    decl: &mut Declaration,
    span: Span,
) -> SemanticResult<()> {
    match &mut decl.kind {
        DeclarationKind::Function(func)  => self.infer_nested_function(func, span),
        DeclarationKind::Struct(s)       => self.infer_nested_struct(s, span),
        DeclarationKind::Class(c)        => self.infer_nested_class(c, span),
        DeclarationKind::Interface(i)    => self.infer_nested_interface(i, span),
        DeclarationKind::Enum(e)         => self.infer_nested_enum(e, span),
        DeclarationKind::TypeAlias(ta)   => self.infer_nested_type_alias(ta, span),
        DeclarationKind::Import(_)
        | DeclarationKind::ImplBlock(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::ExportList(_) =>
            Err(vec![SemanticError::illegal_nested_declaration(decl.kind.name(), span)]),
    }
}

fn infer_nested_function(&mut self, func: &mut FunctionDecl, span: Span) -> SemanticResult<()> {
    self.register_nested_function_symbol(func, span)?;
    self.enter_function_scope(func.name.clone());
    self.register_function_params_in_scope(&func.params)?;
    self.infer_block_types(&mut func.body)?;
    self.symbol_table.exit_scope();
    Ok(())
}

fn register_nested_function_symbol(&mut self, func: &FunctionDecl, span: Span)
    -> SemanticResult<()>
{
    let throws = extract_throws_names(&func.throws);
    let symbol = Symbol {
        name: func.name.clone(),
        kind: SymbolKind::Function {
            params: func.params.iter().map(|p| p.param_type.clone()).collect(),
            return_type: Box::new(func.return_type.clone()),
            throws,
            is_variadic: false,
        },
        symbol_type: make_function_type(func),
        span,
        mutability: Mutability::Const,
        is_shared: false,
        is_initialized: true,
    };
    self.symbol_table.define(symbol)
}

fn register_function_params_in_scope(&mut self, params: &[Parameter]) -> SemanticResult<()> {
    for param in params {
        let symbol = Symbol::for_parameter(param);
        self.symbol_table.define(symbol)?;
    }
    Ok(())
}

fn extract_throws_names(throws: &[AxleType]) -> Vec<String> {
    throws
        .iter()
        .filter_map(|t| match t {
            AxleType::Named { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}
```

**Résultat** :

- Chaque fonction < 15 lignes.
- Noms sémantiques (`register_nested_function_symbol`,
  `register_function_params_in_scope`).
- Testables en isolation.
- Le match original devient un pur dispatch de 12 lignes.

### 5.2. `type_check.rs::check_statement` — branches inline

`crates/axle_sema/src/analyzer/type_check.rs:128-274` :

```rust
StatementKind::If {
    condition, then_block, else_block, else_if,
} => {
    self.check_expression(condition)?;
    let cond_type = ...;
    if !matches!(cond_type, AxleType::Boolean | AxleType::Inferred) {
        self.errors.push(SemanticError::type_mismatch(
            format!("If condition must be boolean, got {:?}", cond_type),
            condition.span,
        ));
    }
    self.check_block(then_block)?;
    if let Some(else_blk) = else_block { self.check_block(else_blk)?; }
    if let Some(else_if_stmt) = else_if { self.check_statement(else_if_stmt)?; }
    Ok(())
}
```

M�me pattern pour While, DoWhile, For, ForOf, ForIn, Switch. Chaque branche
contient 10-40 lignes de logique.

**Correction** — même principe : un fichier par `StatementKind` :

```
pass2_typecheck/stmt/
├── mod.rs                     (dispatcher)
├── if_stmt.rs
├── while_stmt.rs
├── do_while_stmt.rs
├── for_stmt.rs
├── for_of_stmt.rs
├── for_in_stmt.rs
├── switch_stmt.rs
└── ...
```

Chaque fichier :

```rust
// pass2_typecheck/stmt/if_stmt.rs
pub fn check_if_statement(
    ctx: &mut Analyzer,
    condition: &mut Expression,
    then_block: &mut Block,
    else_block: &mut Option<Block>,
    else_if: &mut Option<Box<Statement>>,
) -> SemanticResult<()> {
    check_boolean_condition(ctx, condition)?;
    ctx.check_block(then_block)?;
    if let Some(else_blk) = else_block { ctx.check_block(else_blk)?; }
    if let Some(else_if_stmt) = else_if { ctx.check_statement(else_if_stmt)?; }
    Ok(())
}

fn check_boolean_condition(ctx: &mut Analyzer, condition: &mut Expression) -> SemanticResult<()> {
    let cond_type = ctx.check_expression(condition)?;
    if !is_boolean_or_inferred(&cond_type) {
        ctx.errors.push(SemanticError::non_boolean_condition(cond_type, condition.span));
    }
    Ok(())
}
```

Cette fonction `check_boolean_condition` est **réutilisée** pour `if`, `while`,
`do-while`, `ternary`. Au lieu de 4 copies de la même vérif.

### 5.3. `map_type` — 117 lignes de match

`crates/axle_codegen/src/types.rs:158-275` :

```rust
pub(crate) fn map_type(&self, ty: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
    match ty {
        AxleType::I8 => Ok(self.context.i8_type().into()),
        AxleType::I16 => Ok(self.context.i16_type().into()),
        // ...20+ branches...
        AxleType::Array { element_type, size: Some(n) } => {
            let elem = self.map_type(element_type)?;
            Ok(elem.array_type(*n as u32).into())
        }
        AxleType::Array { element_type: _, size: None } => {
            // TODO(dynamic-arrays): 10 lines of TODO explanation
            Ok(self.context.ptr_type(Default::default()).into())
        }
        AxleType::Nullable(inner) => {
            if matches!(inner.as_ref(), AxleType::Pointer(_)) {
                Ok(self.context.ptr_type(Default::default()).into())
            } else {
                let inner_llvm = self.map_type(inner)?;
                Ok(self.context.struct_type(&[
                    self.context.bool_type().into(),
                    inner_llvm
                ], false).into())
            }
        }
        AxleType::Range(inner) => {
            let elem = self.map_type(inner)?;
            Ok(self.context.struct_type(&[elem, elem], false).into())
        }
        AxleType::Tuple(_) => Err(CodegenError::TypeMappingError {
            message: "TODO(tuple-types): Tuple types not yet implemented. \
                     Implementation plan: (1) Define StructType for each unique tuple layout,...",
            // 6 lines of error message as inline string
        }),
        // ... more variants ...
    }
}
```

**Correction** — extraire chaque branche non-triviale :

```rust
pub(crate) fn map_type(&self, ty: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
    match ty {
        // Primitifs : 1 ligne chacun, OK
        AxleType::I8      => Ok(self.context.i8_type().into()),
        AxleType::I16     => Ok(self.context.i16_type().into()),
        AxleType::I32     => Ok(self.context.i32_type().into()),
        AxleType::I64     => Ok(self.context.i64_type().into()),
        AxleType::F32     => Ok(self.context.f32_type().into()),
        AxleType::F64     => Ok(self.context.f64_type().into()),
        AxleType::Boolean => Ok(self.context.bool_type().into()),
        AxleType::Char    => Ok(self.context.i32_type().into()),
        AxleType::String  => Ok(self.string_struct_type().into()),
        AxleType::Void    => Ok(self.unit_struct_type().into()),
        AxleType::Pointer(_) => Ok(self.opaque_ptr_type().into()),

        // Composites : déléguer à des helpers
        AxleType::Array { element_type, size }   => self.map_array_type(element_type, size.clone()),
        AxleType::Nullable(inner)                => self.map_nullable_type(inner),
        AxleType::Range(inner)                   => self.map_range_type(inner),
        AxleType::Future(_) | AxleType::AsyncFuture(_)
                                                 => Ok(self.opaque_ptr_type().into()),
        AxleType::Named { name, .. }             => self.map_named_type(name),

        // Erreurs : déléguer
        AxleType::Inferred                       => Err(Self::err_inferred_unresolved()),
        AxleType::Tuple(elems)                   => Err(Self::err_tuple_unsupported(elems)),
        AxleType::Function { .. }                => Err(Self::err_first_class_fn_unsupported()),
        AxleType::Error                          => Err(Self::err_error_type_in_codegen()),
    }
}

fn map_array_type(&self, element_type: &AxleType, size: Option<u64>)
    -> Result<BasicTypeEnum<'ctx>, CodegenError>
{
    match size {
        Some(n) => {
            let elem = self.map_type(element_type)?;
            Ok(elem.array_type(n as u32).into())
        }
        None => {
            // Dynamic arrays: opaque pointer. Length tracking is TODO(dynamic-arrays).
            Ok(self.opaque_ptr_type().into())
        }
    }
}

fn map_nullable_type(&self, inner: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
    if is_pointer_kind(inner) {
        // Nullable<Ptr<T>> = nullable pointer (null = null ptr)
        return Ok(self.opaque_ptr_type().into());
    }
    // Nullable<T> = { has_value: bool, value: T }
    let inner_llvm = self.map_type(inner)?;
    Ok(self.context.struct_type(&[
        self.context.bool_type().into(),
        inner_llvm,
    ], false).into())
}

fn map_range_type(&self, inner: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
    let elem = self.map_type(inner)?;
    Ok(self.context.struct_type(&[elem, elem], false).into())
}

fn map_named_type(&self, name: &str) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
    self.get_struct(name)
        .map(BasicTypeEnum::StructType)
        .ok_or_else(|| CodegenError::unknown_named_type(name))
}

fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
    self.context.ptr_type(Default::default())
}

fn unit_struct_type(&self) -> inkwell::types::StructType<'ctx> {
    self.context.struct_type(&[], false)
}

// Constructeurs d'erreurs nommés — aucun message brut dans le match
fn err_inferred_unresolved() -> CodegenError {
    CodegenError::TypeMappingError {
        message: "Inferred types must be resolved before codegen".into(),
        span: None,
    }
}
fn err_tuple_unsupported(_: &[AxleType]) -> CodegenError { ... }
fn err_first_class_fn_unsupported() -> CodegenError { ... }
fn err_error_type_in_codegen() -> CodegenError { ... }
```

Le match devient **lisible d'un coup d'œil**. Chaque helper est < 10 lignes.
Les messages d'erreur vivent dans leurs constructeurs, pas inline.

### 5.4. `codegen_for_of` — une fonction, huit étapes

`crates/axle_codegen/src/ir/loops.rs:357-480` : **125 lignes** dans une seule
fonction qui fait :

1. Extraction du nom de variable selon pattern Identifier/Destructure
2. Détection de Range (fork vers autre fonction)
3. Évaluation de l'iterable
4. Extraction du type d'élément depuis `resolved_type`
5. Validation que c'est un Array avec `size: Some`
6. Setup de 4 basic blocks + counter
7. GEP pour charger l'élément courant
8. Binding de la variable (simple ou destructurée)
9. Codegen du body avec loop context
10. Ensure branch vers update, émission update + exit

**Correction** — décomposer en étapes explicites nommées :

```rust
pub fn codegen_for_of(
    &mut self,
    pattern: &ForPattern,
    iterable: &Expression,
    body: &Block,
) -> Result<(), CodegenError> {
    // 1. Si l'iterable est une Range, route vers le handler dédié.
    if let Some((op, left, right)) = match_range_expr(iterable) {
        let var_name = resolve_for_pattern_name(pattern);
        return self.codegen_for_of_range(&var_name, left, right, body,
                                         op == BinaryOp::RangeInclusive);
    }

    // 2. Array iteration : calculer le layout.
    let layout = self.prepare_array_iteration_layout(iterable)?;

    // 3. Installer le scaffolding de boucle (blocs + counter).
    let scaffolding = self.install_counted_loop_scaffolding(
        labels::FOR_OF_INDEX,
        layout.size,
        FOR_OF_LABELS,
    )?;

    // 4. Charger l'élément courant depuis array[i].
    let elem_val = self.load_array_element_at_index(
        layout.base_ptr,
        &layout.elem_type,
        scaffolding.index_val,
    )?;

    // 5. Binder l'élément au nom (simple) ou au pattern (destructure).
    self.bind_for_of_loop_variable(pattern, &layout.elem_type, elem_val)?;

    // 6. Pousser le contexte break/continue et codegen le body.
    self.loop_context.push(LoopContext {
        continue_block: scaffolding.update_bb,
        break_block:    scaffolding.exit_bb,
    });
    self.codegen_statements(&body.statements)?;
    self.loop_context.pop();

    // 7. Terminer la boucle (branch + update + exit).
    self.ensure_block_branches_to(scaffolding.update_bb)?;
    self.emit_counted_loop_update(
        scaffolding.index_alloca,
        scaffolding.cond_bb,
        scaffolding.update_bb,
        scaffolding.exit_bb,
    )
}

// === Helpers sémantiquement nommés ===

fn match_range_expr(expr: &Expression) -> Option<(BinaryOp, &Expression, &Expression)> {
    if let ExpressionKind::Binary { left, op, right } = &expr.kind {
        if matches!(op, BinaryOp::Range | BinaryOp::RangeInclusive) {
            return Some((*op, left, right));
        }
    }
    None
}

fn resolve_for_pattern_name(pattern: &ForPattern) -> String {
    match pattern {
        ForPattern::Identifier(name) => name.clone(),
        ForPattern::Destructure(_)   => labels::FOR_OF_DESTRUCTURE.to_string(),
    }
}

struct ArrayIterationLayout<'ctx> {
    base_ptr:  BasicValueEnum<'ctx>,
    size:      u64,
    elem_type: AxleType,
}

fn prepare_array_iteration_layout(
    &mut self,
    iterable: &Expression,
) -> Result<ArrayIterationLayout<'ctx>, CodegenError> {
    let base_ptr = self.codegen_iterable_base_pointer(iterable)?;
    let array_type = self.require_resolved_type(iterable, "for-of iterable")?;
    let (elem_type, size) = self.decompose_array_type(&array_type, iterable.span)?;
    Ok(ArrayIterationLayout { base_ptr, size, elem_type })
}

fn codegen_iterable_base_pointer(&mut self, iterable: &Expression)
    -> Result<BasicValueEnum<'ctx>, CodegenError>
{
    match &iterable.kind {
        ExpressionKind::Identifier(name) => {
            let ptr = self.scope.lookup_required(name, iterable.span)?;
            Ok(ptr.into())
        }
        _ => self.codegen_expression(iterable),
    }
}

fn decompose_array_type(&self, ty: &AxleType, span: Span)
    -> Result<(AxleType, u64), CodegenError>
{
    match ty {
        AxleType::Array { element_type, size: Some(n) } =>
            Ok(((**element_type).clone(), *n)),
        AxleType::Array { size: None, .. } =>
            Err(CodegenError::cannot_iterate_unknown_size(span)),
        other =>
            Err(CodegenError::for_of_non_array(format!("{:?}", other), span)),
    }
}

fn load_array_element_at_index(
    &mut self,
    base: BasicValueEnum<'ctx>,
    elem_type: &AxleType,
    index: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_elem = self.type_mapper.map_type(elem_type)?;
    let elem_ptr = unsafe {
        self.builder.build_gep(llvm_elem, base.into_pointer_value(),
                               &[index.into_int_value()], "elem_ptr")
    }.map_err(|_| llvm_err("GEP failed"))?;
    self.builder.build_load(llvm_elem, elem_ptr, "elem_val")
        .map_err(|_| llvm_err("load failed"))
}

fn bind_for_of_loop_variable(
    &mut self,
    pattern: &ForPattern,
    elem_type: &AxleType,
    elem_val: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    match pattern {
        ForPattern::Identifier(name)  => self.bind_simple_loop_var(name, elem_type, elem_val),
        ForPattern::Destructure(names)=> self.bind_destructured_value(elem_type, elem_val, names),
    }
}

fn bind_simple_loop_var(
    &mut self,
    name: &str,
    elem_type: &AxleType,
    elem_val: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    let alloca = self.create_entry_block_alloca(name, elem_type)?;
    self.builder.build_store(alloca, elem_val)
        .map_err(|_| llvm_err("store loop var failed"))?;
    self.scope.define(name.to_string(), alloca);
    Ok(())
}
```

La fonction principale fait maintenant **~30 lignes**, chaque étape nommée,
chaque helper testable.

### 5.5. `codegen_expression` — dispatch mélangé avec logique

`crates/axle_codegen/src/ir/expressions.rs:20-177` : le match principal a
**40+ branches**. Certaines sont pur-dispatch (bien), d'autres sont de la
logique inline.

Exemple propre (bon) :

```rust
ExpressionKind::Binary { left, op, right } => {
    self.codegen_binary_op(left, op, right, expr)
}
```

Exemple à refactorer :

```rust
ExpressionKind::IntLiteral(v) => {
    // Literals that fit in i32 stay i32; anything wider is
    // emitted as i64 so the value survives the LLVM const
    // constructor and later widening coercions land on the
    // correct type.
    if (i32::MIN as i64) <= *v && *v <= (i32::MAX as i64) {
        Ok(self.context.i32_type().const_int(*v as u64, true).into())
    } else {
        Ok(self.context.i64_type().const_int(*v as u64, true).into())
    }
}
```

**9 lignes** de logique + commentaire de 4 lignes dans une branche de match.

**Correction** — extraire vers un helper :

```rust
ExpressionKind::IntLiteral(v) => self.codegen_int_literal(*v),

fn codegen_int_literal(&self, v: i64) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ty = if fits_in_i32(v) {
        self.context.i32_type()
    } else {
        self.context.i64_type()
    };
    Ok(ty.const_int(v as u64, true).into())
}

fn fits_in_i32(v: i64) -> bool {
    (i32::MIN as i64) <= v && v <= (i32::MAX as i64)
}
```

Pareil pour `TypeCheckNot` (9 lignes inline dans le match), `ArenaAllocate`
(9 lignes), `Block` (expression) (5 lignes), etc.

**Principe général** : une branche de match ne doit contenir qu'**un appel
de fonction** ou **une construction directe** (≤ 2 lignes).

---

## 6. Monolithes à découper

Les fichiers > 400 lignes dans le codebase, avec leur "bouillon" de
responsabilités :

| Fichier                                              | Lignes | Découpage requis                                  |
|------------------------------------------------------|--------|---------------------------------------------------|
| `sema/src/tests.rs`                                  | 1913   | **Split par module testé** : tests/pass1_decl.rs, tests/pass2_typecheck_expr.rs, tests/pass2_typecheck_stmt.rs, tests/pass5_memory.rs, etc. |
| `ast/tests/comprehensive_ast.rs`                     | 1393   | Split par AST node type                           |
| `parser/statements/mod.rs`                           | 1000   | Split en 16+ fichiers (§3.3)                      |
| `parser/expressions.rs`                              | 893    | Split en dossier `expressions/` (§3.3)            |
| `ast/tests/integration.rs`                           | 849    | Split par scénario                                |
| `codegen/ir/loops.rs`                                | 771    | Split `while.rs`, `for_c.rs`, `for_of.rs`, `for_in.rs`, `do_while.rs` + primitives dans `helpers/block_builder.rs` |
| `sema/analyzer/type_check.rs`                        | 746    | Split par StatementKind (§5.2)                    |
| `parser/parser.rs`                                   | 617    | Split `lexer_cursor.rs`, `parse_driver.rs`, `error_recovery.rs` |
| `codegen/ir/structs.rs`                              | 601    | Split entre p1_declare_types, emit/expr/{struct_init,field_access,method_call,new}, emit/stmt/super_call, helpers/inheritance |
| `ast/src/span_shift.rs`                              | 575    | **À SUPPRIMER** (§4 premier rapport)              |
| `sema/analyzer/type_walk.rs`                         | 549    | **À SUPPRIMER** et fusionner dans type_check      |
| `codegen/ir/expressions.rs`                          | 527    | Split selon §5.5 : chaque branche son helper      |
| `codegen/src/types.rs`                               | 519    | Split en 6 modules (§4.2)                         |
| `ast/src/expression.rs`                              | 475    | Split `literal.rs`, `binary.rs`, `call.rs`, `control_flow.rs`, `lambda.rs`, `this.rs`, `patterns.rs` |
| `safety/tests/cfg.rs`                                | 470    | Split par test scenario                           |
| `safety/src/cfg.rs`                                  | 457    | Split `block.rs`, `builder.rs`, `traversal.rs`    |
| `codegen/src/codegen.rs`                             | 449    | Split entry points → builder pattern (§4.6)       |
| `ast/src/visitor/walk_statements.rs`                 | 431    | OK (un fichier par walker type = acceptable)      |
| `parser/declarations/structs.rs`                     | 425    | Split class / struct / interface                  |
| `ast/src/declaration.rs`                             | 405    | Split `function.rs`, `class.rs`, `struct.rs`, `enum.rs`, `interface.rs`, `import.rs`, `alias.rs` |
| `codegen/ir/functions.rs`                            | 400    | OK si bien organisé                               |

**Total : ~20 fichiers à diviser, soit plusieurs milliers de lignes à
réorganiser.** Pas à réécrire — la logique reste, seules les frontières
changent.

---

## 7. Code mort, legacy, TODO cachés

### 7.1. Module `type_inference/` legacy

Déjà analysé §3.4. **À supprimer**.

### 7.2. `span_shift.rs` — 575 lignes palliatives

Analysé en détail dans le premier rapport §S3.1. Existe **uniquement** pour
compenser l'absence de `SourceId` dans `Span`. Dès qu'un vrai `SourceMap`
est introduit, **disparaît**.

### 7.3. `pass6_invariants.rs` — assertion passe

Analysée §S2.4 du premier rapport. Tolère 12 variantes d'`ExpressionKind`
comme `Inferred`. Elle existe parce que les passes précédentes ne garantissent
rien. Dans une architecture HIR-based, **disparaît**.

### 7.4. `throw_ctx_stack` — contournement permanent

Dans `Analyzer` :

```rust
pub struct Analyzer {
    ...
    throw_ctx_stack: Vec<ThrowCtx>,
    ...
}

// Et dans expr_call.rs:137-149
} else if !self.in_throw_context() {
    Err(vec![SemanticError::undefined_variable(func_name, callee_span)])
} else {
    // In throw context: type-check args but tolerate undefined callee.
    ...
    Ok(AxleType::Inferred)
}
```

Contourne l'absence de Pass 4 exception-check. Quand Pass 4 sera implémentée,
**disparaît**.

### 7.5. `DeferInstruction` commenté dans `auto_defer.rs`

```rust
/// Instruction to defer a free() call for a variable.
/// TODO(05-SAFETY.md): Will be used when codegen integrates defers into AST.
#[derive(Debug, Clone)]
pub struct DeferInstruction {
    pub variable: String,
    pub block_id: BlockId,
}
```

Existe, est calculé, **n'est jamais consommé**. À brancher sur codegen (§2.3)
ou à supprimer.

### 7.6. TODOs non-actionnables dans les messages d'erreur

`map_type` :

```rust
AxleType::Tuple(_) => Err(CodegenError::TypeMappingError {
    message: "TODO(tuple-types): Tuple types not yet implemented. \
               Implementation plan: (1) Define StructType for each unique tuple layout, \
               (2) Register in struct_types map, (3) Handle element access via GEP indices, \
               (4) Support tuple destructuring in pattern matching"
        .to_string(),
    span: None,
}),
```

Le plan d'implémentation est **dans le message d'erreur**. Si l'utilisateur
voit ce message au runtime, il n'a aucun intérêt pour ces détails. À remonter
en commentaire de code ou en issue tracker, pas dans un message user-facing.

### 7.7. Inventaire grep des TODO/FIXME/MVP

```
sema/   : 11 TODO, 3 FIXME, 8 MVP
codegen/: 20 TODO, 5 FIXME, 18 MVP
safety/ : 5 TODO, 2 FIXME, 3 MVP
parser/ : 6 TODO
ast/    : 2 TODO
total   : 44 TODO, 10 FIXME, 29 MVP
```

Chaque MVP est une limitation silencieuse. Le `rules/core.md` §2.3 dit :
« Un MVP doit produire une erreur `Unsupported` claire, pas un comportement
différent ». Aujourd'hui beaucoup sont des comportements différents.

---

## 8. Dispatches impurs

Un **dispatch pur** est un match où chaque branche contient **une seule
expression** (appel de fonction, return, construction). Un **dispatch impur**
contient de la logique inline.

### 8.1. `ir/statements.rs::codegen_statement`

```rust
StatementKind::Expression(expr) => {
    match self.codegen_expression(expr) {
        Ok(_) => Ok(()),
        Err(CodegenError::VoidValueExpected { .. }) => {
            if let ExpressionKind::FunctionCall { callee, args, .. } = &expr.kind {
                self.emit_void_function_call(callee, args, expr.span)
            } else {
                Err(CodegenError::VoidValueExpected { span: expr.span })
            }
        }
        Err(e) => Err(e),
    }
}
```

**8 lignes de logique** pour une branche.

**Correction** :

```rust
StatementKind::Expression(expr) => self.codegen_expression_statement(expr),

fn codegen_expression_statement(&mut self, expr: &Expression) -> Result<(), CodegenError> {
    match self.codegen_expression(expr) {
        Ok(_) => Ok(()),
        Err(CodegenError::VoidValueExpected { .. }) => self.recover_void_function_call(expr),
        Err(other) => Err(other),
    }
}

fn recover_void_function_call(&mut self, expr: &Expression) -> Result<(), CodegenError> {
    match &expr.kind {
        ExpressionKind::FunctionCall { callee, args, .. } =>
            self.emit_void_function_call(callee, args, expr.span),
        _ => Err(CodegenError::VoidValueExpected { span: expr.span }),
    }
}
```

### 8.2. `ir/statements.rs::codegen_statement` — cas Synchronized

```rust
StatementKind::Synchronized { lock, body } => {
    if let Some(lock_expr) = lock {
        self.codegen_synchronized(lock_expr, body)
    } else {
        self.codegen_block(body)?;
        Ok(())
    }
}
```

Logique inline « si lock est Some alors X, sinon Y ». Pareil, à extraire :

```rust
StatementKind::Synchronized { lock, body } =>
    self.codegen_synchronized_statement(lock.as_ref(), body),

fn codegen_synchronized_statement(
    &mut self,
    lock: Option<&Expression>,
    body: &Block,
) -> Result<(), CodegenError> {
    match lock {
        Some(lock_expr) => self.codegen_synchronized_with_lock(lock_expr, body),
        None            => self.codegen_synchronized_without_lock(body),
    }
}
```

### 8.3. Commentaire "Out of MVP scope" sépare arbitrairement le match

```rust
pub fn codegen_statement(&mut self, stmt: &Statement) -> Result<(), CodegenError> {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => ...
        StatementKind::Expression(expr) => ...
        ...
        StatementKind::Free(expr) => self.codegen_free(expr),

        // Out of MVP scope                ← ← ← ← ← ← ← ← ← ← ← ← ← ←
        StatementKind::Switch { ... } => ...
        StatementKind::Throw(expr) => ...
        StatementKind::TryCatch { ... } => ...
        ...
    }
}
```

Cette coupure est **conceptuellement fausse** : Switch, Throw, TryCatch sont
parfaitement implémentés, ils sont dans le match et appellent des handlers.
Le commentaire « Out of MVP scope » est un **vestige** d'une époque où c'était
vrai. À supprimer.

### 8.4. Dispatch du binary op dans codegen

`operators.rs:11-52` — un match qui re-fait la classification :

```rust
pub fn codegen_binary_op(&mut self, left, op, right, expr) -> Result<...> {
    let left_type = self.get_expr_type(left)?;
    let right_type = self.get_expr_type(right)?;

    // `+` with at least one String operand: route to the runtime concat path
    if matches!(op, BinaryOp::Add)
        && (matches!(left_type, AxleType::String) || matches!(right_type, AxleType::String))
    {
        let lhs_str = self.codegen_expr_to_string(left)?;
        let rhs_str = self.codegen_expr_to_string(right)?;
        return self.codegen_string_concat(&lhs_str, &rhs_str);
    }

    let lhs = self.codegen_expression(left)?;
    let rhs = self.codegen_expression(right)?;

    let result_type = match op {
        BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq
        | BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::And | BinaryOp::Or
            => AxleType::Boolean,
        _ => left_type,  // ← _ WILDCARD (interdit par rules/core.md §3.3)
    };

    self.dispatch_binary_op_by_type(lhs, op, rhs, &result_type, expr.span)
}
```

Deux problèmes :

1. **Règle string-concat dupliquée** (déjà documenté premier rapport §S2.1).
2. **Wildcard `_` dans match sur BinaryOp** — interdit.

**Correction** (dans l'architecture HIR où sema a déjà distingué les variantes) :

```rust
pub fn codegen_hir_arith(&mut self, op: ArithOp, lhs: &HirExpr, rhs: &HirExpr)
    -> Result<...> { ... }
pub fn codegen_hir_cmp(&mut self, op: CmpOp, lhs: &HirExpr, rhs: &HirExpr)
    -> Result<...> { ... }
pub fn codegen_hir_logic(&mut self, op: LogicOp, lhs: &HirExpr, rhs: &HirExpr)
    -> Result<...> { ... }
pub fn codegen_hir_bit(&mut self, op: BitOp, lhs: &HirExpr, rhs: &HirExpr)
    -> Result<...> { ... }
pub fn codegen_hir_string_concat(&mut self, parts: &[HirExpr])
    -> Result<...> { ... }
```

Plus de routing-par-type-inspection dans codegen. Le HIR dit ce qu'il faut faire.

---

## 9. Architecture cible — nouvelle arborescence complète

Vue agrégée de toutes les propositions précédentes, workspace complet :

```
axle/
├── Cargo.toml                                    (workspace)
└── crates/
    │
    ├── axle_common/                              (inchangé, sauf Span)
    │   └── src/
    │       ├── lib.rs
    │       ├── source.rs                         ← NOUVEAU : SourceId, SourceMap, Location
    │       ├── span.rs                           ← refonte (cf. §4 premier rapport)
    │       ├── node_id.rs
    │       ├── abi.rs
    │       └── stdlib.rs
    │
    ├── axle_lexer/                               (inchangé)
    │
    ├── axle_ast/                                 (dép. axle_lexer SUPPRIMÉE)
    │   └── src/
    │       ├── lib.rs
    │       ├── program.rs
    │       ├── declaration/                      ← ex-declaration.rs split
    │       │   ├── mod.rs
    │       │   ├── function.rs
    │       │   ├── class.rs
    │       │   ├── struct_decl.rs
    │       │   ├── enum_decl.rs
    │       │   ├── interface.rs
    │       │   ├── import.rs
    │       │   ├── type_alias.rs
    │       │   ├── impl_block.rs
    │       │   └── annotation.rs
    │       ├── expression/                       ← ex-expression.rs split
    │       │   ├── mod.rs
    │       │   ├── literal.rs
    │       │   ├── binary.rs
    │       │   ├── unary.rs
    │       │   ├── call.rs
    │       │   ├── access.rs                     (FieldAccess, IndexAccess, ScopedPath)
    │       │   ├── control.rs                    (Ternary, Match, Block)
    │       │   ├── lambda.rs
    │       │   ├── this_expr.rs
    │       │   ├── alloc.rs                      (New, Malloc, StructInit, ArrayInit, TupleInit, Arena*, Refcount*)
    │       │   ├── assign.rs
    │       │   ├── incdec.rs
    │       │   ├── async_expr.rs                 (Spawn, AsyncBlock, Await)
    │       │   ├── cast.rs                       (Cast, TypeCheck, TypeCheckNot)
    │       │   └── memory.rs                     (Dereference, AddressOf)
    │       ├── statement/
    │       │   ├── mod.rs
    │       │   └── ...
    │       ├── types.rs
    │       ├── pattern.rs
    │       └── visitor/                          (déjà bien organisé)
    │           ├── mod.rs
    │           ├── walk_declarations.rs
    │           ├── walk_expressions.rs
    │           └── walk_statements.rs
    │
    ├── axle_parser/
    │   └── src/
    │       ├── lib.rs
    │       ├── parser.rs                         ← split en {cursor, driver, recovery}
    │       ├── cursor.rs                         ← NOUVEAU
    │       ├── driver.rs                         ← NOUVEAU
    │       ├── recovery.rs                       ← NOUVEAU
    │       ├── operator.rs
    │       ├── error.rs
    │       ├── messages.rs
    │       ├── types.rs
    │       ├── patterns.rs
    │       ├── declarations/
    │       │   ├── mod.rs
    │       │   ├── annotations.rs
    │       │   ├── classes.rs                    ← extrait de structs.rs
    │       │   ├── enums.rs                      ← NOUVEAU
    │       │   ├── functions.rs
    │       │   ├── imports.rs
    │       │   ├── interfaces.rs                 ← NOUVEAU
    │       │   ├── structs.rs
    │       │   ├── type_aliases.rs               ← NOUVEAU
    │       │   └── variables.rs                  ← globals
    │       ├── statements/                       ← NOUVEAU : dossier de 16 fichiers
    │       │   ├── mod.rs                        (dispatcher 30 lignes)
    │       │   ├── block.rs
    │       │   ├── break_continue.rs
    │       │   ├── defer.rs
    │       │   ├── for_loops.rs
    │       │   ├── free.rs
    │       │   ├── if_stmt.rs
    │       │   ├── match_stmt.rs
    │       │   ├── return_stmt.rs
    │       │   ├── super_call.rs
    │       │   ├── switch.rs
    │       │   ├── synchronized.rs
    │       │   ├── throw_try.rs
    │       │   ├── unset.rs
    │       │   ├── variable_decl.rs
    │       │   └── while_do_while.rs
    │       └── expressions/                      ← NOUVEAU : dossier de 15 fichiers
    │           ├── mod.rs
    │           ├── pratt.rs                      (core Pratt parser : bp, prefix, infix dispatch)
    │           ├── prefix.rs
    │           ├── postfix.rs
    │           ├── binary.rs
    │           ├── cast.rs
    │           ├── call_args.rs
    │           ├── identifier.rs
    │           ├── interpolation.rs
    │           ├── lambda.rs
    │           ├── literal.rs                    (array, paren, tuple)
    │           ├── new_malloc.rs
    │           ├── struct_init.rs
    │           ├── ternary.rs
    │           └── unary.rs
    │
    ├── axle_frontend/                            ← NOUVEAU CRATE
    │   └── src/
    │       ├── lib.rs                            (pub fn build_module_graph, ...)
    │       ├── driver.rs                         (orchestre lex+parse+imports)
    │       ├── module_graph.rs                   (ModuleGraph, ModuleId)
    │       ├── stdlib_loader.rs                  ← déplacé depuis axle_sema
    │       ├── import_resolver.rs
    │       └── cycle_detector.rs
    │
    ├── axle_hir/                                 ← NOUVEAU CRATE (cf. rapport 1)
    │   └── src/
    │       ├── lib.rs
    │       ├── types.rs                          (HirType)
    │       ├── expr.rs                           (HirExpr, HirExprKind)
    │       ├── stmt.rs                           (HirStmt, HirStmtKind)
    │       ├── decl.rs                           (HirFunction, HirType, HirTrait, ...)
    │       ├── program.rs                        (HirProgram, TypeId/FunctionId/LocalId)
    │       ├── call_target.rs                    (HirCallTarget)
    │       ├── field_resolution.rs               (HirFieldResolution)
    │       ├── ownership_info.rs                 (Storage, OwnershipRole, Escape)
    │       └── visitor/
    │           ├── mod.rs
    │           ├── walk.rs
    │           ├── visit.rs                      (trait HirVisit)
    │           └── visit_mut.rs                  (trait HirVisitMut)
    │
    ├── axle_sema/
    │   └── src/
    │       ├── lib.rs                            (pub fn analyze)
    │       ├── error.rs
    │       ├── sema_ctx.rs                       (SemaCtx, remplace Analyzer en partie)
    │       ├── scope/                            (remplace symbol_table.rs)
    │       │   ├── mod.rs
    │       │   ├── scope_tree.rs                 (arbre de scopes lexicaux)
    │       │   ├── type_env.rs                   (HirTypeEnv : noms → TypeId)
    │       │   └── local_env.rs                  (LocalEnv : noms → LocalId)
    │       ├── types/
    │       │   ├── mod.rs
    │       │   ├── resolve.rs                    (AstType → HirType)
    │       │   ├── compat.rs                     (is_assignable, subtype)
    │       │   └── hash.rs                       (TypeInterner)
    │       ├── analyzer/
    │       │   ├── mod.rs
    │       │   ├── shared/
    │       │   │   ├── builtins.rs
    │       │   │   ├── context.rs                (Ctx stacks)
    │       │   │   ├── iter_element.rs
    │       │   │   └── throws_extract.rs
    │       │   ├── pass1_declare/
    │       │   │   ├── mod.rs
    │       │   │   ├── functions.rs
    │       │   │   ├── structs.rs
    │       │   │   ├── classes.rs
    │       │   │   ├── interfaces.rs
    │       │   │   ├── enums.rs
    │       │   │   ├── aliases.rs
    │       │   │   ├── imports.rs
    │       │   │   └── globals.rs
    │       │   ├── pass2_synthesize/              (remplace synthesize_class_members)
    │       │   │   ├── mod.rs
    │       │   │   ├── constructors.rs
    │       │   │   ├── destructors.rs
    │       │   │   ├── methods.rs
    │       │   │   └── vtables.rs
    │       │   └── pass3_typecheck/               (fusion type_check + type_walk + pass6_invariants)
    │       │       ├── mod.rs
    │       │       ├── function.rs
    │       │       ├── block.rs
    │       │       ├── stmt/                      (1 fichier par StatementKind)
    │       │       │   ├── mod.rs                 (dispatcher)
    │       │       │   ├── var_decl.rs
    │       │       │   ├── return_stmt.rs
    │       │       │   ├── if_stmt.rs
    │       │       │   ├── while_stmt.rs
    │       │       │   ├── do_while_stmt.rs
    │       │       │   ├── for_c_stmt.rs
    │       │       │   ├── for_of_stmt.rs
    │       │       │   ├── for_in_stmt.rs
    │       │       │   ├── switch_stmt.rs
    │       │       │   ├── break_continue.rs
    │       │       │   ├── throw_stmt.rs
    │       │       │   ├── try_catch.rs
    │       │       │   ├── try_resources.rs
    │       │       │   ├── synchronized.rs
    │       │       │   ├── defer_stmt.rs
    │       │       │   ├── free_stmt.rs
    │       │       │   ├── super_call.rs
    │       │       │   ├── unset.rs
    │       │       │   └── nested_decl.rs
    │       │       └── expr/                      (1 fichier par ExpressionKind — hérité de pass2_resolution)
    │       │           ├── mod.rs
    │       │           ├── literals.rs
    │       │           ├── identifier.rs
    │       │           ├── this_expr.rs
    │       │           ├── arith_binary.rs
    │       │           ├── cmp_binary.rs
    │       │           ├── logic_binary.rs
    │       │           ├── bit_binary.rs
    │       │           ├── range_binary.rs
    │       │           ├── string_concat.rs
    │       │           ├── unary.rs
    │       │           ├── field_access.rs
    │       │           ├── safe_field_access.rs
    │       │           ├── index_access.rs
    │       │           ├── scoped_path.rs
    │       │           ├── function_call.rs
    │       │           ├── method_call.rs
    │       │           ├── new_expr.rs
    │       │           ├── malloc_expr.rs
    │       │           ├── struct_init.rs
    │       │           ├── array_init.rs
    │       │           ├── tuple_init.rs
    │       │           ├── string_interp.rs
    │       │           ├── lambda.rs
    │       │           ├── match_expr.rs
    │       │           ├── ternary.rs
    │       │           ├── assignment.rs
    │       │           ├── compound_assignment.rs
    │       │           ├── incdec.rs
    │       │           ├── cast.rs
    │       │           ├── type_check.rs
    │       │           ├── deref.rs
    │       │           ├── addr_of.rs
    │       │           ├── spawn.rs
    │       │           ├── async_block.rs
    │       │           ├── await_expr.rs
    │       │           └── block_expr.rs
    │       └── tests/                             (split par thème)
    │           ├── pass1_decl.rs
    │           ├── pass3_typecheck_stmt.rs
    │           ├── pass3_typecheck_expr.rs
    │           └── ...
    │
    ├── axle_memory/                              ← NOUVEAU CRATE (fusion safety + pass5_ownership)
    │   └── src/
    │       ├── lib.rs                            (entry : analyze_memory(hir) -> HirProgram)
    │       ├── cfg/
    │       │   ├── mod.rs
    │       │   ├── block.rs
    │       │   ├── builder.rs
    │       │   └── traversal.rs
    │       ├── dataflow/
    │       │   ├── mod.rs
    │       │   ├── liveness.rs
    │       │   ├── reaching_defs.rs
    │       │   └── dominance.rs
    │       ├── escape/
    │       │   └── ...
    │       ├── ownership/
    │       │   └── ...
    │       ├── storage/
    │       │   └── ...
    │       ├── borrow_check/
    │       │   └── ...
    │       ├── move_check/
    │       │   └── ...
    │       ├── auto_defer/
    │       │   └── ...
    │       ├── use_after_free/
    │       │   └── ...
    │       ├── double_free/
    │       │   └── ...
    │       ├── null_safety/
    │       │   └── ...
    │       ├── bounds_checking/
    │       │   └── ...
    │       └── data_race/
    │           └── ...
    │
    ├── axle_codegen/
    │   └── src/
    │       ├── lib.rs                            (pub struct Compiler { ... })
    │       ├── error.rs
    │       ├── cg_ctx.rs                         (CgCtx : builder+module+scopes)
    │       ├── target.rs
    │       ├── scope.rs
    │       ├── types/                            ← ex-types.rs split (§4.2)
    │       │   ├── mod.rs
    │       │   ├── type_registry.rs
    │       │   ├── field_layout.rs
    │       │   ├── size_calculator.rs
    │       │   ├── type_mapper.rs
    │       │   ├── type_predicates.rs
    │       │   └── default_values.rs
    │       ├── helpers/
    │       │   ├── mod.rs
    │       │   ├── block_builder.rs              ← primitives BB
    │       │   ├── alloca_helpers.rs
    │       │   ├── call_helpers.rs
    │       │   ├── name_mangling.rs
    │       │   └── inheritance.rs
    │       ├── runtime/
    │       │   ├── mod.rs
    │       │   ├── functions.rs
    │       │   ├── stdlib_ffi.rs
    │       │   └── arena.rs
    │       ├── pipeline/
    │       │   ├── mod.rs
    │       │   ├── p1_declare_types.rs
    │       │   ├── p2_declare_funcs.rs
    │       │   ├── p3_generate_bodies.rs
    │       │   └── p4_verify.rs
    │       ├── emit/
    │       │   ├── mod.rs
    │       │   ├── function.rs
    │       │   ├── block.rs
    │       │   ├── stmt/                         (1 file / HirStmt variant)
    │       │   │   └── ... (~20 files)
    │       │   └── expr/                         (1 file / HirExpr variant)
    │       │       └── ... (~40 files)
    │       ├── classes/
    │       │   ├── mod.rs
    │       │   ├── vtable_emit.rs
    │       │   ├── ctor_emit.rs
    │       │   └── dtor_emit.rs
    │       └── binary/                           ← ex-emit/mod.rs renommé
    │           ├── mod.rs
    │           ├── linker.rs
    │           ├── target_machine.rs
    │           └── temp_dir.rs
    │
    ├── axle_runtime/                             (inchangé)
    │
    ├── axle_stdlib/                              (inchangé — .axle files)
    │
    └── axle_cli/                                 (pipeline simplifié)
        └── src/
            ├── lib.rs
            ├── main.rs
            ├── errors.rs
            └── pipeline.rs                       (orchestre : frontend → sema → memory → codegen)
```

**Total** : de 160 fichiers `.rs` actuels → environ 300 fichiers `.rs` cibles
(ajout des crates hir/frontend/memory, split des monolithes).

**Gain lecture** : chaque fichier < 250 lignes en moyenne, responsabilité unique
garantie par l'arborescence, navigation par noms sémantiques.

---

## 10. Conventions à adopter et à enforcer

### 10.1. Règles de style (à activer dans `Cargo.toml`)

```toml
# Cargo.toml workspace
[workspace.lints.rust]
unused_must_use = "deny"
missing_debug_implementations = "warn"

[workspace.lints.clippy]
# Exhaustive matching (hard-enforce)
wildcard_enum_match_arm   = "deny"
match_wildcard_for_single_variants = "deny"

# Explicit error handling
unwrap_used   = "deny"
expect_used   = "warn"
panic         = "deny"
todo          = "warn"
unimplemented = "deny"
dbg_macro     = "deny"

# Naming
module_name_repetitions = "warn"

# Module boundaries
module_inception = "warn"

# Function complexity
cognitive_complexity = "warn"
too_many_arguments   = "warn"
too_many_lines       = "warn"
```

Exceptions locales via `#[allow(clippy::xxx)]` autorisées *explicitement*.

### 10.2. Règles de hiérarchie

1. **Un thème = un fichier**. Si un fichier dépasse 250 lignes, il faut
   justifier pourquoi ou le découper.
2. **Un match = un dispatch**. Chaque branche ≤ 2 lignes (appel de fonction
   ou return trivial). Si besoin de logique, extraire.
3. **Pas de `_` dans un match sur enum**. Exhaustivité obligatoire. Rust
   force la mise à jour à l'ajout d'une variante.
4. **Un module public = une API stable**. Les `pub(crate) fn` cachent les
   détails. Les `pub fn` sont contractés.
5. **Pas de "legacy" vivant en parallèle de son remplaçant**. Un module
   `legacy_*` est une invitation au chaos. Soit on migre, soit on supprime.
6. **Pas de cross-crate pour des types utilitaires**. `CallGraph` partagé entre
   sema et codegen → crate `axle_hir` commun, pas codegen dépendant de sema.

### 10.3. Règles de nommage

| Type                      | Convention                                          |
|---------------------------|-----------------------------------------------------|
| Module                    | `snake_case`, descriptif (`field_layout`, pas `fl`) |
| Struct / Enum             | `PascalCase` (`HirExpr`, `StorageKind`)             |
| Fonction publique         | `verb_object` (`register_struct`, `resolve_field`)  |
| Fonction privée `check_*` | préfixe `check_` pour validation                    |
| Fonction privée `emit_*`  | préfixe `emit_` pour LLVM output                    |
| Fonction privée `infer_*` | préfixe `infer_` pour typing                        |
| Constante                 | `SCREAMING_SNAKE_CASE`                              |
| Newtype ID                | `TypeId`, `LocalId`, `FunctionId`, … (toujours `*Id`)|
| Erreur                    | `*Error` (`SemanticError`, `CodegenError`)          |
| Résultat                  | `*Result` (`SemaResult = Result<T, Vec<SemaError>>`)|

**Mauvais noms identifiés à renommer** :

- `Analyzer::analyze()` → trop générique. `SemaPipeline::run(ast) → HirProgram`.
- `check_types`, `infer_types`, `verify_invariants` → trois noms pour trois
  passes qui se ressemblent. Renommer `run_pass2_typecheck`,
  `run_pass3_typecheck_remaining`, `run_pass6_invariants_check`.
- `codegen_expression` vs `codegen_binary_op` : différence mineure en nom pour
  différence majeure en action. Préférer `emit_hir_expression` vs
  `emit_hir_arith_binary`.
- `TypeMapper` → `TypeMapper` fait trop. Split en `TypeRegistry`,
  `FieldLayout`, `SizeCalculator`, `type_mapper::map_type()` libre.

---

## 11. Plan de migration architectural

Migration **indépendante** de celle du premier rapport (rearchitecture du
diagnostic sema/codegen). Elle peut se faire en parallèle ou avant.

### Phase A — Hygiène interne (2 semaines, risque nul)

**A.1 — Supprimer le code legacy mort** :
- [ ] Supprimer `axle_sema/src/type_inference/`
- [ ] Supprimer `axle_sema/src/analyzer/pass6_invariants.rs` (sera remplacé par
      un HIR typé, mais peut être supprimé dès maintenant si type_walk est
      déjà fusionné)
- [ ] Retirer le commentaire « Out of MVP scope » dans `codegen/ir/statements.rs`

**A.2 — Activer les lints** :
- [ ] Ajouter `wildcard_enum_match_arm = "deny"` au workspace
- [ ] Fixer tous les matches qui cassent (en général : ajouter les variantes
      manquantes avec `unimplemented!("var X")` en attendant)
- [ ] Ajouter `panic = "deny"` et remplacer le `panic!` de `Analyzer::new()`

**A.3 — Renommer pour cohérence** :
- [ ] `pass2_resolution/` → reste (bon nom)
- [ ] Préfixer toutes les passes : `declarations.rs` → `pass1_declare.rs`,
      `type_check.rs` → `pass2_typecheck.rs`, `type_walk.rs` → intégré dans
      pass2 (ou laissé comme pass3 si on garde 2 passes temporairement),
      `exception_check.rs` → `pass4_exceptions.rs`

### Phase B — Découpage des monolithes (4 semaines)

**B.1 — Parser** :
- [ ] `statements/mod.rs` (1000 lignes) → dossier de 16 fichiers
- [ ] `expressions.rs` (893 lignes) → dossier `expressions/` de 15 fichiers

**B.2 — AST** :
- [ ] `expression.rs` (475 lignes) → dossier `expression/` de 12 fichiers
- [ ] `declaration.rs` (405 lignes) → dossier `declaration/` de 10 fichiers

**B.3 — Codegen** :
- [ ] `types.rs` (520 lignes) → dossier `types/` de 6 fichiers (§4.2)
- [ ] `ir/structs.rs` (602 lignes) → distribution entre `pipeline/`,
      `emit/expr/`, `emit/stmt/`, `helpers/` (§4.3)
- [ ] Extraire les primitives de `loops.rs` vers `helpers/block_builder.rs`

**B.4 — Sema** :
- [ ] Split `tests.rs` (1913 lignes) en fichiers thématiques

### Phase C — Refactorer les dispatches impurs (2 semaines)

- [ ] Extraire toutes les branches de match > 2 lignes dans des helpers
      nommés (§5)
- [ ] Règle : chaque fichier de dispatcher `mod.rs` = un seul match
      exhaustif, chaque branche = un seul appel

### Phase D — Fusion des analyses mémoire (3 semaines)

**D.1 — Créer le crate `axle_memory`** :
- [ ] Déplacer `axle_safety/src/cfg.rs` → `axle_memory/src/cfg/`
- [ ] Déplacer toutes les `axle_safety/src/analysis/*` → `axle_memory/src/`

**D.2 — Réécrire `pass5_ownership` sur le CFG partagé** :
- [ ] `move_analysis.rs` → utilise `CFG::build_from_function` (plus de walker
      hand-roll)
- [ ] `borrow_check.rs` → idem
- [ ] `storage_strategy.rs` → consomme `escape_analysis::analyze` pour vraie
      escape analysis (plus de "tout Heap")

**D.3 — Connecter auto_defer → codegen** :
- [ ] Faire en sorte que les `DeferInstruction`s soient consommées par
      `emit/stmt/defer_stmt.rs`

**D.4 — Supprimer `axle_safety` comme crate séparé** :
- [ ] Tous ses symboles vivent désormais dans `axle_memory`

### Phase E — Décompléxer les dépendances (2 semaines)

**E.1 — Créer `axle_frontend`** :
- [ ] Déplacer `stdlib_loader.rs` dans `axle_frontend/src/`
- [ ] Créer `module_graph.rs`
- [ ] Retirer la dépendance `axle_parser` + `axle_lexer` de `axle_sema/Cargo.toml`

**E.2 — Retirer `axle_lexer` de `axle_ast`** :
- [ ] Supprimer `pub use axle_lexer::{tokenize, LexerError}` dans
      `axle_ast/src/lib.rs`
- [ ] Les callers importent directement `axle_lexer`

### Phase F — Architecture builder pour codegen (1 semaine)

- [ ] Remplacer les 4 fonctions `compile_*` par `Compiler::new(...).with_*().build(...)`
- [ ] Marquer les anciennes `#[deprecated]` pendant 1 release, puis supprimer

### Phase G — Intégration HIR (phases H-K du premier rapport)

Migration décrite dans `AXLE_SEMA_CODEGEN_REARCHITECTURE.md` §7. Après les
phases A-F, cette migration est grandement simplifiée parce que la structure
modulaire est prête à accueillir les HIR visitors.

### Jalons & garde-fous

Après chaque phase :

1. `cargo build --workspace` doit passer sans warnings.
2. `cargo test --workspace` doit passer.
3. Les samples `compile_pass` / `compile_fail` doivent conserver leur statut.
4. Pas de régression > 5 % sur le temps de compilation.

---

## 12. Annexes

### A. Liste des fonctions à extraire (exhaustive)

Les fonctions suivantes, identifiées pendant l'audit, devraient être extraites
en helpers séparés. Elles sont listées par fichier source et ordre d'apparition.

**`codegen/ir/statements.rs`** :
- `codegen_expression_statement` (ex-branche `Expression` de match)
- `recover_void_function_call` (ex-logique inline pour VoidValueExpected)
- `codegen_synchronized_statement` (ex-branche `Synchronized`)
- `codegen_synchronized_with_lock` / `codegen_synchronized_without_lock`

**`codegen/ir/loops.rs`** :
- `match_range_expr`  (détection de range dans for-of)
- `resolve_for_pattern_name`
- `prepare_array_iteration_layout` + `ArrayIterationLayout` struct
- `codegen_iterable_base_pointer`
- `decompose_array_type`
- `install_counted_loop_scaffolding` + `LoopScaffolding` struct
- `load_array_element_at_index`
- `bind_for_of_loop_variable`
- `bind_simple_loop_var`

**`codegen/ir/expressions.rs`** :
- `codegen_int_literal`  (+ helper libre `fits_in_i32`)
- `codegen_type_check_not` (ex-branche inline)
- `codegen_arena_allocate_call`
- `codegen_block_expression_value` (retour unit)

**`codegen/src/types.rs`** :
- `map_array_type`, `map_nullable_type`, `map_range_type`, `map_named_type`
- `opaque_ptr_type`, `unit_struct_type` (petites fabriques réutilisables)
- `err_inferred_unresolved`, `err_tuple_unsupported`,
  `err_first_class_fn_unsupported`, `err_error_type_in_codegen`
- Prédicats libres : `is_integer_type(&AxleType) -> bool`,
  `is_float_type(&AxleType) -> bool`, `is_pointer_type(&AxleType) -> bool`,
  `is_numeric_type(&AxleType) -> bool`

**`codegen/ir/structs.rs`** :
- `codegen_struct_init_allocate` (juste l'alloca)
- `codegen_struct_init_fill_fields` (juste les stores)
- `resolve_field_from_sema_or_fallback` (ex-match complexe dans codegen_field_access)
- `load_field_with_class_ptr_handling` (ex-logique inline)
- `extract_class_name_from_ctor_name` (ex-logique dans codegen_super_call)

**`sema/analyzer/type_walk.rs`** :
- `infer_nested_declaration_types` + dispatch
- `infer_nested_function`, `infer_nested_struct`, `infer_nested_class`,
  `infer_nested_interface`, `infer_nested_enum`, `infer_nested_type_alias`
- `register_nested_function_symbol`
- `register_function_params_in_scope`
- `extract_throws_names` (helper libre)

**`sema/analyzer/type_check.rs`** :
- `check_boolean_condition` (réutilisé if, while, do-while, ternary)
- `check_comparable_pair` (réutilisé eq/neq)
- `check_ordered_pair` (réutilisé less/greater)
- `check_integer_pair` (réutilisé bitwise, shifts)
- `check_numeric_pair` (réutilisé arith)

**`sema/analyzer/pass5_ownership/move_analysis.rs`** (après migration vers CFG) :
- `collect_moves_on_cfg(&Cfg, &HirFunction) -> MoveSet`
- `detect_double_moves_on_paths(&Cfg, &MoveSet) -> Vec<MoveError>`

### B. Métriques cibles

| Métrique                                | Actuel  | Cible   |
|-----------------------------------------|---------|---------|
| Fichiers > 500 lignes                   | ~15     | 0       |
| Fichiers > 300 lignes                   | ~30     | < 5     |
| Fonctions > 50 lignes                   | ~40     | < 10    |
| Branches de match > 5 lignes            | ~30     | 0       |
| `TODO`/`FIXME`/`MVP` comments           | 83      | < 20    |
| `unwrap_used` occurrences (non-test)    | ~50     | 0       |
| Warnings clippy par défaut              | ~100    | 0       |
| Crates                                  | 9       | 12 (+hir, +memory, +frontend) |
| Couplage (arêtes du graphe de dép.)     | 18      | 16 (réorganisé) |
| Cycles de dépendance                    | 0       | 0       |

### C. Tableau des renommages recommandés

| Nom actuel                              | Nom cible                                          |
|-----------------------------------------|----------------------------------------------------|
| `Analyzer::analyze`                     | `SemaPipeline::run`                                |
| `Analyzer::check_types`                 | `Pass2::run_typecheck`                             |
| `Analyzer::infer_types`                 | intégré dans Pass 2                                |
| `Analyzer::verify_invariants`           | supprimé (garanti par HIR)                         |
| `analyzer/type_check.rs`                | `analyzer/pass2_typecheck/mod.rs`                  |
| `analyzer/type_walk.rs`                 | supprimé (fusionné)                                |
| `analyzer/type_infer.rs`                | `analyzer/pass2_typecheck/expr_dispatch.rs`        |
| `analyzer/declarations.rs`              | `analyzer/pass1_declare/mod.rs`                    |
| `analyzer/exception_check.rs`           | `analyzer/pass4_exceptions/mod.rs`                 |
| `analyzer/synthesize_class_members.rs`  | `analyzer/pass2_synthesize/mod.rs`                 |
| `pass5_ownership/move_analysis.rs`      | `axle_memory/move_check/mod.rs`                    |
| `pass5_ownership/borrow_check.rs`       | `axle_memory/borrow_check/mod.rs`                  |
| `pass5_ownership/storage_strategy.rs`   | `axle_memory/storage/mod.rs`                       |
| `pass6_invariants.rs`                   | supprimé                                           |
| `symbol_table.rs`                       | `scope/` (triple split : scope_tree + type_env + local_env) |
| `codegen/src/ir/`                       | `codegen/src/emit/llvm_ir/`                        |
| `codegen/src/emit/`                     | `codegen/src/binary/`                              |
| `codegen/src/ir/structs.rs`             | distribué (§4.3)                                   |
| `codegen/src/types.rs`                  | dossier `codegen/src/types/` (§4.2)                |
| `codegen/compile_program`               | `Compiler::new().compile_to_ir`                    |
| `codegen/compile_typed_program`         | idem                                               |
| `codegen/compile_and_emit`              | `Compiler::new().compile_to_binary`                |
| `axle_safety` crate                     | fusionné dans `axle_memory`                        |
| `axle_sema::stdlib_loader`              | `axle_frontend::stdlib_loader`                     |
| `TypeMapper`                            | `TypeRegistry` + `FieldLayout` + `SizeCalculator` + fonctions libres |
| `TypedProgram`                          | `HirProgram`                                       |
| `ResolvedCallTarget`                    | `HirCallTarget` (dans `axle_hir`)                  |
| `ResolvedField`                         | `HirFieldResolution`                               |

### D. Checklist "bon module" pour futures additions

Quand on ajoute un nouveau module, vérifier :

- [ ] Le fichier fait < 250 lignes (hors tests).
- [ ] La fonction principale fait < 40 lignes.
- [ ] Les branches de match sont des appels de fonction, pas de la logique
      inline.
- [ ] Aucune variante d'enum n'est gérée par `_`.
- [ ] Le fichier traite **un seul** concept (testable en isolation).
- [ ] Les noms de fonctions sont des verbes sémantiques
      (`register_nested_function_symbol`, pas `do_it` ou `handle`).
- [ ] Aucun `unwrap`, `expect`, `panic!` hors tests.
- [ ] Aucun `TODO` dans un message d'erreur user-facing.
- [ ] Les dépendances du module sont minimales (pas de ref à `Analyzer`
      global si un `&SemaCtx` suffit).
- [ ] Une entrée dans la table des matières du README du dossier parent
      (si applicable).

### E. Glossaire

| Terme                      | Signification                                                   |
|----------------------------|-----------------------------------------------------------------|
| **God object**             | Struct avec trop de responsabilités (§4.2 `TypeMapper`)         |
| **God module**             | Fichier avec trop de responsabilités (§4.3 `structs.rs`)        |
| **Dispatch pur**           | Un match où chaque branche fait un seul appel (§8)              |
| **Dispatch impur**         | Un match avec de la logique inline                              |
| **Monolithe**              | Fichier > 500 lignes                                            |
| **Thème**                  | Une notion cohérente → un fichier dédié (§3.1)                  |
| **Hand-roll walker**       | Walker d'AST re-implémenté à la main au lieu de réutiliser `AstVisitor` |
| **Legacy cohabitant**      | Module marqué "sera supprimé" mais encore en production (§3.4) |
| **Primitive déplacée**     | Helper générique enfoui dans un module spécifique (§4.1)        |
| **Refonte inachevée**      | Deux structures parallèles pour la même chose (§3.2)            |

### F. Résumé des crates (après refonte)

| Crate          | Rôle                                             | Dépend de                                          |
|----------------|--------------------------------------------------|----------------------------------------------------|
| `axle_common`  | Types fondamentaux (Span, NodeId, ABI)           | —                                                  |
| `axle_lexer`   | Tokenisation                                     | `axle_common`                                      |
| `axle_ast`     | AST pur, visitor trait                           | `axle_common`                                      |
| `axle_parser`  | Tokens → AST                                     | `axle_common`, `axle_lexer`, `axle_ast`            |
| `axle_frontend`| Driver lex+parse+imports                         | `axle_common`, `axle_lexer`, `axle_parser`, `axle_ast` |
| `axle_hir`     | IR typé (contrat sema/codegen/memory)            | `axle_common`, `axle_ast` (pour spans)             |
| `axle_sema`    | AST → HIR, typecheck, name resolution            | `axle_common`, `axle_ast`, `axle_hir`              |
| `axle_memory`  | Analyse mémoire (CFG + 10 passes)                | `axle_common`, `axle_hir`                          |
| `axle_codegen` | HIR → LLVM IR → binaire                          | `axle_common`, `axle_hir`                          |
| `axle_runtime` | FFI Rust (runtime natif)                         | —                                                  |
| `axle_stdlib`  | .axle files                                      | —                                                  |
| `axle_cli`     | Pipeline, CLI                                    | tous                                               |

Comparaison :

- **Avant** : 9 crates avec des dépendances conceptuellement incorrectes
  (ast→lexer, sema→parser, codegen→sema).
- **Après** : 12 crates, DAG propre, chaque crate a une responsabilité unique
  et bien définie.

---

## Conclusion

L'architecture actuelle du projet Axle souffre de **trois maux structurels** :

1. **Hiérarchie incohérente** : certaines zones sont excellemment découpées
   (`pass2_resolution/`), d'autres sont des monolithes de 1000 lignes, et
   cette incohérence se retrouve dans **tous** les crates.
2. **Double-emploi architectural** : deux analyses mémoire parallèles
   (`pass5_ownership` vs `axle_safety/analysis`), deux implémentations du
   routing binaire (`type_inference/` vs `pass2_resolution/expr_binary_*`),
   quatre points d'entrée codegen pour la même tâche.
3. **Responsabilités mal placées** : primitives de basic-block dans `loops.rs`,
   parsing dans le sema, mangling dans `structs.rs`, transformations d'AST
   dans le type-check.

La proposition est simple : **un projet bien architecturé se caractérise par
une hiérarchie prévisible**. Pour trouver le code qui parse un `if`, on va
dans `parser/statements/if_stmt.rs`. Pour trouver la vérif de type d'un
`match`, on va dans `sema/pass2_typecheck/expr/match_expr.rs`. Pour trouver
l'émission LLVM d'un `while`, on va dans `codegen/emit/stmt/while_stmt.rs`.

Aujourd'hui on va dans :

- Parsing d'un `if` : 1000 lignes de `parser/statements/mod.rs`, ligne 100.
- Vérif d'un `match` : quelque part dans `pass2_resolution/expr_match.rs`,
  avec peut-être du code dupliqué dans `type_walk.rs`.
- Émission d'un `while` : dans `codegen/ir/loops.rs` à la ligne 21, au milieu
  d'un fichier de 771 lignes.

Le plan de migration (§11) est **incrémental**, **à risque nul** (phase A :
suppression de code mort), et **orthogonal** au travail de refonte
fondamentale (HIR) décrit dans le premier rapport. Les deux peuvent se
dérouler en parallèle.

Le secret de la stabilité d'un code est sa structure. Axle a les briques. Il
lui manque la discipline de les poser toutes de la même façon.

---

*Document produit le 17 avril 2026 — rapport d'architecture, de hiérarchie et
de responsabilités pour le projet Axle. Complémentaire au rapport
`AXLE_SEMA_CODEGEN_REARCHITECTURE.md`.*
