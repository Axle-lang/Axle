# Axle Programming Language Compiler

A modern, statically-typed programming language compiler written in Rust with an LLVM 18 backend. Designed for TypeScript-shaped ergonomics with zero GC — arena + refcount allocation, ownership via four parameter keywords (`mut<T>`, `own<T>`, `shared<T>`, or borrowed), and compile-time safety without a borrow checker.

## Project Status

**Pipeline** : lexer → parser → sema (AST → HIR) → codegen (HIR → LLVM IR → binary) — end-to-end working.
**Architecture** : HIR-first; `axle_codegen` has zero `axle_ast` / `axle_sema` / `axle_parser` / `axle_lexer` dependency.
**File extension** : `.axle`

See [`.claude/docs/overview/pipeline.md`](.claude/docs/overview/pipeline.md) for the compilation pipeline, and [`.claude/docs/overview/crate-layout.md`](.claude/docs/overview/crate-layout.md) for the layered architecture rules (R-01 … R-08).

## Quick Start

### Prerequisites

- **Rust**: `rustup install stable` → https://rustup.rs/
- **LLVM 18**: `LLVM_SYS_181_PREFIX` must point to the install
- **C++ build tools**: required for linking (lld)

### Platform Setup

- **Linux/Ubuntu**: `sudo apt-get install llvm-18 llvm-18-dev lld-18 clang-18 build-essential` ; `export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18`
- **macOS**: `brew install llvm@18 && export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)`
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

# Lint (must pass with -D warnings)
cargo clippy --workspace -- -D warnings

# Format
cargo fmt

# Build a single crate
cargo build -p axle_lexer

# Compile an Axle program
cargo run -p axle_cli -- build tests/samples/compile_pass/hello.axle -o hello
./hello
```

## Project Structure

```
axle/
├── .claude/
│   ├── docs/              Internal compiler specs (overview, sema, codegen, memory, …)
│   ├── roadmap/           Open-work ledger
│   ├── agents/            @reviewer, @coherence
│   └── rules/             core.md — Rust quality & clean-code rules
├── crates/                Compiler implementation (15 crates)
│   ├── axle_common/        L1 — NodeId, AxleType, ABI constants
│   ├── axle_diagnostics/   L1 — Span / SourceMap / Diagnostic / ErrorCode
│   ├── axle_ast/           L1 — AST nodes + Visitor trait
│   ├── axle_hir/           L1 — HIR nodes, HirVisit/HirVisitMut, naming, stdlib_metadata
│   ├── axle_lexer/         L2 — Tokeniser (logos)
│   ├── axle_parser/        L2 — Recursive descent + Pratt → AST
│   ├── axle_sema/          L2 — AST → HIR + ownership / exception / type / escape walkers
│   ├── axle_codegen/       L3 — HIR → LLVM IR (inkwell) + binary emission (lld)
│   ├── axle_runtime/       L3 — libaxle_runtime.a: arena, refcount, mutex, exception, FFI
│   ├── axle_stdlib/        L3 — Stdlib compiled to bitcode (embedded) + FFI native
│   ├── axle_stdlib_macros/ L3 — `#[axle_native]` proc-macro
│   ├── axle_cli/           L4 — `axle` binary, CLI + pipeline orchestration
│   ├── axle_lsp/           L4 — Language Server Protocol implementation
│   ├── axle_bench/         L4 — Benchmarking + profiling harness
│   └── axle_doc/           L4 — `axle_doc` binary — generates the stdlib reference
├── docs/                  User-facing mdbook (install / language / stdlib)
├── tests/
│   ├── samples/
│   │   ├── compile_pass/   Programs that should compile
│   │   ├── compile_fail/   Programs that should fail with a specific message
│   │   └── pending_features/
│   └── integration_samples.rs
├── tools/                  CI watchdog scripts (`check_*.sh`)
├── Cargo.toml              Workspace configuration
├── CLAUDE.md               Claude Code guidance for this repo
└── SETUP-WINDOWS.md        Windows-specific setup
```

## Architecture

### Compilation Pipeline

```
Source Code (.axle)
    ↓
[Lexer]      axle_lexer        → Vec<SpannedToken>
    ↓
[Parser]     axle_parser       → axle_ast::Program
    ↓
[Sema]       axle_sema         → axle_hir::HirProgram
    ↓                            (AST → HIR, ownership / exception / type / escape walkers)
[Codegen]    axle_codegen      → LLVM IR → .o
    ↓                            (inkwell + RuntimeCall / HirAllocBuilder / HirLoopBuilder)
