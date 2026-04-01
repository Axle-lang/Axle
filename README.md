# Axle Programming Language Compiler

A modern, statically-typed programming language compiler written in Rust with LLVM backend. Designed for safety, performance, and expressiveness.

## Project Status

**Phase**: Initial Setup ✅  
**Phase**: Lexer → Parser → Semantic Analysis → Codegen (In Progress)

See [.claude/docs/README.md](.claude/docs/README.md) for the implementation roadmap.

## Quick Start

### Prerequisites

- **Rust**: `rustup install stable` → https://rustup.rs/
- **LLVM 18**: See platform-specific setup below
- **C++ Build Tools**: Required for linking

### Platform Setup

- **Linux/Ubuntu**: See `.claude/docs/00-SETUP.md` section 2
- **macOS**: `brew install llvm@18 && export LLVM_SYS_180_PREFIX=$(brew --prefix llvm@18)`
- **Windows**: See [SETUP-WINDOWS.md](SETUP-WINDOWS.md)

### Build & Test

```bash
# Build entire workspace
cargo build --workspace

# Run all tests
cargo test --workspace

# Build with optimizations
cargo build --release --workspace

# Check code without building
cargo check --workspace

# Lint
cargo clippy --workspace -- -D warnings

# Format
cargo fmt

# Build a single crate
cargo build -p axle_lexer
```

## Project Structure

```
axle/
├── .claude/docs/           Technical specifications (16 modules)
├── agents/                 Code review agents (@reviewer, @coherence)
├── rules/                  Code quality guidelines
├── crates/                 Compiler implementation
│   ├── axle_lexer/        Tokenizer
│   ├── axle_parser/       Parser
│   ├── axle_ast/          AST definitions
│   ├── axle_sema/         Semantic analysis
│   ├── axle_safety/       Memory safety checks
│   ├── axle_codegen/      LLVM IR generation
│   ├── axle_runtime/      Runtime library
│   ├── axle_stdlib/       Standard library
│   └── axle_cli/          Main CLI binary
├── tests/                  End-to-end tests
│   ├── compile_pass/      Programs that should compile
│   ├── compile_fail/      Programs that should fail
│   └── run_pass/          Programs that should run correctly
├── examples/              Example programs
└── Cargo.toml             Workspace configuration
```

## Architecture

### Compilation Pipeline

```
Source Code (.nx)
    ↓
[Lexer]      → Vec<Token>
    ↓
[Parser]     → AST
    ↓
[Semantic]   → Typed AST
    ↓
[Safety]     → Safe AST
    ↓
[Codegen]    → LLVM IR
    ↓
[LLVM]       → Binary
```

### Module Organization

- **Layer 1 (Domain)**: `axle_ast` — Pure data structures
- **Layer 2 (Analysis)**: `axle_lexer`, `axle_parser`, `axle_sema`, `axle_safety` — Analysis passes
- **Layer 3 (Generation)**: `axle_codegen`, `axle_runtime`, `axle_stdlib` — Code generation & runtime
- **Layer 4 (Interface)**: `axle_cli` — User-facing CLI

Each crate is independent and can be tested in isolation.

## Development Workflow

### 1. Read the Specification

Each compiler phase has a detailed spec in `.claude/docs/`:

```bash
# To start the lexer:
cat .claude/docs/01-LEXER.md

# To understand the parser:
cat .claude/docs/03-PARSER.md
```

### 2. Code with Tests

Write tests as you code. Each feature should have a corresponding test:

```rust
#[test]
fn test_parse_function_declaration() {
    let tokens = vec![Token::Function, Token::Identifier("main".to_string())];
    let mut parser = Parser::new(tokens);
    let ast = parser.parse().unwrap();
    assert!(matches!(ast.declarations[0], Declaration::Function(_)));
}
```

### 3. Validate with Checklist

Each spec includes validation criteria. Don't move to the next phase until all are met.

### 4. Use Code Review Agents

Request review from specialized agents:

```bash
# Quality & security review
@reviewer on crates/axle_lexer/src/

# Architecture audit
@coherence on the entire codebase
```

See `agents/reviewer.md` and `agents/coherence.md` for details.

## Key Principles

### Error Handling
- ❌ Never use `panic!()` in compiler code
- ✅ Always return `Result<T, Vec<CompileError>>`
- Every error includes source location (`Span`) and fix suggestion

### Code Quality
- Functions under 40 lines
- No nesting deeper than 3 levels
- Exhaustive pattern matching
- Doc comments on all public items

