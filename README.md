# Axle Programming Language Compiler

A modern, statically-typed programming language compiler written in Rust with LLVM backend. Designed for safety, performance, and expressiveness.

## Project Status

**Phases Complete**: 00-05 (Setup, Lexer, AST, Parser, Semantic, Safety) ✅  
**Tests Passing**: 381/381 (100%) ✅  
**Lines of Code**: ~7,300 LOC across 6 phases  
**Next Phase**: 06-CODEGEN (LLVM IR generation) — Ready to start  

See [IMPLEMENTATION_STATUS.md](IMPLEMENTATION_STATUS.md) for detailed phase status.  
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
├── .claude/docs/           Technical specifications (17 modules, 00-16)
├── agents/                 Code review agents (@reviewer, @coherence)
├── rules/                  Code quality guidelines
├── crates/                 Compiler implementation (6 complete, 9 pending)
│   ├── axle_lexer/        ✅ Phase 01 — Tokenizer (13 tests)
│   ├── axle_ast/          ✅ Phase 02 — AST definitions (97 tests)
│   ├── axle_parser/       ✅ Phase 03 — Parser (44 tests)
│   ├── axle_sema/         ✅ Phase 04 — Semantic analysis (90 tests)
│   ├── axle_safety/       ✅ Phase 05 — Memory safety (137 tests)
│   ├── axle_codegen/      ⏳ Phase 06 — LLVM IR generation
│   ├── axle_runtime/      ⏳ Phase 07 — Runtime library
│   ├── axle_stdlib/       ⏳ Phase 08 — Standard library
│   └── axle_cli/          ⏳ Phase 10 — Main CLI binary
├── tests/                  End-to-end tests (Phase 11)
│   ├── compile_pass/      Programs that should compile
│   ├── compile_fail/      Programs that should fail
│   └── run_pass/          Programs that should run correctly
├── examples/              Example programs
├── IMPLEMENTATION_STATUS.md        Current phase status
├── DOCUMENTATION_VERIFICATION.md   Verification checklist
├── PHASE_05_SUMMARY.md            Phase 05 completion summary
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

### ✅ Completed (6 phases, 381 tests passing)
1. ✅ **SETUP** — Workspace, Rust/LLVM config, project structure
2. ✅ **LEXER** — Tokenizer (logos-based, 13 tests)
3. ✅ **AST** — Syntax tree nodes + visitor pattern (97 tests)
4. ✅ **PARSER** — Recursive descent parser (44 tests)
5. ✅ **SEMANTIC** — Type checking, name resolution (90 tests)
6. ✅ **SAFETY** — Memory safety analysis (137 tests)

### ⏳ Pending (11 phases, dependencies satisfied)
7. ⏳ **CODEGEN** — LLVM IR generation (3-4 weeks) — READY TO START
8. ⏳ **CONCURRENCY** — spawn, Future, channels
9. ⏳ **STDLIB** — Standard library
10. ⏳ **TOOLING** — LSP, IDE integration
11. ⏳ **CLI** — Build system, imports
12. ⏳ **EXCEPTIONS** — Throw/catch codegen
13. ⏳ **STRINGS** — String runtime
14. ⏳ **GENERICS** — Monomorphization
15. ⏳ **ERROR-UX** — Error messages catalog
16. ⏳ **ANNOTATIONS** — Runtime annotations, reflection, function refs
17. 🟡 **TESTS** — E2E tests, CI/CD (continuous)

**Total**: 17 phases, ~6-12 months estimated with full-time development.

## Language Features (Roadmap)

### Core (Phases 1-5)
- [x] Lexical analysis (80+ tokens, logos-based)
- [x] Full AST with visitor pattern
- [x] Recursive descent parser with Pratt parsing
- [x] Variables (var/immut/mut)
- [x] Functions with signatures
- [x] Structs, interfaces, classes, enums
- [x] If/else, loops, try-catch
- [x] Exception type validation
- [ ] Pattern matching

### Type System (Phase 4-5, 14)
- [x] Primitive types (i32, f64, bool, char, string, null)
- [x] Pointers and dereferences
- [x] Arrays
- [x] Type inference (basic)
- [x] Exception types
- [ ] Generic types (Phase 14)
- [ ] Nullable types (?) (Phase 5)
- [ ] Union types (Phase 14)

### Memory Safety (Phase 5) ✅
- [x] Control flow graph (CFG) analysis
- [x] Auto-defer cleanup for non-escaping allocations
- [x] Escape analysis
- [x] Use-after-free detection
- [x] Double-free prevention
- [x] Null safety with flow-sensitive narrowing
- [x] Static bounds checking
- [x] Data race detection framework

### Concurrency (Phase 7)
- [ ] Goroutine-like `spawn()`
- [ ] Channels for communication
- [ ] Future/async-await
- [ ] Mutex/locks

### Standard Library (Phase 8)
- [ ] Collections (ArrayList, HashMap, Set)
- [ ] File I/O
- [ ] JSON parsing
- [ ] HTTP client/server
- [ ] Crypto utilities

### Runtime & Reflection (Phase 6, 16)
- [ ] LLVM IR generation (Phase 6)
- [ ] Annotations & runtime metadata (Phase 16)
- [ ] Reflection API (Phase 16)
- [ ] Function references (Phase 16)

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

- **Implementation Status**: See [IMPLEMENTATION_STATUS.md](IMPLEMENTATION_STATUS.md)
- **Verification Checklist**: See [DOCUMENTATION_VERIFICATION.md](DOCUMENTATION_VERIFICATION.md)
- **Phase 05 Summary**: See [PHASE_05_SUMMARY.md](PHASE_05_SUMMARY.md)
- **Technical Specs**: See [.claude/docs/README.md](.claude/docs/README.md) (17 specs)
- **Project Instructions**: See [CLAUDE.md](CLAUDE.md)
- **Code Quality**: See [rules/core.md](.claude/rules/core.md)
- **Code Review**: See [agents/reviewer.md](.claude/agents/reviewer.md) and [agents/coherence.md](.claude/agents/coherence.md)

## License

MIT License — See LICENSE file

## Contact

For issues or questions:
- Check [.claude/docs/README.md](.claude/docs/README.md) first
- Open an issue on GitHub
- See CLAUDE.md for development guidelines
