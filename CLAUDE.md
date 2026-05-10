# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

---

## Project Overview: Axle Compiler

**Axle** is a modern programming language compiler written in Rust. This repository contains:
- **Comprehensive technical specifications** (`.claude/docs/`)
- **Code review guidelines** (`.claude/rules/`)
- **Specialized agents** (`.claude/agents/`)
- **Audit reports & migration roadmap** (`.claude/audit/`, `.claude/roadmap/`)
- Implementation phases for building the compiler incrementally

This is a specification-first repository. All implementation decisions are documented before coding. The `.claude/docs/` files are the source of truth for each module's design. The audit documents in `.claude/audit/` track multi-phase refactors already landed or in progress (sema/codegen rearchitecture, async, LSP, performance/debug tooling).

---

## Repository Structure

```
.claude/docs/          Technical specifications (ordered by implementation)
├── 00-SETUP.md        Workspace setup, Rust/LLVM config, L1-L4 layering, 8 architectural rules
├── 01-LEXER.md        Tokenizer (logos-based)
├── 02-AST.md          Abstract syntax tree nodes and visitor pattern
├── 03-PARSER.md       Recursive descent parser with Pratt parsing
├── 04-SEMA.md         Semantic analysis: AST → HIR, ownership/exception/type checks (incl. §6.1 retired axle_safety note)
├── 06-CODEGEN.md      HIR → LLVM IR generation (inkwell) + binary emission
├── 07-CLI-BUILD.md    CLI (axle_cli), build pipeline, imports, linking (lld)
├── 08-STDLIB.md       Standard library (runtime + .axle modules: collections, I/O, HTTP, JSON, …)
├── 09-MEMORY.md       Memory model: ownership keywords, arenas, refcount, escape analysis
├── 10-BENCH.md        Benchmarking + profiling crate (axle_bench, axle bench / profile subcommands)
└── specs/             Extended / forward-looking specs
    ├── 10-ASYNC-AWAIT.md      Async/await state machines + event loop
    ├── 11-LANGUAGE-DESIGN.md  Language design reference (syntax, types, OOP, modifiers)
    ├── 12-TOOLING-LSP.md      Language Server Protocol implementation spec
    ├── 13-ERROR-MESSAGES.md   Developer error UX (catalog, hints)
    └── 14-GPU.md              GPU compute design (forward-looking)

.claude/audit/         Audit ledgers
├── sema_codegen_map.md            Architecture map for sema + codegen
├── refonte/stdlib_redesign.md     Multi-phase stdlib redesign (Java-style classes + System/Process split)
├── maintenance/AXLE_PERF_DEBUG_GUIDE.md   Performance + LLVM inspection + debugging guide
└── failures/                      Open failure audits (bounds-check, sema-i64, SIMD, unfinished features)

.claude/roadmap/       Open-work ledger
├── README.md          Current audit state + how-to-resume
├── remaining.md       Open items (priorities, BUG-* references)
└── lsp-roadmap.md     LSP-specific follow-ups

.claude/rules/
└── core.md            Rust ownership, error handling, type safety, clean code

.claude/agents/
├── reviewer.md        Harsh code review agent (S1-S4 severity levels)
└── coherence.md       Architecture coherence and layer validation
```

---

## Key Architecture Principles

### 1. Implementation Order (Strict Dependency Sequencing)

Specs are numbered `00` → `09` under `.claude/docs/`, with forward-looking specs in `.claude/docs/specs/`. The HIR-first pipeline shipped in audit v4 / v5:

```
SETUP (workspace, LLVM, Cargo)
  ↓
LEXER → AST → PARSER
  ↓
SEMA           AST → HIR + ownership / exception / type / escape walkers
  ↓            (the old 6-pass AST analyser + axle_safety were retired;
  ↓             HIR walkers live in axle_sema::hir_builder)
  ↓
CODEGEN        HIR → LLVM IR (inkwell) → .o → binary (lld)
  ↓            exceptions, strings, generics are NOT separate phases —
  ↓            they are HirExprKind / HirStmtKind variants handled by
  ↓            hir_codegen/{exceptions.rs, strings.rs, …}
  ↓
RUNTIME + STDLIB (axle_runtime libaxle_runtime.a + stdlib/*.axle)
  ↓
CLI-BUILD (axle_cli integrates everything; LSP is in axle_lsp)
```