### Type Safety
- Newtype wrappers for IDs (`TypeId`, not raw `u64`)
- Exhaustive `match` expressions
- No `unwrap()` outside tests

### Testing
- Unit tests in each crate
- Integration tests in `tests/`
- Example programs in `examples/`
- Snapshot testing with `insta`

## Key Dependencies

| Crate | Purpose | Version |
|-------|---------|---------|
| `inkwell` | LLVM bindings | 0.5 (LLVM 18) |
| `logos` | Lexer generator | 0.14 |
| `ariadne` | Error messages | 0.4 |
| `clap` | CLI parsing | 4.0 |
| `serde` | Serialization | 1.0 |
| `colored` | Terminal colors | 2.0 |

## Implementation Phases

1. ✅ **SETUP** — Workspace, Rust/LLVM config, project structure
2. ⏳ **LEXER** — Tokenizer (logos-based)
3. ⏳ **AST** — Syntax tree nodes + visitor pattern
4. ⏳ **PARSER** — Recursive descent parser
5. ⏳ **SEMANTIC** — Type checking, name resolution
6. ⏳ **SAFETY** — Memory safety analysis
7. ⏳ **CODEGEN** — LLVM IR generation
8. ⏳ **CONCURRENCY** — spawn, Future, channels
9. ⏳ **STDLIB** — Standard library
10. ⏳ **TOOLING** — LSP, IDE integration
11. ⏳ **CLI** — Build system, imports
12. ⏳ **TESTS** — E2E tests, CI/CD
13. ⏳ **EXCEPTIONS** — Throw/catch codegen
14. ⏳ **STRINGS** — String runtime
15. ⏳ **GENERICS** — Monomorphization
16. ⏳ **ERROR-UX** — Error messages catalog

Estimated total: **6-12 months** with full-time development.

## Language Features (Roadmap)

### Core
- [x] Variables (var/immut)
- [x] Functions
- [x] Structs
- [ ] Interfaces/traits
- [ ] Pattern matching

### Type System
- [ ] Generic types
- [ ] Nullable types (?)
- [ ] Union types
- [ ] Type inference

### Memory Safety
- [ ] Automatic reference counting (Axle smart pointers)
- [ ] Borrow checker (optional, for unsafe code)
- [ ] Auto-defer cleanup
- [ ] Null safety

### Concurrency
- [ ] Goroutine-like `spawn()`
- [ ] Channels for communication
- [ ] Future/async-await
- [ ] Mutex/locks

### Standard Library
- [ ] Collections (ArrayList, HashMap, Set)
- [ ] File I/O
- [ ] JSON parsing
- [ ] HTTP client/server
- [ ] Crypto utilities

## Contributing

This project follows strict architectural guidelines:

1. **Always read the spec** in `.claude/docs/NN-MODULE.md` before coding
2. **One feature = one test**
3. **No panic!()** — use `Result<T, E>`
4. **Validate with agents** — @reviewer, @coherence
5. **Follow the implementation order** — don't skip phases

## Code Quality Checklist

Before submitting:

- [ ] `cargo fmt` passes
- [ ] `cargo clippy -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] All tests have meaningful assertions
- [ ] No `unwrap()` outside tests
- [ ] All public functions have doc comments
- [ ] Error messages are actionable

## CI/CD

Automated checks on every push (see `.github/workflows/ci.yml`):

- ✅ Compilation on Linux, macOS, Windows
- ✅ Unit tests + doc tests
- ✅ Clippy linting
- ✅ Format checking

## Troubleshooting

### Build fails with LLVM not found
Set the environment variable:
```bash
# Linux
export LLVM_SYS_180_PREFIX=/usr/lib/llvm-18

# macOS
export LLVM_SYS_180_PREFIX=$(brew --prefix llvm@18)

# Windows
See SETUP-WINDOWS.md
```

### Tests fail with "linker" errors
Ensure C++ build tools are installed:
- **Linux**: `sudo apt-get install build-essential`
- **macOS**: `xcode-select --install`
- **Windows**: See SETUP-WINDOWS.md

### Slow incremental builds
Compilation is slow on first build due to LLVM. Subsequent builds are faster.
Use `cargo check` instead of `cargo build` for quick validation.

## Documentation

- **Language Syntax**: See docs/
- **Technical Specs**: See .claude/docs/
- **Code Quality**: See rules/
- **Code Review**: See agents/

## License

MIT License — See LICENSE file

## Contact

For issues or questions:
- Check [.claude/docs/README.md](.claude/docs/README.md) first
- Open an issue on GitHub
- See CLAUDE.md for development guidelines