[lld]        axle_codegen::binary → Native binary
```

> Exceptions, strings, generics are **not** separate phases — they are `HirExprKind` / `HirStmtKind` variants dispatched by `hir_codegen/{exceptions, strings, …}.rs`.

### Module Organization (L1–L4)

- **L1 Domain** : `axle_common`, `axle_diagnostics`, `axle_ast`, `axle_hir` — pure types, zero external deps
- **L2 Analysis** : `axle_lexer`, `axle_parser`, `axle_sema` — compiler passes (AST → HIR)
- **L3 Generation** : `axle_codegen`, `axle_runtime`, `axle_stdlib`, `axle_stdlib_macros`
- **L4 Interface** : `axle_cli`, `axle_lsp`, `axle_bench`, `axle_doc`

Each crate is independent and can be tested in isolation. The 8 architectural rules (R-01 … R-08) live in [`.claude/docs/overview/crate-layout.md`](.claude/docs/overview/crate-layout.md) and are enforced by `@coherence` plus the `tools/check_layers.sh` CI gate.

## Memory Model

Axle rejects both garbage collection and borrow checking. See [`.claude/docs/memory/README.md`](.claude/docs/memory/README.md) for details.

| Tier | When | Allocator | Cleanup |
|------|------|-----------|---------|
| **Stack** | Object proven local (escape analysis) | LLVM `alloca` | Frame pop |
| **Arena** | Request-scoped / short-lived (~95 %) | `axle_arena_allocate` | Arena reset O(1) |
| **Shared** | Collections, cross-`spawn`, returned ctors (~4 %) | `axle_shared_alloc` | Atomic refcount → free |
| **Heap** | Raw `new ClassName(args)` before escape analysis | malloc | Escape promotes most to Stack |

Ownership is expressed with four parameter keywords — borrowed (default), `mut<T>` (readability marker), `own<T>` (move), `shared<T>` (refcount). The compiler rejects misuse via the branch-aware flow lattice **E0501** (use-after-move) and **E0281** (unused `mut`).

## Development Workflow

### 1. Read the specs

Each compiler phase has its own spec under `.claude/docs/`:

```bash
.claude/docs/overview/pipeline.md      # the full pipeline
.claude/docs/sema/README.md            # AST → HIR + analyses
.claude/docs/codegen/README.md         # HIR → LLVM IR → binary
.claude/docs/memory/README.md          # ownership + escape + tiers
.claude/docs/errors/README.md          # diagnostic style + ariadne rendering
```

### 2. Code with tests

Write tests as you code. Each feature has a corresponding test; integration samples live in `tests/samples/`.

### 3. Use code review agents

```
@reviewer on crates/axle_sema/src/
@coherence on the entire codebase
```

See [`.claude/agents/reviewer.md`](.claude/agents/reviewer.md) and [`.claude/agents/coherence.md`](.claude/agents/coherence.md).

## Key Principles

### Error Handling
- Never `panic!()` / `unwrap()` in compiler code
- Phase-specific typed error enums — `Vec<SemanticError>`, `Vec<ParseError>`, `Vec<CodegenError>` (no `CompileError` god-type)
- Every error includes `Span` + actionable `hint`, with optional secondary labeled spans
- Diagnostic messages live in `axle_codegen::error::msg::*` / `SemanticError::*` factories — no inline multi-line `format!`
- Rendered via `ariadne` (frame + source snippet + colored labels) — see [`docs/src/language/errors.md`](docs/src/language/errors.md)

### Code Quality
- Functions under 40 lines, nesting ≤ 3
- Exhaustive pattern matching (workspace lints deny wildcard match arms)
- Doc comments on all public items
- `unsafe` blocks require `// SAFETY:` comments
- Production files stay ≤ 450 non-test lines (enforced by `tools/check_file_lengths.sh`)

### Type Safety
- Newtype wrappers for IDs (`NodeId`, `TypeId`, `FunctionId`, …)
- HIR variants are the single source of truth — no `LocalId(u32::MAX)` / `TypeId(0)` sentinels
- ABI symbol names live only in `axle_common::abi` (enforced by `tools/check_no_inline_abi_symbol.sh`)
- LLVM labels live only in `axle_codegen::labels` (enforced by `tools/check_no_inline_ll_label.sh`)

### Testing
- Unit tests in each crate
- Integration samples in `tests/samples/`
- Snapshot testing with `insta` for complex outputs

## Key Dependencies

| Crate | Purpose | Version |
|-------|---------|---------|
| `inkwell` | LLVM bindings | 0.9 (LLVM 18) |
| `logos` | Lexer generator | 0.14 |
| `ariadne` | Diagnostic rendering | 0.5 |
| `clap` | CLI parsing | 4 |
| `serde` | Serialization | 1 |
| `thiserror` | Error derive | 2 |

Dev-only: `insta` (snapshot), `criterion` (bench).

## Language Features (Current State)

