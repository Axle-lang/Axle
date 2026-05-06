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
6. [8 Règles Architecturales Inviolables](#6-8-règles-architecturales-inviolables)
7. [Règles de Qualité de Code](#8-règles-de-qualité-de-code)
8. [Conventions de Code Rust](#9-conventions-de-code-rust)
9. [Setup Initial](#10-setup-initial)
10. [CI/CD Basique](#11-cicd-basique)
11. [Critères de Validation](#12-critères-de-validation)

---

## 1. Identité du Langage

### Langage : **Axle**

| Propriété | Valeur |
|-----------|--------|
| **Nom** | Axle |
| **Extension de fichier** | `.axle` |
| **Paradigme** | Impératif, Orienté Objet, bas niveau optionnel |
| **Inspiration** | TypeScript (syntaxe, familiarité) + Java (OOP, exceptions, generics, modificateurs) |
| **Gestion mémoire** | Automatique (stack RAII) + manuelle optionnelle (malloc/free) |
| **Concurrence** | Thread pool natif (`spawn`) + Async/Await state machine |
| **Typage** | Statique, strict. Types toujours explicites sur les signatures et fields. |

---

### Syntaxe canonique — source de vérité absolue

La syntaxe d'Axle est **TypeScript-like** avec syntaxe de types bas-niveau.
Tout exemple de code dans TOUS les fichiers de spec doit respecter cette syntaxe.

#### Variables Locales

```axle
// Immuables (const)
const name: string = "Alice"
const count: i32 = 42

// Mutables (let)
let quantity: i32 = 5
let product: Product | null = null

// Modificateurs bas-niveau
let atomic counter: i64 = 0       // atomique local (thread-safe)
let volatile lastUpdate: i64 = 0  // volatile local (pas de cache CPU)
let shared data: ArrayList<i32> = new ArrayList<i32>()
```

#### Variables de Classe (Fields)

```axle
class User {
    // Fields immuables
    private final id: string
    
    // Fields mutables
    private name: string
    private age: i32
    
    // Constants statiques
    public static final VERSION: string = "1.0"
    
    // Modificateurs bas-niveau
    private volatile active: boolean
    private atomic requestCount: i64
    
    public constructor(id: string, name: string, age: i32) {
        this.id = id
        this.name = name
        this.age = age
    }
    
    public getId(): string { return this.id }
}
```

#### Fonctions

```axle
// Simple
public add(a: i32, b: i32): i32 {
    return a + b
}

// Avec exceptions
public readFile(path: string): string throws IOException {
    return FileSystem.read(path)
}

// Async/await (I/O-bound)
public async fetchUser(userId: i32): string throws IOException {
    const response: string = await http.get("/users/" + userId)
    return response
}

// Inline (optimisation)
public inline getId(): string {
    return this.id
}
```

**Ordre des modificateurs pour les fonctions** :
```
[visibilité] [static] [async] [inline] ReturnType name(params) [throws X] { }
```

#### Types Union (Nullable et Variants)

```axle
// Nullable
let user: User | null = findUser("123")
const name: string | null = null

// Union de types
let status: "PENDING" | "ACTIVE" | "DONE" = "PENDING"

// Type-narrowing
if (user != null) {
    user.getId()  // ✅ — compilateur sait que user != null ici
}

// Safe navigation
const id: string | null = user?.getId()
```

#### Boucles

```axle
// Range (indice numérique)
for (const i of [0..10]) { }

// Collection (for-each)
for (const task of tasks) { }
for (const name of names) { }

// While
while (true) { }

// Do-while
do { } while (condition)
```

#### Concurrence

```axle
// SPAWN — thread pool, CPU-bound, retourne Future<T>
const f: Future<i32> = spawn computePrimes(1000000)
const result: i32 = f.get()           // bloque
const r2: i32 = f.get(5000)           // avec timeout ms → throws TimeoutException

// ASYNC/AWAIT — state machine, I/O-bound, zéro thread OS
public async fetchData(url: string): string {
    const data: string = await http.get(url)
    return data
}

// Synchronized (mutual exclusion)
synchronized (this.lock) {
    this.value = this.value + 1
}

// RÈGLES STRICTES (erreurs de compilation) :
// spawn asyncFn()       → E0240
// await syncFn()        → E0241
// await Future<T>       → E0243
// AsyncFuture<T>.get()  → E0244
```

#### Ce qui n'existe PAS en Axle

```axle
var x = 42              // ❌ pas de var
let x = 42              // ❌ let doit avoir un type explicite : let x: i32 = 42
function foo() {}       // ❌ pas de keyword function
interface Foo {}        // ❌ interface doit être explicite : public interface Foo { }
type Alias = Number     // ❌ type alias rare, utiliser la syntaxe complète
i32, u8, f64            // ❌ pas de types Rust-style — utiliser i32, i64, f32, f64
type? x = null          // ❌ union doit être explicite : let x: Type | null = null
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

**Crate LLVM : `inkwell` v0.6 avec LLVM 18** (feature
`llvm18-1` ; version fixée, ne jamais changer).

```toml
# Workspace dependencies réelles (extrait Cargo.toml).
[workspace.dependencies]
inkwell    = { version = "0.6", features = ["llvm18-1"] }
logos      = "0.14"
clap       = { version = "4", features = ["derive"] }
serde      = { version = "1", features = ["derive"] }
colored    = "2"
thiserror  = "2"
bincode    = "1"
parking_lot = "0.12"
libc       = "0.2"
crossbeam-channel = "0.5"
# + dépendances LSP : tower-lsp, tokio, dashmap, ropey, tracing
# + dépendances proc-macro : quote, syn
```

> Pas de `ariadne` (le rendu utilise `axle_diagnostics` +
> `colored`), pas de `once_cell` (`std::sync::OnceLock` suffit),
> pas de `num_cpus` (`std::thread::available_parallelism`).

---

## 3. Dépendances & Outils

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
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18

# macOS
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)
```

---

## 4. Structure du Repository

```
axle/
├── .claude/
│   └── docs/
│       ├── 00-SETUP.md
│       ├── 01-LEXER.md
│       ├── 02-AST.md
│       ├── 03-PARSER.md
│       ├── 04-SEMA.md
│       ├── 05-SAFETY.md
│       ├── 06-CODEGEN.md
│       ├── 07-CLI-BUILD.md
│       ├── 08-STDLIB.md
│       ├── 09-MEMORY.md
│       └── specs/
│           ├── 10-ASYNC-AWAIT.md
│           ├── 11-LANGUAGE-DESIGN.md
│           ├── 12-TOOLING-LSP.md
│           ├── 13-ERROR-MESSAGES.md
│           └── 14-GPU.md
│
├── crates/
│   ├── axle_common/       # L1 — NodeId, AxleType, ABI, re-exports diagnostics
│   ├── axle_diagnostics/  # L1 — Span, SourceMap, Diagnostic, Severity, ErrorCode
│   ├── axle_ast/          # L1 — AST nodes (pur, zéro dépendance externe)
│   ├── axle_hir/          # L1 — HIR (intermediate representation)
│   ├── axle_lexer/        # L2 — Tokenizer (logos)
│   ├── axle_parser/       # L2 — Parser (recursive descent + Pratt)
│   ├── axle_sema/         # L2 — AST → HIR + ownership / exception / type / escape walkers
│   ├── axle_codegen/      # L3 — HIR → LLVM IR (inkwell) + émission binaire (lld)
│   ├── axle_runtime/      # L3 — Runtime C FFI (arena, refcount, mutex, exception, ffi)
│   ├── axle_stdlib/       # L3 — Stdlib (bitcode embedded + FFI native, .axle dans axle/)
│   ├── axle_stdlib_macros/# L3 — #[axle_native] proc-macro
│   ├── axle_cli/          # L4 — CLI (clap, pipeline orchestration)
│   └── axle_lsp/          # L4 — Language Server Protocol
│
├── tests/
│   └── samples/
│       ├── compile_pass/      # .axle qui DOIVENT compiler
│       ├── compile_fail/      # .axle qui DOIVENT échouer (avec message attendu)
│       ├── pending_features/  # samples bloqués sur une feature non landed
│       └── problems/          # repro minimaux pour bug-tracking
│
├── Cargo.toml
├── Cargo.lock
└── README.md
```

**Règle absolue : UN MODULE = UN CRATE.**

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
│  │  L2: Sema (axle_sema)             │  │
│  │  AST → HIR + ownership / exc /    │  │
│  │  type / escape analysis           │  │
│  │  Input : Program (AST)            │  │
│  │  Output: HirProgram               │  │
│  └───────────────────────────────────┘  │
│              ↓                           │
│  ┌───────────────────────────────────┐  │
│  │  L3: Codegen (axle_codegen)       │  │
│  │  HIR → LLVM IR (inkwell) → .o →   │  │
│  │  binaire (lld subprocess)         │  │
│  │  Input : HirProgram               │  │
│  │  Output: Fichier binaire natif    │  │
│  └───────────────────────────────────┘  │
└─────────────────────────────────────────┘

    COUCHES

L1 (Domaine — Types Purs, aucune dépendance externe)
├── axle_common      [NodeId, AxleType, ABI, contrats de phase ; re-exports diagnostics]
├── axle_diagnostics [Span, SourceMap, Diagnostic, Severity, ErrorCode]
├── axle_ast         [AST nodes, Visitor trait, BinaryOp, UnaryOp, etc.]
└── axle_hir         [HIR nodes, HirVisit/HirVisitMut, naming, stdlib_metadata]

L2 (Analyse — Passes compilateur, dépend de L1 uniquement)
├── axle_lexer    [Tokenization]
├── axle_parser   [Parsing → AST]
└── axle_sema     [AST → HIR, ownership/exception/type/escape checks]

L3 (Génération — Code & Infrastructure, dépend de L1+L2)
├── axle_codegen  [HIR → LLVM IR via inkwell + émission binaire]
├── axle_runtime  [Runtime Rust compilé en .a : arena, refcount, mutex, exception, ffi]
├── axle_stdlib   [Stdlib compilée en bitcode + FFI native]
└── axle_stdlib_macros  [#[axle_native] proc-macro]

L4 (Interface — CLI & Entrypoints, dépend de L1+L2+L3)
├── axle_cli      [CLI clap, pipeline orchestration, affichage erreurs]
└── axle_lsp      [Language Server Protocol — tower-lsp]
```

> **Retirés** : `axle_safety` / `axle_memory` — leurs 7 analyses étaient
> des stubs ; les vérifications de sûreté vivent maintenant dans
> `axle_sema` comme walkers `HirVisit`. Voir `09-MEMORY.md` et
> `05-SAFETY.md`.
>
> **Fusionné** : `axle_emit` — l'émission binaire est dans
> `axle_codegen::binary` (cf. `Compiler::compile_hir_to_binary`).
> Plus de crate séparée.

### Règles de Dépendance (Strictes)

```

### Couches

| Layer | Crates | Responsabilité |
|-------|--------|----------------|
| L1 — Domain | `axle_common`, `axle_ast`, `axle_hir` | Types partagés, AST + HIR nodes, ABI constants |
| L2 — Analysis | `axle_lexer`, `axle_parser`, `axle_sema` | Phases de compilation pures (AST → HIR) |
| L3 — Generation | `axle_codegen`, `axle_runtime`, `axle_stdlib`, `axle_stdlib_macros` | Codegen + runtime + stdlib embedded |
| L4 — Interface | `axle_cli` | Orchestration du pipeline |

---

## 6. 8 Règles Architecturales Inviolables

### R-01 : Pas de dépendances circulaires entre crates

```toml
# ✅ axle_parser/Cargo.toml
[dependencies]
axle_common = { path = "../axle_common" }
axle_ast    = { path = "../axle_ast" }
axle_lexer  = { path = "../axle_lexer" }

# ❌ JAMAIS — axle_parser ne dépend pas de axle_sema ou axle_codegen
```

### R-02 : Les crates L2 sont des fonctions pures

Aucune crate L2 ne doit :
- Faire de l'I/O disque ou réseau
- Avoir un état global mutable
- Appeler `std::process::exit()`

### R-03 : axle_common est l'unique source de vérité pour les types partagés

`HirProgram` (dans `axle_hir`), `AxleType` (dans `axle_ast`), `Span`, `NodeId`, `CompileError` (dans `axle_common`) — jamais dupliqués. Le wrapper `TypedProgram` a été retiré ; `analyze*` retourne `HirProgram` direct.

### R-04 : Les noms ABI sont des constantes dans axle_common::abi

```rust
// axle_common/src/abi.rs — TOUTES les constantes ici, nulle part ailleurs
pub const ABI_MALLOC:      &str = "__axle_malloc";
pub const ABI_FREE:        &str = "__axle_free";
pub const ABI_PRINT:       &str = "__axle_print";
pub const ABI_SPAWN:       &str = "__axle_spawn";
pub const ABI_FUTURE_GET:  &str = "__axle_future_get";
pub const ABI_MUTEX_LOCK:  &str = "__axle_mutex_lock";
pub const ABI_MUTEX_UNLOCK:&str = "__axle_mutex_unlock";
pub const ABI_RUNTIME_INIT:&str = "axle_runtime_init";
pub const ABI_RUNTIME_SHUTDOWN: &str = "axle_runtime_shutdown";
pub const ABI_ASYNC_WAKE:  &str = "__axle_async_wake";
```

### R-05 : La compilation IR → binaire est dans axle_codegen::binary (L3), pas dans axle_cli

```rust
// ❌ INTERDIT dans axle_cli
std::process::Command::new("llc").args([...]).status()?;

// ✅ CORRECT
axle_codegen::Compiler::new(name)
    .compile_hir_to_binary(&hir, &output_path)?;
```

### R-06 : axle_codegen dépend de axle_common et axle_hir, jamais de l'AST

```toml
# ✅ axle_codegen/Cargo.toml
[dependencies]
axle_common = { path = "../axle_common" }
axle_hir    = { path = "../axle_hir" }
inkwell     = { workspace = true }   # 0.6 / llvm18-1

# ❌ JAMAIS axle_ast, axle_sema, axle_parser, axle_lexer
```

### R-07 : Layer declaration obligatoire dans chaque lib.rs

```rust
//! Layer: L2 — Analysis
//! This crate implements the Axle parser.
//! Depends on: axle_common, axle_ast, axle_lexer
```

### R-08 : axle_runtime est une bibliothèque statique linkée, pas une dépendance Cargo

`axle_runtime` compile en `libaxle_runtime.a` et expose arena, refcount, mutex, exception, FFI. Aucune crate compilateur n'en dépend au build time — elle est linkée dans le binaire utilisateur via `axle_codegen::binary`.

---

## 8. Règles de Qualité de Code

### Error Handling

- ❌ JAMAIS `panic!()` en production (tests uniquement)
- ❌ JAMAIS `unwrap()` en production — utiliser `?` ou `.expect("message clair")`
- ✅ TOUJOURS `Result<T, Vec<CompileError>>` pour les fonctions de compilation
- ✅ Collecter TOUTES les erreurs avant de retourner (pas de fail-fast brutal)
- ✅ Chaque erreur inclut un `Span` + message actionnable

### Type Safety

- ✅ Newtype pour les IDs — `NodeId(u32)`, jamais `u32` nu
- ✅ `match` exhaustifs — pas de `_ => {}` prématuré
- ✅ Pas de valeurs magiques — toujours des `const` nommées

### Structure du Code

- ✅ Maximum 50 lignes par fonction
- ✅ Maximum 3 niveaux d'imbrication
- ✅ Single responsibility par fonction
- ✅ Early returns plutôt que if-let imbriqués

### Code Unsafe

- ✅ Tout bloc `unsafe` a un commentaire `// SAFETY: <raison précise>`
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
fn analyze(program: &Program) -> Result<HirProgram, Vec<SemanticError>>
fn parse_function_decl(&mut self) -> Result<FunctionDecl, ParseError>
fn compile_hir_to_binary(hir: &HirProgram, path: &Path) -> Result<(), Vec<CodegenError>>

// Constantes : SCREAMING_SNAKE_CASE
const MAX_FUNCTION_PARAMS: usize = 255;
const MAX_GENERIC_DEPTH:   usize = 8;

// Booléens : préfixes is/has/can/should
is_nullable, has_error, can_assign, should_defer
```

### Doc Comments obligatoires sur les fonctions publiques

```rust
/// Analyse sémantique d'un programme Axle.
///
/// # Arguments
/// * `program`      - AST brut produit par le parser
/// * `stdlib_decls` - Déclarations stdlib pré-parsées (fourni par axle_cli)
///
/// # Returns
/// `HirProgram` avec ses `HirExpr`/`HirStmt` typés.
///
/// # Errors
/// `Vec<SemanticError>` si le programme contient des erreurs.
/// Toutes les erreurs sont collectées avant de retourner.
pub fn analyze(
    program: &Program,
    stdlib_decls: &[Declaration],
) -> Result<HirProgram, Vec<SemanticError>> { ... }
```

---

## 10. Setup Initial

```bash
# 1. Installer Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable

# 2. Installer LLVM 18
# Ubuntu
sudo apt-get install -y llvm-18 llvm-18-dev lld-18 clang-18 build-essential pkg-config
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18

# macOS
brew install llvm@18
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)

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
          echo "LLVM_SYS_181_PREFIX=/usr/lib/llvm-18" >> $GITHUB_ENV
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
- [ ] Chaque `lib.rs` a un layer declaration en commentaire de module
- [ ] `axle_common/src/abi.rs` existe avec toutes les constantes ABI
- [ ] L'émission binaire (IR → .o → exécutable) vit dans `axle_codegen::binary`
- [ ] README.md explique l'architecture

---

**Syntaxe de référence** : `samples/task_manager.axle`
**Prochaine étape** → [01-LEXER.md](01-LEXER.md)