**Rule**: Before starting a new module, verify all blockers in its "Critères de validation" (end of each `.claude/docs/NN-*.md`) are met. In-flight audit items (sema/codegen/lsp/async) are tracked in `.claude/roadmap/remaining.md`.

### 2. Module Structure (One Crate = One Module)

Each compiler phase becomes a separate Rust crate in `crates/`:

```
crates/
├── axle_common/         L1 — NodeId, AxleType, ABI constants, CompileError (re-exports diagnostics)
├── axle_diagnostics/    L1 — Span / SourceMap / Diagnostic / Severity / ErrorCode
├── axle_ast/            L1 — AST nodes + Visitor trait (pure, zero external deps)
├── axle_hir/            L1 — HIR nodes, HirVisit/HirVisitMut, naming, stdlib_metadata
├── axle_lexer/          L2 — Tokenizer (logos)
├── axle_parser/         L2 — Recursive descent + Pratt → AST
├── axle_sema/           L2 — AST → HIR + ownership / exception / type / escape walkers
├── axle_codegen/        L3 — HIR → LLVM IR (inkwell) + binary emission (lld subprocess)
├── axle_runtime/        L3 — libaxle_runtime.a : arena, refcount, mutex, exception, FFI
├── axle_stdlib/         L3 — Stdlib (bitcode embedded + FFI native, .axle modules under axle/)
├── axle_stdlib_macros/  L3 — `#[axle_native]` proc-macro
├── axle_cli/            L4 — CLI (clap), pipeline orchestration, error display
├── axle_lsp/            L4 — Language Server Protocol implementation
└── axle_bench/          L4 — Benchmarking + profiling harness (axle bench / profile)
```

**This isolation is critical**:
- Claude Code agents can work on modules independently
- Incremental compilation is fast
- Tests are isolated per module
- A module can be replaced without rewriting others

### 3. Error Handling (Never `panic!()`; Always `Result<T, Vec<...Error>>`)

The compiler is **production-grade defensive**. Every module returns errors as data. Each phase owns a typed error enum (no single `CompileError` god-type):

```rust
// ✅ REQUIRED — phase-specific error types
fn analyze(program: &Program) -> Result<HirProgram, Vec<SemanticError>>
fn parse(tokens: Vec<SpannedToken>) -> Result<Program, Vec<ParseError>>
fn compile_hir_to_binary(hir: &HirProgram, out: &Path) -> Result<(), Vec<CodegenError>>