### Core syntax
- [x] Variables (`const` / `let` with explicit types, `mut<>` / `own<>` / `shared<>` modifiers)
- [x] Functions with signatures, inline, async
- [x] Structs, interfaces, classes (with inheritance, `constructor`, `~destructor`)
- [x] Enums
- [x] If/else, ternary, loops (`for..of`, `while`, `do..while`), `defer`
- [x] Try / catch / throw (sema complete; codegen MVP)
- [x] Pattern matching (`match` expression + `HirPattern`)
- [x] Nullable types (`T | null`) with flow-sensitive narrowing
- [x] Union types (`"A" | "B"`)

### Type system
- [x] Primitives (`i32`, `i64`, `f32`, `f64`, `bool`, `char`, `string`)
- [x] Pointers, arrays, tuples
- [x] Canonical assignability via `axle_sema::assignability::is_assignable` with `AssignContext` variants (variable init / call arg / return / ternary / match arm / array elem / equality / ordering)
- [x] Pretty type names in diagnostics (no `TypeId(3)` leaks)
- [x] Generics (monomorphisation-based)

### Memory safety (in `axle_sema`, HIR walkers)
- [x] Escape analysis → stack promotion of non-escaping `HeapAlloc`
- [x] Ownership checks (E0501 / E0281)
- [x] Exception flow checks (E0005)
- [x] Type checks (E0001 / E0008 / E0009 / E0013)

### Runtime
- [x] Arena allocator (`axle_runtime::arena`) — thread-local, 64 KiB chunks, freelist
- [x] Refcount allocator (`axle_runtime::refcount`) — 16 B header, atomic strong/weak
- [x] Mutex + `synchronized` block
- [x] Exception runtime (MVP — landingpad/invoke wiring in progress)
- [ ] Async/await event loop

### Tooling
- [x] LSP (`axle_lsp`) — hover / completion / goto / diagnostics
- [x] `axle_doc` — generates the stdlib reference under `docs/src/stdlib/reference/`
- [x] `axle_bench` — `axle bench` / `axle profile` (perf + flamegraphs)

## Contributing

This project follows strict architectural guidelines:

1. **Read the spec** in `.claude/docs/` before coding
2. **One feature = one test**
3. **No `panic!()`** — return `Result<T, Vec<…Error>>`
4. **Validate with agents** — `@reviewer`, `@coherence`
5. **Respect the 8 architectural rules** (R-01 … R-08 in [`.claude/docs/overview/crate-layout.md`](.claude/docs/overview/crate-layout.md))

## Code Quality Checklist

Before submitting:

- [ ] `cargo fmt` passes
- [ ] `cargo clippy --workspace -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] Every `tools/check_*.sh` script passes
- [ ] No `unwrap()` / `panic!()` outside tests
- [ ] All public functions have doc comments
- [ ] Error messages are actionable and live in their canonical home (`error::msg::*` / `SemanticError::*` factories)
- [ ] ABI symbols sourced from `axle_common::abi`, LLVM labels from `axle_codegen::labels`

## CI/CD

Automated checks on every push (see `.github/workflows/ci.yml`):

- Compilation on Linux, macOS, Windows
- Unit + integration tests
- Clippy (must pass with `-D warnings`)
- `cargo fmt --check`
- The `tools/check_*.sh` watchdog suite (layers, file lengths, ABI literals, debug-format-in-diag, dummy span, …)

## Troubleshooting

### Build fails with LLVM not found
Set the environment variable:
```bash
# Linux
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18

# macOS
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)

# Windows — see SETUP-WINDOWS.md
```

### Tests fail with "linker" errors
Ensure C++ build tools are installed:
- **Linux**: `sudo apt-get install build-essential lld-18`
- **macOS**: `xcode-select --install`
- **Windows**: See [SETUP-WINDOWS.md](SETUP-WINDOWS.md)

### Slow incremental builds
First build is slow due to LLVM; subsequent builds are fast thanks to `cargo` incremental compilation. Use `cargo check` instead of `cargo build` for quick validation.

## Documentation

- **Internal specs** — [.claude/docs/](.claude/docs/) — `overview/`, `sema/`, `codegen/`, `memory/`, `errors/`, `simd/`, `gpu/`, `stdlib/`, `runtime/`
- **User-facing book** — [docs/src/](docs/src/) — install / language tour / memory model / reading errors / stdlib reference
- **Project instructions** — [CLAUDE.md](CLAUDE.md)
- **Standard library API** — [docs/src/stdlib/reference/](docs/src/stdlib/reference/) (auto-generated by `axle_doc`)
- **Code quality rules** — [.claude/rules/core.md](.claude/rules/core.md)
- **Code review agents** — [.claude/agents/reviewer.md](.claude/agents/reviewer.md), [.claude/agents/coherence.md](.claude/agents/coherence.md)

## License

MIT License — See LICENSE file

## Contact

For issues or questions:
- Check [.claude/docs/](.claude/docs/) first
- Open an issue on GitLab
- See [CLAUDE.md](CLAUDE.md) for development guidelines
