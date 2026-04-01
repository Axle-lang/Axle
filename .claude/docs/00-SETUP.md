# 00 — SETUP PROJET & ARCHITECTURE GLOBALE

> **Destinataire** : Agent Claude Code
> **Objectif** : Initialiser le projet Nexus compiler, choisir les technos, structurer le repository, configurer le build system.
> **Prérequis** : Aucun. C'est le point de départ.

---

## SOMMAIRE

1. [Choix du langage d'implémentation](#1-choix-du-langage-dimplémentation)
2. [Dépendances & outils](#2-dépendances--outils)
3. [Structure du repository](#3-structure-du-repository)
4. [Architecture du compilateur](#4-architecture-du-compilateur)
5. [Convention de code](#5-conventions-de-code)
6. [Setup initial — Instructions pas à pas](#6-setup-initial--instructions-pas-à-pas)
7. [CI/CD basique](#7-cicd-basique)
8. [Critères de validation](#8-critères-de-validation)

---

## 1. Choix du Langage d'Implémentation

### Décision : Rust

**Pourquoi Rust pour écrire le compilateur Nexus :**

| Critère | Rust | C++ | Go | Raison |
|---------|------|-----|----|--------|
| Performance | ✅ | ✅ | ⚠️ | Le compilateur doit être rapide |
| Memory safety | ✅ | ❌ | ✅ (GC) | On ne veut pas de bugs dans le compilateur lui-même |
| LLVM bindings | ✅ (inkwell) | ✅ (natif) | ❌ | Critique — inkwell est mature et safe |
| Pattern matching | ✅ | ❌ | ❌ | Essentiel pour manipuler les AST |
| Enums algébriques | ✅ | ❌ | ❌ | Parfait pour les nœuds AST |
| Écosystème | ✅ (cargo) | ⚠️ (cmake) | ✅ | cargo simplifie tout |
| Claude Code connaît | ✅ | ✅ | ✅ | Très bien documenté |

### Crate principale : `inkwell`

`inkwell` est un wrapper safe autour de l'API C de LLVM. Il expose LLVM de manière idiomatique en Rust.

```toml
[dependencies]
inkwell = { version = "0.5", features = ["llvm18-0"] }
```

**Version LLVM fixée : LLVM 18.** Ne pas changer sans raison majeure.

### Autres crates à utiliser

```toml
[dependencies]
inkwell = { version = "0.5", features = ["llvm18-0"] }  # LLVM bindings
logos = "0.14"                    # Lexer generator (rapide, simple)
ariadne = "0.4"                   # Messages d'erreur élégants
clap = { version = "4", features = ["derive"] }  # CLI
serde = { version = "1", features = ["derive"] }  # Sérialisation (configs)
serde_json = "1"                  # JSON
colored = "2"                     # Output coloré terminal

[dev-dependencies]
insta = "1"                       # Snapshot testing
criterion = "0.5"                 # Benchmarks
```

---

## 2. Dépendances & Outils

### Système requis

```bash
# Ubuntu/Debian
sudo apt-get install -y \
    llvm-18 llvm-18-dev \
    lld-18 \
    clang-18 \
    build-essential \
    pkg-config

# macOS
brew install llvm@18

# Rust toolchain
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable
```

### Variables d'environnement

```bash
# Linux
export LLVM_SYS_180_PREFIX=/usr/lib/llvm-18

# macOS
export LLVM_SYS_180_PREFIX=$(brew --prefix llvm@18)
```

---

## 3. Structure du Repository

```
nexus/
├── Cargo.toml                    # Workspace root
├── Cargo.lock
├── README.md
├── docs/                         # Specs du langage (les .MD existants)
│   ├── 01-SYNTAX.md
│   ├── 02-MEMORY.md
│   └── ...
├── tech-docs/                    # Docs techniques (ces fichiers)
│   ├── 00-SETUP.md
│   ├── 01-LEXER.md
│   └── ...
│
├── crates/                       # Modules du compilateur
│   ├── nexus_lexer/              # Tokenizer
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── token.rs          # Enum Token
│   │   │   └── lexer.rs          # Logique de lexing
│   │   └── tests/
│   │
│   ├── nexus_parser/             # Parser → AST
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── ast.rs            # Structures AST
│   │   │   ├── parser.rs         # Recursive descent parser
│   │   │   └── error.rs          # Parse errors
│   │   └── tests/
│   │
│   ├── nexus_ast/                # Définitions AST partagées
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── nodes.rs          # Tous les nœuds AST
│   │       ├── types.rs          # Représentation des types
│   │       ├── span.rs           # Position dans le source
│   │       └── visitor.rs        # Pattern visitor pour traverser l'AST
│   │
│   ├── nexus_sema/               # Analyse sémantique
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── scope.rs          # Table des symboles, scopes
│   │   │   ├── type_checker.rs   # Vérification des types
│   │   │   ├── type_inference.rs # Inférence de types
│   │   │   ├── exception_checker.rs # Vérif exceptions checked
│   │   │   └── resolver.rs       # Résolution des noms
│   │   └── tests/
│   │
│   ├── nexus_safety/             # Analyses de memory safety
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── auto_defer.rs     # Analyse auto-defer
│   │   │   ├── escape.rs         # Escape analysis
│   │   │   ├── use_after_free.rs # Détection UAF
│   │   │   ├── double_free.rs    # Détection double-free
│   │   │   ├── null_safety.rs    # Null flow analysis
│   │   │   ├── bounds_check.rs   # Bounds checking statique
│   │   │   └── data_race.rs      # Détection data races (shared sans lock)
│   │   └── tests/
│   │
│   ├── nexus_codegen/            # Génération LLVM IR
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── codegen.rs        # Codegen principal
│   │   │   ├── types.rs          # Mapping types Nexus → LLVM
│   │   │   ├── functions.rs      # Codegen fonctions
│   │   │   ├── expressions.rs    # Codegen expressions
│   │   │   ├── statements.rs     # Codegen statements
│   │   │   ├── memory.rs         # malloc/free/defer codegen
│   │   │   ├── strings.rs        # String handling
│   │   │   └── intrinsics.rs     # Fonctions built-in
│   │   └── tests/
│   │
│   ├── nexus_runtime/            # Runtime library (linked au binaire)
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── thread_pool.rs    # Pool de threads pour spawn
│   │   │   ├── future.rs         # Future<T> implementation
│   │   │   ├── channel.rs        # Channel<T>
│   │   │   ├── mutex.rs          # Mutex wrapper
│   │   │   └── allocator.rs      # Allocateur mémoire (optionnel)
│   │   └── tests/
│   │
│   ├── nexus_stdlib/             # Bibliothèque standard
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── collections/      # ArrayList, HashMap
│   │       ├── io/               # File I/O
│   │       ├── http/             # HTTP server/client
│   │       ├── thread/           # Thread, Mutex, Channel exports
│   │       ├── memory/           # malloc, free, memcpy exports
│   │       ├── json/             # JSON parse/stringify
│   │       └── crypto/           # Hash, random
│   │
│   └── nexus_cli/                # Binary principal (nexus build/run)
│       ├── Cargo.toml
│       └── src/
│           └── main.rs
│
├── stdlib/                       # Fichiers .nx de la stdlib (écrits en Nexus)
│   ├── std/
│   │   ├── collections.nx
│   │   ├── io.nx
│   │   └── ...
│
├── tests/                        # Tests end-to-end
│   ├── compile_pass/             # Programmes qui doivent compiler
│   ├── compile_fail/             # Programmes qui doivent échouer
│   ├── run_pass/                 # Programmes qui doivent s'exécuter correctement
│   └── benchmarks/               # Programmes de benchmark
│
└── examples/                     # Exemples de programmes Nexus
    ├── hello.nx
    ├── fibonacci.nx
    └── http_server.nx
```

### Règle absolue : UN MODULE = UN CRATE

Chaque composant du compilateur est un crate Rust séparé. Cela permet :
- À Claude Code de travailler sur un module sans toucher aux autres
- Des temps de compilation incrémentale rapides
- Des tests isolés par module
- Un remplacement facile d'un module

### Cargo.toml workspace

```toml
[workspace]
resolver = "2"
members = [
    "crates/nexus_lexer",
    "crates/nexus_parser",
    "crates/nexus_ast",
    "crates/nexus_sema",
    "crates/nexus_safety",
    "crates/nexus_codegen",
    "crates/nexus_runtime",
    "crates/nexus_stdlib",
    "crates/nexus_cli",
]

[workspace.dependencies]
inkwell = { version = "0.5", features = ["llvm18-0"] }
logos = "0.14"
ariadne = "0.4"
```

---

## 4. Architecture du Compilateur

### Pipeline complète

```
                    TON CODE (frontend)
┌──────────────────────────────────────────────────────┐
│                                                      │
│  Source (.nx)                                         │
│      │                                               │
│      ▼                                               │
│  ┌─────────┐   tokens    ┌──────────┐   AST brut    │
│  │  Lexer  │ ──────────► │  Parser  │ ────────────►  │
│  └─────────┘             └──────────┘                │
│      nexus_lexer             nexus_parser            │
│                                                      │
│      ▼                                               │
│  ┌──────────────────┐   AST annoté                   │
│  │  Analyse Séma.   │ ────────────►                  │
│  │  - Type check    │                                │
│  │  - Résolution    │                                │
│  │  - Exceptions    │                                │
│  └──────────────────┘                                │
│      nexus_sema                                      │
│                                                      │
│      ▼                                               │
│  ┌──────────────────┐   AST vérifié                  │
│  │  Memory Safety   │ ────────────►                  │
│  │  - Auto-defer    │                                │
│  │  - UAF/DF detect │                                │
│  │  - Null safety   │                                │
│  │  - Data races    │                                │
│  └──────────────────┘                                │
│      nexus_safety                                    │
│                                                      │
│      ▼                                               │
│  ┌──────────────────┐                                │
│  │  Codegen LLVM IR │                                │
│  └──────────────────┘                                │
│      nexus_codegen                                   │
│                                                      │
└──────────────────────�────────────────────────────────┘
                    │
                    ▼  LLVM IR
            ┌───────────────┐
            │     LLVM      │  ← Pas ton code
            │  Optimizer    │
            │  + Backend    │
            └───────────────┘
                    │
                    ▼
              Binaire natif (.exe / ELF)
```

### Flux de données entre modules

```
nexus_lexer     → Vec<Token>         → nexus_parser
nexus_parser    → ast::Program       → nexus_sema
nexus_sema      → typed::Program     → nexus_safety
nexus_safety    → safe::Program      → nexus_codegen
nexus_codegen   → LLVM Module        → LLVM (compile)
```

Chaque passage d'un module au suivant produit une **nouvelle structure de données**. On ne mute jamais l'AST en place — on transforme.

---

## 5. Conventions de Code

### Nommage

```rust
// Modules : snake_case
mod type_checker;
mod auto_defer;

// Types : PascalCase
struct FunctionDecl { ... }
enum Expression { ... }
enum Type { ... }

// Fonctions : snake_case
fn check_types(program: &Program) -> Result<TypedProgram, Vec<Error>>
fn generate_llvm_ir(program: &SafeProgram) -> Module

// Constants : SCREAMING_SNAKE_CASE
const MAX_FUNCTION_PARAMS: usize = 255;
```

### Gestion d'erreurs du compilateur

```rust
// Chaque module retourne Result<Output, Vec<CompileError>>
// JAMAIS de panic!() sauf bug interne

#[derive(Debug, Clone)]
pub struct CompileError {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Span,           // Position dans le source
    pub hint: Option<String>, // Suggestion de fix
}

#[derive(Debug, Clone)]
pub struct Span {
    pub file: String,
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, Copy)]
pub struct Position {
    pub line: u32,   // 1-indexed
    pub column: u32, // 1-indexed
    pub offset: u32, // byte offset
}
```

### Tests

```rust
// Chaque module a ses tests unitaires dans tests/
// Convention de nommage :
#[test]
fn test_parse_function_declaration() { ... }

#[test]
fn test_type_check_mismatched_types() { ... }

#[test]
fn test_auto_defer_local_malloc() { ... }

// Tests d'intégration dans tests/ à la racine
// Fichiers .nx dans tests/compile_pass/ et tests/compile_fail/
```

### Documentation

```rust
/// Chaque fonction publique DOIT avoir un doc comment.
/// Le format est :
/// 
/// # Description courte
///
/// Description détaillée si nécessaire.
///
/// # Arguments
/// * `param` - Description
///
/// # Returns
/// Description du retour
///
/// # Errors
/// Quand et pourquoi cette fonction peut échouer
pub fn check_types(program: &Program) -> Result<TypedProgram, Vec<CompileError>> {
    // ...
}
```

---

## 6. Setup Initial — Instructions Pas à Pas

### Étape 1 : Créer le workspace

```bash
mkdir nexus && cd nexus
cargo init --name nexus_cli crates/nexus_cli

# Créer chaque crate
for crate in nexus_lexer nexus_parser nexus_ast nexus_sema nexus_safety nexus_codegen nexus_runtime nexus_stdlib; do
    cargo init --lib "crates/$crate"
done
```

### Étape 2 : Configurer le workspace Cargo.toml

```toml
[workspace]
resolver = "2"
members = [
    "crates/nexus_lexer",
    "crates/nexus_parser",
    "crates/nexus_ast",
    "crates/nexus_sema",
    "crates/nexus_safety",
    "crates/nexus_codegen",
    "crates/nexus_runtime",
    "crates/nexus_stdlib",
    "crates/nexus_cli",
]

[workspace.dependencies]
inkwell = { version = "0.5", features = ["llvm18-0"] }
logos = "0.14"
ariadne = "0.4"
clap = { version = "4", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
colored = "2"
thiserror = "2"
```

### Étape 3 : Configurer les dépendances inter-crates

```toml
# crates/nexus_parser/Cargo.toml
[dependencies]
nexus_lexer = { path = "../nexus_lexer" }
nexus_ast = { path = "../nexus_ast" }

# crates/nexus_sema/Cargo.toml
[dependencies]
nexus_ast = { path = "../nexus_ast" }

# crates/nexus_safety/Cargo.toml
[dependencies]
nexus_ast = { path = "../nexus_ast" }

# crates/nexus_codegen/Cargo.toml
[dependencies]
nexus_ast = { path = "../nexus_ast" }
inkwell.workspace = true

# crates/nexus_cli/Cargo.toml
[dependencies]
nexus_lexer = { path = "../nexus_lexer" }
nexus_parser = { path = "../nexus_parser" }
nexus_ast = { path = "../nexus_ast" }
nexus_sema = { path = "../nexus_sema" }
nexus_safety = { path = "../nexus_safety" }
nexus_codegen = { path = "../nexus_codegen" }
clap.workspace = true
colored.workspace = true
```

### Étape 4 : Vérifier que LLVM fonctionne

```rust
// crates/nexus_codegen/src/lib.rs — test initial
#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    #[test]
    fn test_llvm_basic() {
        let context = Context::create();
        let module = context.create_module("test");
        let builder = context.create_builder();

        // Créer une fonction main() -> i32
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let function = module.add_function("main", fn_type, None);
        let entry = context.append_basic_block(function, "entry");
        builder.position_at_end(entry);
        builder.build_return(Some(&i32_type.const_int(0, false))).unwrap();

        // Vérifier que le module est valide
        assert!(module.verify().is_ok());
    }
}
```

```bash
cargo test -p nexus_codegen
# Doit passer. Si ça échoue → problème LLVM.
```

### Étape 5 : Créer le squelette CLI

```rust
// crates/nexus_cli/src/main.rs
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "nexus")]
#[command(about = "The Nexus programming language compiler")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Compile a Nexus source file
    Build {
        /// Input source file
        input: String,
        /// Output binary name
        #[arg(short, long, default_value = "a.out")]
        output: String,
        /// Enable optimizations
        #[arg(long)]
        optimize: bool,
    },
    /// Compile and run a Nexus source file
    Run {
        /// Input source file
        input: String,
    },
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Commands::Build { input, output, optimize } => {
            println!("Building {} -> {} (optimize: {})", input, output, optimize);
            // TODO: appeler la pipeline
        }
        Commands::Run { input } => {
            println!("Running {}", input);
            // TODO: build + execute
        }
    }
}
```

### Étape 6 : Créer les dossiers de tests

```bash
mkdir -p tests/compile_pass tests/compile_fail tests/run_pass examples

# Premier programme de test
cat > examples/hello.nx << 'EOF'
function main() : void {
    print("Hello, Nexus!");
}
EOF

cat > tests/compile_pass/variables.nx << 'EOF'
function main() : void {
    var x: i32 = 42;
    var name: string = "test";
    immut PI: f64 = 3.14;
}
EOF

cat > tests/compile_fail/type_mismatch.nx << 'EOF'
function main() : void {
    var x: i32 = "hello"; // ❌ Type mismatch
}
EOF
```

### Étape 7 : Vérifier le build complet

```bash
cargo build --workspace
cargo test --workspace
```

---

## 7. CI/CD Basique

### GitHub Actions

```yaml
# .github/workflows/ci.yml
name: CI
on: [push, pull_request]

jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - name: Install LLVM 18
        run: |
          wget https://apt.llvm.org/llvm.sh
          chmod +x llvm.sh
          sudo ./llvm.sh 18
          echo "LLVM_SYS_180_PREFIX=/usr/lib/llvm-18" >> $GITHUB_ENV
      - run: cargo build --workspace
      - run: cargo test --workspace
      - run: cargo clippy --workspace -- -D warnings
```

---

## 8. Critères de Validation

### Cette phase est terminée quand :

- [ ] `cargo build --workspace` compile sans erreur
- [ ] `cargo test --workspace` passe (test LLVM basique)
- [ ] `nexus build examples/hello.nx` affiche le message placeholder
- [ ] Chaque crate a son `lib.rs` avec au moins un type/fonction publique
- [ ] Le test LLVM basique (créer un module, une fonction, vérifier) passe
- [ ] La structure de dossiers est complète
- [ ] `.github/workflows/ci.yml` est en place

### Prochaine étape → `01-LEXER.md`
