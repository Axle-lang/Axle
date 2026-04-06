# 00 — SETUP PROJET & ARCHITECTURE GLOBALE

> **Destinataire** : Agent Claude Code
> **Objectif** : Initialiser le projet Axle compiler, choisir technos, structurer repo, configurer build system, et établir les règles architecturales inviolables.
> **Prérequis** : Aucun. C'est le point de départ.

---

## SOMMAIRE

1. [Identité du langage](#1-identité-du-langage)
2. [Choix du Langage d'implémentation](#2-choix-du-langage-dimplémentation)
3. [Dépendances & Outils](#3-dépendances--outils)
4. [Structure du Repository](#4-structure-du-repository)
5. [Architecture — Modèle en Couches (L1-L4)](#5-architecture--modèle-en-couches-l1-l4)
6. [8 RÈGLES ARCHITECTURALES INVIOLABLES](#6-8-règles-architecturales-inviolables)
7. [Violations Architecturales Détectées (S1-S2)](#7-violations-architecturales-détectées-s1-s2)
8. [Règles de Qualité de Code](#8-règles-de-qualité-de-code)
9. [Conventions de Code Rust](#9-conventions-de-code-rust)
10. [Setup Initial — Instructions](#10-setup-initial--instructions)
11. [CI/CD Basique](#11-cicd-basique)
12. [Critères de Validation](#12-critères-de-validation)

---

## 1. Identité du Langage

### Langage : **Axle**

| Propriété | Valeur |
|-----------|--------|
| **Nom** | Axle |
| **Extension de fichier** | `.axle` |
| **Paradigme** | Impératif, Orienté Objet, bas niveau optionnel |
| **Inspiration** | C++ (performance, pointeurs, RAII) + Java (OOP, exceptions, generics) + TypeScript (syntaxe moderne, nullable) |
| **Gestion mémoire** | Manuelle via `malloc`/`free` + auto-defer + RAII via destructeurs |
| **Concurrence** | Thread pool natif (`spawn`) + Async/Await state machine |
| **Typage** | Statique, strict, pas d'inférence de type (déclaration explicite obligatoire) |

### Philosophie du typage

- **Déclaration de variable** : `Type name = value;` — toujours explicite, pas de `var`, pas de `auto`
- **Types primitifs** : `int`, `long`, `short`, `float`, `double`, `boolean`, `char` (Java-style)
- **Pas de types Rust-style** : `i32`, `i64`, `u8`, etc. ne sont PAS des keywords. Ils peuvent exister comme alias dans la stdlib mais ne sont JAMAIS des tokens du lexer.
- **Nullable** : suffix `?` sur le type en paramètre. `User? user` signifie que `user` peut être `null`.
- **Primitifs non-nullables** : `int`, `long`, `short`, `float`, `double`, `boolean`, `char` ne peuvent JAMAIS être `null`.
- **`final`** : Keyword Java, variable assignée une seule fois (immutable binding).
- **`const`** : Constante compile-time (valeur littérale obligatoire).
- **null** : Type à part entière, distinct de tout autre type. Seules les variables déclarées avec `?` peuvent le recevoir.

### Syntaxe de déclaration (canonique, à suivre dans TOUS les fichiers)

```axle
// Variables
int x = 42;                         // mutable
final int MAX = 100;                 // immutable (ne peut être réassigné)
const double PI = 3.14159;          // compile-time constant
shared long counter = 0;            // accès thread-safe
atomic boolean flag = false;        // opérations atomiques
volatile int sensor = 0;            // pas d'optimisation CPU

// Fonctions
public void foo(User? user) {}      // user peut être null
public int add(int a, int b) {}     // a et b ne peuvent jamais être null
private boolean check(String? s) {} // s peut être null

// INTERDIT
var x = 42;          // ❌ pas de var
auto x = 42;         // ❌ pas de auto
x := 42;             // ❌ pas d'inférence
```

### Modèle de concurrence (distinction critique)

```axle
// SPAWN = Thread OS natif, pour travaux CPU-bound
// Retourne Future<T>
Future<int> future = spawn heavyCompute(data);
int result = future.get();          // Bloque jusqu'au résultat
int result2 = future.get(2000);     // Avec timeout en ms

// ASYNC/AWAIT = State machine, pour I/O-bound
// ZERO thread créé, multiplexé par l'event loop
async void fetchData() {
    String data = await http.get("url");
}

// RÈGLE : spawn ne peut PAS recevoir une fonction async
// RÈGLE : await ne peut PAS être utilisé dans une fonction sync
// RÈGLE : spawn asyncFn() → ERREUR de compilation
// RÈGLE : await syncFn() → ERREUR de compilation
```

---

## 2. Choix du Langage d'Implémentation

### Décision : Rust

| Critère | Rust | C++ | Go |
|---------|------|-----|----|
| Performance | ✅ | ✅ | ⚠️ |
| Memory Safety | ✅ | ❌ | ✅ (GC) |
| LLVM bindings | ✅ (inkwell) | ✅ | ❌ |
| Pattern matching | ✅ | ❌ | ❌ |
| Enums algébriques | ✅ | ❌ | ❌ |
| Écosystème | ✅ (cargo) | ⚠️ | ✅ |

**Crate LLVM : `inkwell` v0.5 avec LLVM 18** (version fixée, ne jamais changer).

```toml
[dependencies]
inkwell  = { version = "0.5", features = ["llvm18-0"] }
logos    = "0.14"    # Lexer generator (DFA, rapide)
ariadne  = "0.4"    # Messages d'erreur avec source context
clap     = { version = "4", features = ["derive"] }
serde    = { version = "1", features = ["derive"] }
serde_json = "1"
colored  = "2"      # Output coloré terminal
once_cell = "1"     # Lazy initialization
num_cpus = "1"      # Détection cores CPU (runtime)
```

---

## 3. Dépendances & Outils

### Système Requis

```bash
# Ubuntu/Debian
sudo apt-get install -y llvm-18 llvm-18-dev lld-18 clang-18 build-essential pkg-config

# macOS
brew install llvm@18

# Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable
```

### Variables d'Environnement

```bash
# Linux
export LLVM_SYS_180_PREFIX=/usr/lib/llvm-18

# macOS
export LLVM_SYS_180_PREFIX=$(brew --prefix llvm@18)
```

---

## 4. Structure du Repository

```
axle/
├── .claude/
│   └── docs/
│       ├── 00-SETUP.md              (ce fichier)
│       ├── 01-LEXER.md
│       ├── 02-AST.md
│       ├── 03-PARSER.md
│       ├── 04-SEMA.md
│       ├── 05-SAFETY.md
│       ├── 06-CODEGEN.md
│       ├── 07-CLI-BUILD.md
│       └── specs/
│           ├── 08-STDLIB.md
│           ├── 09-CONCURRENCY.md
│           └── 10-ASYNC-AWAIT.md
│
├── crates/
│   ├── axle_common/       # L1 — Types partagés (Span, NodeId, AxleType, contrats de phase)
│   ├── axle_ast/          # L1 — AST nodes (pur, zéro dépendance externe)
│   ├── axle_lexer/        # L2 — Tokenizer (logos)
│   ├── axle_parser/       # L2 — Parser (recursive descent + Pratt)
│   ├── axle_sema/         # L2 — Analyse sémantique (type checking, résolution noms)
│   ├── axle_safety/       # L2 — Safety analysis (memory, null, data race)
│   ├── axle_codegen/      # L3 — LLVM IR generation (inkwell)
│   ├── axle_emit/         # L3 — IR → binaire (llc + lld subprocess)
│   ├── axle_runtime/      # L3 — Runtime C FFI (thread pool, Future, allocator)
│   └── axle_cli/          # L4 — CLI interface (clap, pipeline orchestration)
│
├── stdlib/
│   └── std/
│       ├── collections.axle
│       ├── io.axle
│       ├── thread.axle
│       ├── http.axle
│       ├── json.axle
│       ├── crypto.axle
│       ├── datetime.axle
│       ├── database.axle
│       ├── ffi.axle
│       └── testing.axle
│
├── tests/
│   ├── compile_pass/      # .axle qui DOIVENT compiler
│   ├── compile_fail/      # .axle qui DOIVENT échouer (avec message attendu)
│   └── run_pass/          # .axle qui doivent compiler ET produire une sortie
│
├── samples/
│   ├── hello.axle
│   ├── http_server.axle
│   └── concurrency.axle
│
├── Cargo.toml             # Workspace root
├── Cargo.lock
└── README.md
```

### Règle Absolue : UN MODULE = UN CRATE

Chaque composant du compilateur est un crate Rust séparé. Cela permet :
- Compilation incrémentale (modifier le parser ne recompile pas le codegen)
- Tests isolés par module
- Remplacement facile d'un composant
- Violations architecturales détectables par Cargo.toml seul

---

## 5. Architecture — Modèle en Couches (L1-L4)

```
    PIPELINE DE COMPILATION
┌─────────────────────────────────────────┐
│  Source Code (.axle)                    │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L2: Lexer (axle_lexer)           │  │
│  │  Tokenization via logos DFA       │  │
│  │  Input : &str                     │  │
│  │  Output: Vec<SpannedToken>        │  │
│  └───────────────────────────────────┘  │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L2: Parser (axle_parser)         │  │
│  │  Recursive descent + Pratt        │  │
│  │  Input : Vec<SpannedToken>        │  │
│  │  Output: Program (AST)            │  │
│  └───────────────────────────────────┘  │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L2: Semantic (axle_sema)         │  │
│  │  Name resolution, type checking   │  │
│  │  Input : Program (AST)            │  │
│  │  Output: TypedProgram             │  │
│  └───────────────────────────────────┘  │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L2: Safety (axle_safety)         │  │
│  │  Memory safety, null safety       │  │
│  │  Input : TypedProgram             │  │
│  │  Output: SafeProgram              │  │
│  └───────────────────────────────────┘  │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L3: Codegen (axle_codegen)       │  │
│  │  LLVM IR generation (inkwell)     │  │
│  │  Input : SafeProgram              │  │
│  │  Output: inkwell::Module          │  │
│  └───────────────────────────────────┘  │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L3: Emit (axle_emit)             │  │
│  │  Module → .o → binary (lld)       │  │
│  │  Input : inkwell::Module          │  │
│  │  Output: Fichier binaire natif    │  │
│  └───────────────────────────────────┘  │
└─────────────────────────────────────────┘

    COUCHES
    
L1 (Domaine — Types Purs, aucune dépendance externe)
├── axle_common   [Span, NodeId, NodeKey, AxleType, contrats de phase, ABI names]
└── axle_ast      [AST nodes, Visitor trait, BinaryOp, UnaryOp, etc.]

L2 (Analyse — Passes compilateur, dépend de L1 uniquement)
├── axle_lexer    [Tokenization]
├── axle_parser   [Parsing → AST]
├── axle_sema     [Type checking, name resolution]
└── axle_safety   [Memory safety, null safety, data race]

L3 (Génération — Code & Infrastructure, dépend de L1+L2)
├── axle_codegen  [LLVM IR via inkwell]
├── axle_emit     [IR → objet → binaire, subprocess lld]
└── axle_runtime  [Runtime Rust compilé en .a, linké aux binaires Axle]

L4 (Interface — CLI & Entrypoints, dépend de L1+L2+L3)
└── axle_cli      [CLI clap, pipeline orchestration, affichage erreurs]
```

### Règles de Dépendance (Strictes)

```
L1 dépend de : Rien (seulement crates externes)
L2 dépend de : L1 uniquement
L3 dépend de : L1, L2
L4 dépend de : L1, L2, L3

JAMAIS :
L1 importe L2+              ❌
L2 importe L3+              ❌
L2 importe un peer L2       ❌  (axle_sema N'importe PAS axle_parser)
L3 importe L4               ❌
Un crate L2 importe un autre crate L2 (sauf si c'est axle_parser → axle_lexer pour les tokens)
```

**Exception autorisée** : `axle_parser` peut importer `axle_lexer` uniquement pour les types `SpannedToken` et `Token`. Le parser n'appelle PAS `tokenize()` — il reçoit les tokens via sa signature de fonction.

---

## 6. 8 RÈGLES ARCHITECTURALES INVIOLABLES

### R-01: Les contrats de phase vivent dans axle_common (L1)

Tout struct qui représente la **sortie** d'une phase ET l'**input** de la phase suivante vit dans `axle_common`.

```rust
// ✅ axle_common/src/phase_contracts.rs
pub struct TypedProgram {
    pub program: Program,
    pub type_map: HashMap<NodeKey, AxleType>,
}

pub struct SafeProgram {
    pub typed: TypedProgram,
    pub defers: Vec<DeferInstruction>,
}
```

### R-02: Une phase ne JAMAIS instancier les phases antérieures

```rust
// ❌ INTERDIT — axle_sema instanciant le lexer/parser
let tokens = axle_lexer::tokenize(&source)?;
let ast = axle_parser::parse(tokens)?;

// ✅ CORRECT — axle_cli fournit tout au pipeline
let tokens = axle_lexer::tokenize(&source)?;
let ast = axle_parser::parse(tokens)?;
let typed = axle_sema::analyze(&ast)?;
```

### R-03: I/O et side effects → L3 ou L4 uniquement

Les crates L2 (lexer, parser, sema, safety) sont des **fonctions pures** : même input → même output. Aucun accès disque, aucune variable d'environnement, aucun cache statique.

```rust
// ❌ INTERDIT dans axle_sema
let source = std::fs::read_to_string(&path)?;
let dir = std::env::var("AXLE_STDLIB_DIR")?;

// ✅ CORRECT : axle_cli charge les fichiers, axle_sema reçoit les ASTs
```

### R-04: Le contrat ABI axle_codegen ↔ axle_runtime est documenté dans axle_common

Toutes les fonctions runtime ont un nom canonique défini dans `axle_common/src/abi.rs`. Les deux crates importent ce fichier.

```rust
// axle_common/src/abi.rs
pub const ABI_MALLOC: &str   = "axle_malloc";
pub const ABI_FREE: &str     = "axle_free";
pub const ABI_PRINT: &str    = "__axle_print";
pub const ABI_SPAWN: &str    = "__axle_spawn";
pub const ABI_FUTURE_GET: &str    = "__axle_future_get";
pub const ABI_FUTURE_GET_TIMEOUT: &str = "__axle_future_get_timeout";
pub const ABI_FUTURE_THEN: &str   = "__axle_future_then";
pub const ABI_FUTURE_CATCH: &str  = "__axle_future_catch";
pub const ABI_FUTURE_FREE: &str   = "__axle_future_free";
pub const ABI_CHANNEL_NEW: &str   = "__axle_channel_new";
pub const ABI_CHANNEL_SEND: &str  = "__axle_channel_send";
pub const ABI_CHANNEL_RECV: &str  = "__axle_channel_recv";
pub const ABI_CHANNEL_CLOSE: &str = "__axle_channel_close";
pub const ABI_MUTEX_NEW: &str     = "__axle_mutex_new";
pub const ABI_MUTEX_LOCK: &str    = "__axle_mutex_lock";
pub const ABI_MUTEX_UNLOCK: &str  = "__axle_mutex_unlock";
pub const ABI_SLEEP: &str         = "__axle_sleep";
pub const ABI_NOW_MS: &str        = "__axle_now_ms";
// Async/await runtime
pub const ABI_ASYNC_SPAWN: &str   = "__axle_async_spawn";
pub const ABI_ASYNC_POLL: &str    = "__axle_async_poll";
pub const ABI_ASYNC_WAKE: &str    = "__axle_async_wake";
```

### R-05: La compilation IR → binaire est dans axle_emit (L3), pas dans axle_cli

```rust
// ❌ INTERDIT dans axle_cli
std::process::Command::new("llc").args([...]).status()?;

// ✅ CORRECT
axle_emit::ir_to_binary(&module, &output_path, &options)?;
```

### R-06: axle_codegen dépend uniquement de axle_common et axle_ast

```toml
# ✅ axle_codegen/Cargo.toml
[dependencies]
axle_common = { path = "../axle_common" }
axle_ast    = { path = "../axle_ast" }
inkwell     = { version = "0.5", features = ["llvm18-0"] }

# ❌ JAMAIS
# axle_sema = ...
# axle_parser = ...
```

### R-07: Layer declaration obligatoire dans lib.rs

```rust
//! Layer: L1 — Domain
//! This crate provides shared types and phase contracts for the Axle compiler.
//! Has no internal dependencies.
```

### R-08: axle_runtime a une responsabilité définie et testable

`axle_runtime` est la **bibliothèque statique** compilée en `libaxle_runtime.a` et linkée à chaque binaire Axle. Elle expose le thread pool, les Futures, les Channels, les Mutex, et les wrappers OS pour le système de fichiers et le réseau. Aucune autre crate n'en dépend au build time (linkage uniquement).

---

## 7. Violations Architecturales Détectées (S1-S2)

### [V-001] S1 — CRITICAL: axle_sema imports parser + lexer

**Fichier** : `crates/axle_sema/Cargo.toml`  
**Problème** : Dépendances production sur `axle_parser` et `axle_lexer` (peers L2)  
**Fix** : Supprimer le chargement runtime de la stdlib. La stdlib est fournie pré-parsée par `axle_cli`.

### [V-002] S1 — CRITICAL: axle_safety imports axle_sema

**Fichier** : `crates/axle_safety/Cargo.toml`  
**Problème** : Dépend de `axle_sema` pour `TypedProgram`  
**Fix** : `TypedProgram` et `SafeProgram` déplacés dans `axle_common`.

### [V-003] S1 — CRITICAL: axle_sema fait de l'I/O

**Fichier** : `crates/axle_sema/src/stdlib_loader.rs`  
**Problème** : Lit le disque, lit des variables d'environnement  
**Fix** : Supprimer. `axle_cli` charge et pre-parse la stdlib, injecte les déclarations.

### [V-004] S2 — ERROR: ABI axle_codegen ↔ axle_runtime non documenté

**Fix** : Créer `axle_common/src/abi.rs` avec toutes les constantes de noms.

### [V-005] S2 — ERROR: axle_cli/src/emit.rs est de l'infra L3 dans L4

**Fix** : Extraire vers `axle_emit` (L3).

### [V-006] S2 — ERROR: axle_codegen dépend de axle_sema

**Fix** : Supprimer. `TypedProgram` est dans `axle_common`, suffisant.

---

## 8. Règles de Qualité de Code

### Ownership & Borrowing

- ✅ `Clone` doit être justifié (commentaire obligatoire si non-trivial)
- ✅ Lifetimes explicites quand plusieurs refs en scope
- ✅ Immutable par défaut, `mut` seulement si nécessaire

### Error Handling

- ❌ JAMAIS `panic!()` en code de production (seulement tests)
- ❌ JAMAIS `unwrap()` en code de production (seulement tests et `expect` avec message clair)
- ✅ TOUJOURS `Result<T, Vec<CompileError>>` pour les fonctions de compilation
- ✅ Les erreurs incluent un `Span` + un message actionnable
- ✅ Collecter TOUTES les erreurs avant de retourner (pas de fail-fast brutal)

### Type Safety

- ✅ Newtype pour les IDs (`NodeId(u32)`, pas `u32` nu)
- ✅ `match` exhaustifs (pas de `_ => {}` prématuré)
- ✅ Pas de valeurs magiques (utiliser `const` nommées)

### Structure du Code

- ✅ Maximum 50 lignes par fonction
- ✅ Maximum 3 niveaux d'imbrication
- ✅ Single responsibility par fonction
- ✅ Early returns au lieu de if-let imbriqués

### Code Unsafe

- ✅ Tout bloc `unsafe` a un commentaire `// SAFETY: <raison précise des invariants>`
- ❌ Pas de `unsafe` sans justification documentée

---

## 9. Conventions de Code Rust

```rust
// Modules : snake_case
mod type_checker;

// Types : PascalCase
struct FunctionDecl { ... }
enum ExpressionKind { ... }

// Fonctions : snake_case, verbe en premier
fn check_types(program: &Program) -> Result<TypedProgram, Vec<CompileError>>
fn parse_function_decl(&mut self) -> Result<FunctionDecl, ParseError>
fn emit_binary(module: &Module, path: &Path) -> Result<(), EmitError>

// Constantes : SCREAMING_SNAKE_CASE
const MAX_FUNCTION_PARAMS: usize = 255;
const MAX_GENERIC_DEPTH: usize = 8;

// Booléens : préfixes is/has/can/should
is_nullable, has_error, can_assign, should_defer

// Layer declaration obligatoire dans chaque lib.rs :
//! Layer: L2 — Analysis
//! This crate implements [description].
//! Depends on: axle_common, axle_ast
```

### Doc Comments

```rust
/// Analyse sémantique d'un programme Axle.
///
/// Exécute 3 passes : résolution des noms, type checking,
/// vérification des exceptions checked.
///
/// # Arguments
/// * `program` - AST brut produit par le parser
/// * `stdlib_decls` - Déclarations de la stdlib pré-parsées (fourni par axle_cli)
///
/// # Returns
/// `TypedProgram` avec tous les types résolus sur chaque nœud.
///
/// # Errors
/// Retourne une liste de `SemanticError` si le programme contient des erreurs.
/// Les erreurs incluent toujours un `Span` et un message clair.
pub fn analyze(
    program: &Program,
    stdlib_decls: &[Declaration],
) -> Result<TypedProgram, Vec<SemanticError>> { ... }
```

---

## 10. Setup Initial — Instructions

```bash
# 1. Installer Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable

# 2. Installer LLVM 18
# Ubuntu
sudo apt-get install -y llvm-18 llvm-18-dev lld-18 clang-18 build-essential pkg-config
export LLVM_SYS_180_PREFIX=/usr/lib/llvm-18

# macOS
brew install llvm@18
export LLVM_SYS_180_PREFIX=$(brew --prefix llvm@18)

# 3. Clone et setup
git clone https://github.com/user/axle.git
cd axle
cargo build --workspace

# 4. Tests
cargo test --workspace

# 5. Compiler un exemple
cargo run -p axle_cli -- build samples/hello.axle -o hello
./hello
```

---

## 11. CI/CD Basique

```yaml
# .github/workflows/ci.yml
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v3
      - uses: actions-rs/toolchain@v1
        with: { toolchain: stable }
      - name: Install LLVM 18
        run: |
          sudo apt-get install -y llvm-18 llvm-18-dev lld-18 clang-18
          echo "LLVM_SYS_180_PREFIX=/usr/lib/llvm-18" >> $GITHUB_ENV
      - run: cargo build --workspace
      - run: cargo test --workspace
      - run: cargo clippy --workspace -- -D warnings
      - run: cargo fmt --check
      - name: Integration tests
        run: |
          cargo run -p axle_cli -- build samples/hello.axle -o /tmp/hello
          /tmp/hello
```

---

## 12. Critères de Validation

- [ ] Tous les crates compilent sans erreur (`cargo build --workspace`)
- [ ] `cargo test --workspace` : 100+ tests passent
- [ ] `cargo clippy --workspace -- -D warnings` : zéro warning
- [ ] `cargo fmt --check` : code formaté
- [ ] 8 règles architecturales documentées et respectées
- [ ] 6 violations tracées et corrigées (voir Section 7)
- [ ] Chaque `lib.rs` a un layer declaration en commentaire de module
- [ ] `axle_common/src/abi.rs` existe avec toutes les constantes ABI
- [ ] `axle_emit` existe comme crate L3 séparé
- [ ] README.md explique l'architecture

**Prochaine étape** → [01-LEXER.md](01-LEXER.md)

---

**Last Updated** : 2026-04-06
**Extension des fichiers source** : `.axle`
**Phases Complétées** : 00-07
**Tests Passants** : 127+ (4 échecs sema pré-existants)
**Violations Actives** : V-001 à V-006 (voir Section 7)