// ❌ FORBIDDEN
fn analyze(program: &Program) -> HirProgram  // implicit panics
```

All compiler errors include:
- kind / variant (classification)
- `Span` (file, line, column, byte offset)
- `message` (user-facing)
- `hint` (optional suggestion to fix)

Error *message strings* are centralised: codegen diagnostics live in `axle_codegen::error::msg::`, sema diagnostics in named `SemanticError::*` factories. Multi-line inline `format!(` in error sites is banned (grep returns zero matches).

### 4. Layered Architecture (Domain → Application → Infrastructure → Handlers)

When implementing infrastructure (database, HTTP, filesystem access):

```
L1 DOMAIN        (pure, no side effects, types + traits)
  ↓ use
L2 APPLICATION   (business logic, orchestration, uses L1 traits only)
  ↓ use
L3 INFRASTRUCTURE (concrete impls of L1 traits, DB/HTTP/FS)
  ↓ use
L4 HANDLERS       (CLI, HTTP endpoints, minimal logic)
```

**Violations that @coherence detects**:
- L1 importing from L3 (domain must be pure)
- L2 importing impl from L3 (only traits via L1)
- L3 importing L4
- Circular dependencies

See `agents/coherence.md` for the full audit procedure.

---

## Code Review Rules

### Automatic Code Review

Two agents are available for strict code review:

#### 1. **@reviewer** — Rust Quality & Security (`agents/reviewer.md`)

Checks all code for:
- **S1 (CRITICAL)**: Crashes, security, panic!(), unsafe without docs, unwrap(), secrets
- **S2 (ERROR)**: Logic bugs, architecture violations, race conditions
- **S3 (WARNING)**: Convention violations, debt, functions > 40 lines, nesting > 3
- **S4 (INFO)**: Magic numbers, TODO/FIXME, naming, idioms

**Loaded rules**:
- `.claude/rules/core.md` (always loaded)

#### 2. **@coherence** — Architecture (`agents/coherence.md`)

Checks all modules for:
- Correct layer placement (L1–L4)
- Valid dependency direction (always descending)
- No circular imports
- No upward imports (L1 → L3, L2 → L3 impl, etc.)
- Trait/impl separation (traits in L1, impls in L3)

**How to trigger**:
```
Claude, run @reviewer on src/
Claude, run @coherence on the entire codebase
```

### Manual Checklist (Pre-Commit)

Before submitting work:

- [ ] No `.unwrap()` / `.expect()` outside tests without justification
- [ ] All errors propagated with `?` or handled explicitly
- [ ] No silent errors (`let _ = ...`)
- [ ] Newtype on IDs (not raw u64/String)
- [ ] Match exhaustive (no premature `_`)
- [ ] Functions < 40 lines
- [ ] No magic values
- [ ] All external inputs validated
- [ ] `unsafe` documented with `// SAFETY:` comment
- [ ] Timeout on external I/O
- [ ] `clone()` justified (not borrow checker escape)
- [ ] Doc comments on all `pub` functions
- [ ] Imports follow layer hierarchy
- [ ] **Errors & constants live in their canonical home — no local duplication**
  - Error *messages* → `axle_codegen::error::msg::*` (codegen) or `SemanticError::*` named factories (sema). No inline multi-line `format!(` at the diagnostic site.
  - ABI / runtime symbol names → `axle_common::abi::*` only (`ABI_MALLOC`, `ABI_PRINT`, …). Never hand-typed string literals in codegen / runtime calls.
  - LLVM label strings → `axle_codegen::labels::*` factories, not ad-hoc `"entry"` / `"then"` literals.
  - Shared numeric / naming constants (e.g. `MAX_FUNCTION_PARAMS`, dtor mangling) → their existing module (`axle_common`, `axle_hir::naming`, …); do not redefine locally.

---

## Development Workflow

### 1. Read the Spec First

Every module has a corresponding `.claude/docs/NN-MODULE.md` file. **Read it completely before coding.**

Example: To implement the lexer, read `01-LEXER.md`. It contains:
- Token enum definition
- Lexing algorithm pseudocode
- All 80+ token types
- Edge cases and error handling
- Test cases

### 2. Create the Crate

```bash
cargo init --lib crates/axle_<module_name>
```

Add to `Cargo.toml` workspace:
```toml
[workspace]
members = [
    "crates/axle_common",
    "crates/axle_diagnostics",
    "crates/axle_ast",
    "crates/axle_hir",
    "crates/axle_lexer",
    "crates/axle_parser",
    "crates/axle_sema",
    "crates/axle_codegen",
    "crates/axle_runtime",
    "crates/axle_stdlib",
    "crates/axle_stdlib_macros",
    "crates/axle_cli",
    "crates/axle_lsp",
    "crates/axle_bench",
]

[workspace.dependencies]
inkwell   = { version = "0.9", features = ["llvm18-1"] }
logos     = "0.14"
ariadne   = "0.4"
clap      = { version = "4", features = ["derive"] }
serde     = { version = "1", features = ["derive"] }
thiserror = "2"
```

### 3. Implement & Test Simultaneously

- Write tests **as you code** (not after)
- Each function has a corresponding test
- Test both happy path and error cases
- Use snapshot testing (`insta`) for complex outputs

### 4. Validate Against Checklist

Each `.claude/docs/NN-MODULE.md` ends with "Critères de validation". Example:

```
Critères de validation — Lexer terminée quand :
☐ `cargo build` sans erreur
☐ `cargo test` passe
☐ Tous les 80+ tokens reconnus
☐ Messages d'erreur incluent Span
☐ Performance: 100K tokens/sec
```

### 5. Move to Next Phase

Once validation passes, move to the next module. Previous modules are locked (only bug fixes). Active bugs on landed phases are tracked in `.claude/roadmap/remaining.md` — fix them there rather than opening ad-hoc scratch docs.

---

## Building and Testing

### Prerequisites

Install LLVM 18 and Rust:

```bash
# Ubuntu/Debian
sudo apt-get install -y \
    llvm-18 llvm-18-dev \
    lld-18 clang-18 build-essential pkg-config

# macOS
brew install llvm@18

# Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable
```

Set environment:
```bash
# Linux
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18

# macOS
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)
```

### Build Commands

```bash
# Build entire workspace
cargo build --workspace

# Build single crate (e.g., lexer)
cargo build -p axle_lexer

# Build with optimizations
cargo build --release

# Check without building (fast)
cargo check --workspace
```

### Test Commands

```bash
# Run all tests
cargo test --workspace

# Run tests for single crate
cargo test -p axle_lexer

# Run with output (println!, dbg!)
cargo test -- --nocapture

# Run single test
cargo test test_parse_function_declaration -- --exact

# Run benchmarks (axle_bench crate — see 10-BENCH.md)
cargo run --release -p axle_bench -- bench tests/debug/intensive.axle
```

### Code Quality

```bash
# Format (uses rustfmt)
cargo fmt

# Lint
cargo clippy --workspace -- -D warnings

# Check documentation
cargo doc --workspace --open
```

---

## Common Development Tasks

### I'm starting a new module

1. Read `.claude/docs/NN-MODULE.md` (the spec)
2. Check dependencies in the README graph
3. Verify all blockers are complete
4. Create crate: `cargo init --lib crates/axle_<name>`
5. Add to workspace `Cargo.toml` + dependencies
6. Start with `lib.rs` skeleton + one test
7. Run `cargo test` to verify setup works
8. Implement to spec, test simultaneously

### I found a bug

1. Write a failing test that reproduces it
2. Fix the minimum code to make the test pass
3. Run `cargo test --workspace` to ensure no regression
4. Request review from `@reviewer`

### I need to review code

Use the agents:
```
@reviewer on src/lexer.rs
@coherence on crates/axle_sema/
```

Or check manually against `rules/core.md` + the module's validation checklist.

### I need to integrate two modules

Example: Parser uses Lexer output.

1. **Check dependency in Cargo.toml**:
   ```toml
   [dependencies]
   axle_common = { path = "../axle_common" }
   axle_ast    = { path = "../axle_ast" }
   axle_lexer  = { path = "../axle_lexer" }
   ```

2. **Verify type compatibility**:
   - Lexer exports: `Vec<SpannedToken>` from `axle_lexer`
   - Parser imports: `use axle_lexer::{SpannedToken, Lexer}`
   - Sema consumes `&axle_ast::Program` and returns `axle_hir::HirProgram`
   - Codegen consumes `&axle_hir::HirProgram` (never AST)

3. **Respect the 8 architectural rules** (see `.claude/docs/00-SETUP.md` §6):
   - `axle_codegen` depends on `axle_common` + `axle_hir` only — never on AST or sema.
   - All ABI symbol names live in `axle_common::abi` (`ABI_MALLOC`, `ABI_PRINT`, …).
   - L2 crates must stay side-effect free (no I/O, no globals, no `process::exit`).

### I need to check if my code follows conventions

1. Run `cargo clippy --workspace -- -D warnings`
2. Run `cargo fmt --check`
3. Request `@reviewer` checklist
4. Cross-check against `rules/core.md`:
   - Ownership & borrowing
   - Error handling (Result patterns)
   - Type safety (newtypes, exhaustive match)
   - Clean code (function length, nesting, naming)
   - Architecture (module organization, visibility)

---

## Key Files to Read

When starting:

1. **`.claude/docs/00-SETUP.md`** — 20 min read
   - Workspace setup + LLVM/Rust config
   - Directory structure, L1–L4 layering
   - The 8 architectural rules (R-01 … R-08)

2. **`.claude/docs/04-SEMA.md` + `06-CODEGEN.md` + `09-MEMORY.md`** — core of the current pipeline
   - How AST → HIR is built, what walkers run, and which HIR variants codegen dispatches on.
   - The memory model (ownership keywords, arena / shared / stack / heap) and escape analysis.

3. **`.claude/roadmap/README.md` + `remaining.md`** — current open-work ledger
   - What's still outstanding (Priority 1-4 items, BUG-SEMA-*, BUG-CG-*).

4. **`.claude/rules/core.md`** — 30 min skim
   - Golden rules for Rust code quality
   - Error handling patterns
   - Type safety (newtype, exhaustive match)
   - Clean code guidelines

5. **`.claude/agents/reviewer.md`** — Reference (when reviewing)
   - Code review checklist
   - Severity levels (S1–S4)
   - Common red flags

6. **`.claude/agents/coherence.md`** — Reference (when refactoring)
   - Architecture layers (L1–L4)
   - Dependency direction rules
   - Module placement guide

---

## Important Conventions

### Naming

```rust
// Modules: snake_case
mod type_checker;

// Types: PascalCase
struct FunctionDecl;
enum Expression;

// Functions: snake_case, verb-first
fn analyze(program: &Program) -> Result<HirProgram, Vec<SemanticError>>

// Constants: SCREAMING_SNAKE_CASE
const MAX_FUNCTION_PARAMS: usize = 255;

// Booleans: is/has/can/should prefix
is_active, has_error, can_edit
```

### Error Handling

```rust
// ✅ ALWAYS — Result with a phase-specific error vec
pub fn analyze(program: &Program) -> Result<HirProgram, Vec<SemanticError>>

// ❌ NEVER — panic!() outside tests
panic!("This should not happen");

// ❌ NEVER — unwrap() outside tests
let value = result.unwrap();

// ✅ PROPAGATE — use ? operator
let value = result?;
```

### Tests

```rust
#[test]
fn test_<unit>_<scenario>_<expected_outcome>() {
    // Setup
    let input = "code";

    // Act
    let result = process(input);

    // Assert
    assert!(result.is_ok());
}
```

### Documentation

Every public item must have a doc comment:

```rust
/// Parses an Axle source file into an AST.
///
/// # Arguments
/// * `source` - Raw source code
///
/// # Returns
/// Parsed AST or list of syntax errors
///
/// # Errors
/// Returns [`ParseError::UnexpectedToken`] if syntax is invalid
pub fn parse(source: &str) -> Result<Program, Vec<ParseError>> { ... }
```

---

## Key Dependencies

```toml
# LLVM code generation
inkwell = { version = "0.9", features = ["llvm18-1"] }

# Lexer generator (regex-like DSL compiled to fast code)
logos = "0.14"

# Pretty error messages with source context
ariadne = "0.4"

# CLI argument parsing
clap = { version = "4", features = ["derive"] }

# Serialization (configs, JSON)
serde = { version = "1", features = ["derive"] }
serde_json = "1"

# Terminal colors
colored = "2"

# Error types with derive
thiserror = "2"
```

For tests/benchmarks:
```toml
# Snapshot testing (golden output verification)
insta = "1"

# Performance benchmarks
criterion = "0.5"
```

---

## CI/CD

The project uses GitHub Actions (`.github/workflows/ci.yml`):

```bash
# On every push/PR:
cargo build --workspace   # Build all crates
cargo test --workspace    # Run all tests
cargo clippy --workspace  # Lint (must pass with -D warnings)
cargo fmt --check         # Format check
```

Always ensure:
```bash
cargo build --workspace && \
cargo test --workspace && \
cargo clippy --workspace -- -D warnings && \
cargo fmt --check
```

---

## FAQ

**Q: Can I work on two modules simultaneously?**
A: No. Modules have strict dependencies. Wait for blockers to clear (previous module validated).

**Q: What if the spec is incomplete?**
A: Read the entire `.claude/docs/NN-MODULE.md` file carefully. If truly unclear, open an issue with the exact question.

**Q: Can I change the error handling strategy (e.g., use `anyhow!` instead)?**
A: No. Error handling is specified in `.claude/rules/core.md`. All errors return `Vec<…Error>` (phase-specific typed enum) with Span info.

**Q: What about cross-module testing?**
A: Create integration tests in `tests/` directory (integration tests), not unit tests inside crates.

**Q: When do I stop and move to the next phase?**
A: When **all** items in "Critères de validation" are checked. Not before.

---

## Agent Command Reference

Use these to invoke specialized analysis:

```bash
# Code review (quality, security, bugs)
@reviewer on [file or directory]

# Architecture audit (layer violations, circular deps)
@coherence on [file or directory or whole project]
```

Agents respect `.claude/rules/core.md` and return detailed reports with severity levels.

---

## Getting Help

- Check `.claude/docs/` first (it's comprehensive)
- Ask `/help` for Claude Code CLI help
- Report issues: https://github.com/anthropics/claude-code/issues
- Re-read the module spec if stuck (often the answer is there)
