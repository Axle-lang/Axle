# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

---

## Project Overview: Axle Compiler

**Axle** is a modern programming language compiler written in Rust. This repository contains:
- **Comprehensive technical specifications** (` @.claude/docs/ `)
- **Code review guidelines** (` @.claude/rules/ `)
- **Specialized agents** (` @.claude/agents/ `)
- **Open-work ledger** (` @.claude/roadmap/ `)

This is a specification-first repository. All implementation decisions are documented before coding. The `.claude/docs/` files are the source of truth for each module's design — they are written so the compiler is understood from the `.md` files faster than from the `.rs` files.

**The founding contract: sema decides, codegen transcribes.** Every shape decision is stamped on the HIR by an `axle_sema` pass; `axle_codegen` only reads the stamped field (CONV-001…004). Every other rule follows from it or protects it.

---

## Repository Structure

```
.claude/docs/          Internal compiler specs (per-area folders)
├── README.md          Top-level index (reading order + per-crate links)
├── overview/          Philosophy + pipeline + crate-layout (R-01 … R-09)
├── sema/              AST → HIR + analyses (pipeline, lowering, transforms,
│                      checks, analyses, typing)
├── codegen/           HIR → LLVM IR + binary (pipeline, types, lowering,
│                      optimization, runtime-interface, binary)
├── memory/            Ownership keywords, escape analysis, 4-tier model
├── concurrency/       Two worlds (threads + coroutines), event loop, IO reactor
├── errors/            Catalogue + style guide (ariadne rendering)
├── runtime/           libaxle_runtime contract (console, lang, …)
├── stdlib/            Per-module stdlib specs (collections, io, net, …)
├── lsp/               LSP architecture (capabilities, completion, hover, project model)
├── fmt/               Source formatter (axle_fmt, Prettier-style pretty-printer)
├── simd/              SIMD types + auto-vectorize (shipped)
├── gpu/               GPU compute (spec only, forward-looking)
├── north-star.md      Target surface vs shipped (trait / dyn / @derive / …)
└── language.md        User-facing language spec

.claude/roadmap/       Open-work ledger
├── README.md
├── remaining.md       Open items (priorities, BUG-* references)
├── optimisations.md   Optimisation backlog
└── lsp-roadmap.md     LSP-specific follow-ups

.claude/rules/
├── CONVENTIONS.md     Coding constitution (CONV-001 … CONV-036) — the source of truth
└── core.md            Pointer to CONVENTIONS.md + a few generic Rust rules

.claude/agents/        16 specialized agents (routing table below, §Agent Routing)
├── planner.md         Feature spec generator (traces a feature lexer→codegen→tests)
├── architect.md       Feature/pipeline design (HIR shape, sema stamps, codegen reads)
├── dev.md             Feature implementer in Rust (strict CONV-001…036, code-first)
├── tests.md           Samples & invariants owner (compile_pass/fail = ground truth)
├── reviewer.md        Harsh code review agent (S1-S4 severity levels)
├── coherence.md       Architecture coherence and layer validation (R-01…R-09)
├── bug-hunter.md      Proactive crash/safety/miscompile sweep (panics, drift, unsafe)
├── diagnostics.md     Error-message quality + E0xxx catalogue (ariadne, hints)
├── debugger.md        Single-bug diagnosis (isolate the faulty stage via --emit)
├── fuzz.md            cargo-fuzz harnesses (front-end + runtime, find surviving panics)
├── perf.md            Optimization & benchmarking (measure, read IR, fix in sema)
├── stdlib.md          Stdlib authoring in Axle (.axle + native FFI, façade rules)
├── concurrency.md     Threads/async worlds (Task/Future, spawn/await lowering)
├── simd.md            Vector surface + CPU dispatch + auto-vectorize
├── lsp.md             Language-server transcoder (hover/completion, for_lsp mode)
└── gpu.md             GPU compute design (SPEC-ONLY: @gpu restrictions as sema rules)

tools/                 CI watchdog scripts (`check_*.sh`) — see
                       `.claude/docs/overview/pipeline.md` §"CI watchdog scripts"

tests/samples/         Ground truth for what compiles / fails
                       (compile_pass / compile_fail / pending_features)

docs/                  User-facing docs source (install / language / stdlib) —
                       rendered by the docs site under web/ (SvelteKit → Cloudflare Pages)
```

---

## Key Architecture Principles

### 1. Implementation Order (Strict Dependency Sequencing)

Specs live under `.claude/docs/` organised by area (`overview/`,
`sema/`, `codegen/`, `memory/`, `concurrency/`, `runtime/`, `stdlib/`,
`errors/`, `lsp/`, `fmt/`, `simd/`, `gpu/`). The HIR-first pipeline:

```
PROJECT        axle_project resolves multi-file (axle.toml + import graph → one merged unit)
  ↓
LEXER → TOKENS → PARSER → AST
  ↓
SEMA           AST → HIR + ownership / exception / type / escape walkers
  ↓            (HIR walkers live in axle_sema::hir_builder)
  ↓
CODEGEN        HIR → LLVM IR (inkwell) → .o → binary (lld)
  ↓            exceptions, strings, generics are NOT separate phases —
  ↓            they are HirExprKind / HirStmtKind variants handled by
  ↓            hir_codegen/{exceptions, strings, …}.rs
  ↓
RUNTIME + STDLIB (axle_runtime libaxle_runtime.a + stdlib/*.axle)
  ↓
CLI-BUILD (axle_cli integrates everything; LSP is in axle_lsp)
```

**Rule**: Before starting a new module, read the matching folder under
`.claude/docs/` (e.g. `sema/README.md` + `sema/pipeline/overview.md`
before touching sema). Open work is tracked in
`.claude/roadmap/remaining.md`.

### 2. Module Structure (One Crate = One Module)

Each compiler phase becomes a separate Rust crate in `crates/`:

```
crates/
├── axle_common/         L1 — NodeId, AxleType, ABI constants (abi::*), limits (re-exports diagnostics)
├── axle_diagnostics/    L1 — Span / SourceMap / Diagnostic / Severity / ErrorCode
├── axle_ast/            L1 — AST nodes + Visitor trait (pure, zero external deps)
├── axle_hir/            L1 — HIR nodes, HirVisit/HirVisitMut, naming, stdlib_metadata
├── axle_sema_kernel/    L0 — Language-agnostic sema kernel (pass scheduler + fixpoint engine)
├── axle_codegen_kernel/ L0 — HIR-agnostic IR kernel (FnBuilder, PhiSeal, Diamond, expect_* downcasts)
├── axle_lexer/          L2 — Tokenizer (logos)
├── axle_parser/         L2 — Recursive descent + Pratt → AST
├── axle_sema/           L2 — AST → HIR + ownership / exception / type / escape walkers
├── axle_project/        L3 — Package model shared by CLI + LSP (axle.toml, import graph, merge)
├── axle_fmt/            L3 — Source formatter (tokenize + parse → Doc → text; stops at the parser)
├── axle_codegen/        L3 — HIR → LLVM IR (inkwell) + binary emission (lld subprocess)
├── axle_runtime/        L3 — libaxle_runtime.a : arena, refcount, mutex, exception, FFI
├── axle_stdlib/         L3 — Stdlib (bitcode embedded + FFI native, .axle modules under axle/)
├── axle_stdlib_macros/  L3 — `#[axle_native]` proc-macro
├── axle_cli/            L4 — CLI (clap), pipeline orchestration, error display
├── axle_lsp/            L4 — Language Server Protocol implementation
├── axle_bench/          L4 — Benchmarking + profiling harness (axle bench / profile)
├── axle_doc/            L4 — Stdlib doc-comment extractor → docs-site reference pages
└── axle_mcp/            L4 — MCP server (tooling endpoints, e.g. axle_restart)
```

A 21st crate, `axle_fuzz`, lives outside the workspace (nightly-only
`cargo-fuzz` targets + the HIR structural oracle).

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

### 4. Layered Architecture (L0 kernel → L1 data → L2 front-end → L3 back-end → L4 drivers)

The 20 crates form a strict descending hierarchy (rules R-01…R-09, see
`.claude/docs/overview/crate-layout.md`):

```
L4 DRIVERS       axle_cli · axle_lsp · axle_bench · axle_doc · axle_mcp
  │ use          (pipeline orchestration, CLI, LSP, bench, doc gen)
  ▼
L3 BACK-END      axle_codegen · axle_runtime · axle_stdlib · axle_stdlib_macros · axle_project · axle_fmt
  │ use          (HIR → LLVM IR → binary; runtime C-ABI; stdlib; package model; formatter)
  ▼
L2 FRONT-END     axle_lexer · axle_parser · axle_sema
  │ use          (tokenize → AST → HIR + walkers; side-effect free)
  ▼
L1 DATA / CORE   axle_common · axle_diagnostics · axle_ast · axle_hir
                 (pure: types, IDs, ABI consts, Span/Diagnostic, AST, HIR)
  ▼
L0 KERNEL        axle_sema_kernel · axle_codegen_kernel
                 (language-agnostic mechanism: pass scheduler, fixpoint
                  engine, guarded LLVM IR builder — no Axle domain type, R-09)
```

Dependencies always descend (L4 → L3 → L2 → L1 → L0). Key rules:
- `axle_codegen` depends on `axle_common` + `axle_hir` (+ its L0 kernel
  `axle_codegen_kernel`) only — never on AST, lexer, parser, or sema
  (R-06; codegen reads HIR, sema decides).
- L1 is pure; L2 is side-effect free (no I/O, no `process::exit`).
- L0 is Axle-agnostic: `axle_sema_kernel` depends only on `axle_common`,
  `axle_codegen_kernel` only on `inkwell`; neither references an Axle
  domain type (R-09, `tools/check_l0_purity.sh`).
- No `match &kind` outside the codegen dispatchers (CONV-002); no HIR
  walker in codegen (CONV-001/028).

**Violations @coherence detects**: any upward / cross-layer dependency,
a codegen→sema edge, circular dependencies. The mechanical truth is
`tools/check_layers.sh`. See `agents/coherence.md` for the procedure.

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
- `.claude/rules/CONVENTIONS.md` (the coding constitution, CONV-001 … CONV-036)

#### 2. **@coherence** — Architecture (`agents/coherence.md`)

Checks all modules for:
- Correct layer placement (L0–L4)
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

- [ ] No `.unwrap()` / `.expect()` outside tests without justification (CONV-021/022)
- [ ] No `panic!` / `unreachable!` / `todo!` / `unimplemented!` in production (CONV-023)
- [ ] All errors propagated with `?` or returned as typed data (CONV-020)
- [ ] No silent errors (`let _ = ...`)
- [ ] Newtype on IDs (not raw u64/String) (CONV-016)
- [ ] Match exhaustive (no premature `_`); dispatchers stay exhaustive (CONV-003)
- [ ] Functions < 40 lines; files ≤ 450 production lines (CONV-017)
- [ ] No magic values
- [ ] Real `Span` in diagnostics, never `Span::dummy()` (CONV-024)
- [ ] `unsafe` documented with `// SAFETY:` comment (CONV-030)
- [ ] `clone()` justified (not borrow checker escape)
- [ ] Useful comments only (intent / why) — no audit / temporary / process markers (CONV-029/031)
- [ ] Doc comments on all `pub` functions (CONV-030)
- [ ] Imports follow layer hierarchy (R-01…R-09); codegen reads HIR only
- [ ] **Errors & constants live in their canonical home — no local duplication**
  - Error *messages* → `axle_codegen::error::msg::*` (codegen) or `SemanticError::*` named factories (sema). No inline multi-line `format!(` at the diagnostic site.
  - ABI / runtime symbol names → `axle_common::abi::*` only (`ABI_MALLOC`, `ABI_PRINT`, …). Never hand-typed string literals in codegen / runtime calls.
  - LLVM label strings → `axle_codegen::labels::*` factories, not ad-hoc `"entry"` / `"then"` literals.
  - Shared numeric / naming constants (e.g. `MAX_FUNCTION_PARAMS`, dtor mangling) → their existing module (`axle_common`, `axle_hir::naming`, …); do not redefine locally.

---

## Development Workflow

### 1. Read the Spec First

Every area has its own folder under `.claude/docs/`. **Read its `README.md` (and the relevant sub-page) completely before coding.**

Example: when touching codegen, read `.claude/docs/codegen/README.md`
first, then the targeted sub-page (e.g. `pipeline/dispatch.md` for
adding a new HIR variant, `optimization/attrs-fn.md` for LLVM attribute
work, …).

### 2. Create the Crate (rare — the 20 crates cover the pipeline)

`cargo init --lib crates/axle_<name>`, add it to the root `Cargo.toml`
`[workspace] members`, pull shared deps from `[workspace.dependencies]`
(don't pin versions locally — the root file is the SSOT).

### 3. Implement & Test Simultaneously

- Write tests **as you code** (not after)
- Each function has a corresponding test
- Test both happy path and error cases

### 4. Validate Against the CI Watchdogs

Each `tools/check_*.sh` enforces one invariant. They all pass against
HEAD; any regression fails the script and the PR. The **authoritative
list** (script → rule) is the §11 table of
`.claude/rules/CONVENTIONS.md`; `.claude/docs/overview/pipeline.md`
§"CI watchdog scripts" mirrors it. Run the whole suite rather than a
hand-maintained subset:

```bash
for s in tools/check_*.sh; do bash "$s"; done

# The gates themselves: each is run against a fixture it must reject and one
# it must accept. A gate nobody has watched fail proves nothing.
bash tools/test_watchdogs.sh
```

Active bugs on landed phases are tracked in `.claude/roadmap/remaining.md` — fix them there rather than opening ad-hoc scratch docs.

### A green check is a claim, not a fact

Every rule below was paid for by a real bug that a green gate, a green test,
or a doc comment actively hid. They are not style advice.

- **A watchdog that has never been shown to fail is not a gate.** Adding or
  editing a `tools/check_*.sh` means adding a fixture under
  `tools/fixtures/<gate>/` that the gate **must reject**, plus one it must
  accept, and wiring both into `tools/test_watchdogs.sh`. Precedent:
  `check_no_burst_builder.sh` reported OK for months over **68** raw
  `cg.mcg.builder` calls — it grepped the dotted path on one line, and rustfmt
  splits a long chain across three. The pattern matched nothing; the gate was
  green because it was blind, not because the tree was clean. Any grep-based
  gate must be checked against the *formatted* shape of what it forbids.
- **A test must be shown to fail without the fix.** A guard that passes on
  broken code is worse than none: it certifies. Two live examples —
  `fast_float_reduction`'s control half folds to `__axle_exit(0)` at `-O3`, so
  both its assertions hold on an empty body; the `await`-unwind sample scopes
  its owned local inside a `try`, so it never reaches the path it claims to
  guard.
- **A unit test that hand-builds HIR only proves the code agrees with your
  model of sema.** `ctor_init`'s tests built the constructor body as `stmts`
  and passed for years, while real sema parks a body's last statement in
  `body.result` — so the skip-memset optimisation was dead **program-wide** and
  no test noticed. Pair any hand-built-HIR test with a sample that goes through
  the real front-end.
- **Derive a fact from the property, never from the spelling.** `arg_is_moved`
  branched on `HirCallTarget::Method` and so blanket-disqualified native shims
  (spelled as methods, bodiless in fact) — one line, and every reply body the
  http server produced leaked. The handle-class detector keyed on "has any
  non-native method" and misread a real handle class as a heap class, binding a
  constructor symbol nothing compiles. Ask what the fact *is* (does the callee
  have a body? does the ABI take a handle?), not how the node is written.
- **Say which way "conservative" runs.** `retains_arg` answers `None => true`
  ("assume retained"), which is conservative against a double-free and
  **anti-conservative for leaks** — the unknown case silently suppresses a
  free. A defaulting rule must name the failure it protects against *and* the
  one it opens.
- **A justification that names a mechanism dies with it.** `hashing.axle` kept
  an open-coded `strlen` to avoid an FFI hop that had been deleted two months
  earlier — the hot loop paid an O(n) scan and a blocked unroll for a reason
  that no longer existed. `orchestrate.rs` still claims drop-insertion cleanups
  "travel through the frame rewrite"; they are discarded. When you remove a
  mechanism, grep for the comments that justified working around it.
- **A "fixed" ledger entry must name the guard that keeps it fixed.** An entry
  claiming a fix, and a second entry describing the same thing as open, were
  both wrong: the code had landed and did nothing. Cite the sample or test, and
  make sure it fails without the fix (see above).

Cross-cutting tripwires (full list: `remaining.md` §14):
- Stdlib metadata is load-bearing: `stdlib_metadata()` panics on a bad blob; a new serialisable HIR field needs `#[serde(default)]` or `stdlib_meta.bin` breaks.
- `axle_stdlib/build.rs` panics on any FFI-mangling divergence — the `.axle` surface and `native/*.rs` stay in lock-step.
- The LSP runs sema with `inline_trivial` off (`for_lsp()` preset) — removing the toggle breaks hover on inlined identifiers.

---

## Building and Testing

Standard cargo workspace (build / test / clippy / fmt as usual). The
project-specific parts:

```bash
# LLVM 21 required by inkwell
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21          # Linux
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)  # macOS

# Compile-AND-RUN sample corpus (the anti-double-free tripwires;
# a double-free shows as exit None/SIGSEGV)
cargo test -p axle_cli --test integration

# Inspect any intermediate stage of the pipeline
cargo run -p axle_cli -- build file.axle --emit={ast,hir,llvm,bitcode,asm,object,binary}

# Benchmarks (see crates/axle_bench/README.md)
cargo run --release -p axle_bench -- bench tests/debug/intensive.axle
```

Gotcha: `axle_rt_*` link failures on a clean tree = stale runtime
staticlib → `cargo build -p axle_runtime` first.

---

## Common Development Tasks

### I'm starting a new module

1. Read the matching `.claude/docs/<area>/README.md` + the sub-page that owns the feature
2. Check dependencies in the layered model (`.claude/docs/overview/crate-layout.md`)
3. Implement and test simultaneously (skeleton + one test first)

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

Or check manually against `rules/CONVENTIONS.md` + the module's validation checklist.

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

3. **Respect the 9 architectural rules** (see `.claude/docs/overview/crate-layout.md`):
   - `axle_codegen` depends on `axle_common` + `axle_hir` only — never on AST or sema.
   - All ABI symbol names live in `axle_common::abi` (`ABI_MALLOC`, `ABI_PRINT`, …).
   - L2 crates must stay side-effect free (no I/O, no globals, no `process::exit`).

### I need to check if my code follows conventions

1. Run `cargo clippy --workspace -- -D warnings`
2. Run `cargo fmt --check`
3. Request `@reviewer` checklist
4. Cross-check against `rules/CONVENTIONS.md`:
   - The "sema decides, codegen reads" contract (CONV-001 … CONV-004)
   - Error handling (Result patterns, no panic family — CONV-020 … CONV-024)
   - Type safety (newtypes, exhaustive match — CONV-003, CONV-016)
   - Module size & boundaries (CONV-017 … CONV-019)
   - SSOT (ABI / labels / thresholds / messages — CONV-005 … CONV-009)

---

## Key Files to Read

When starting:

1. **`.claude/docs/overview/pipeline.md`** + **`overview/crate-layout.md`** — 20 min read
   - The compilation pipeline, the 20 crates, the L0-L4 layering, the 9 architectural rules (R-01 … R-09)

2. **`.claude/docs/sema/README.md` + `codegen/README.md` + `memory/README.md`** — core of the current pipeline
   - How AST → HIR is built, what walkers run, and which HIR variants codegen dispatches on
   - The memory model (ownership keywords, arena / shared / stack / heap) and escape analysis

3. **`.claude/roadmap/README.md` + `remaining.md`** — current open-work ledger
   - What's still outstanding (priorities, BUG-* references)

4. **`.claude/rules/CONVENTIONS.md`** — 30 min skim (the coding constitution)
   - The "sema decides, codegen reads" contract + SSOT rules
   - Error handling (no panic family, typed phase errors)
   - Type safety (newtype, exhaustive match), module size, comments
   - Enforcement mapping to each `tools/check_*.sh`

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

### Tests

Named `test_<unit>_<scenario>_<expected_outcome>`, setup/act/assert
shape (CONV-032). Happy path **and** at least one error case per unit.

### Documentation

Every `pub` item carries a rustdoc comment (`# Errors` section on
fallible fns); every module carries a `//!` stating its pipeline role
and entry/exit invariants (CONV-030).

---

## Key Dependencies

The root `Cargo.toml` `[workspace.dependencies]` is the SSOT — read it
there. The two that shape the architecture: `inkwell 0.9`
(`llvm21-1` — pins LLVM 21) and `logos` (lexer generator).

---

## CI/CD

GitHub Actions (`.github/workflows/ci.yml`) runs build + test +
clippy `-D warnings` + `fmt --check` + a `guards` job executing the
full `tools/check_*.sh` suite (`check_windows_cross.sh` excepted — that
invariant is covered by the windows leg of the test matrix) on every
push/PR. The full definition of done is in the FAQ below.

---

## FAQ

**Q: What if the spec is incomplete?**
A: Read the entire `.claude/docs/<area>/` folder carefully (`README.md` + the relevant sub-page). If truly unclear, open an issue with the exact question.

**Q: Can I change the error handling strategy (e.g., use `anyhow!` instead)?**
A: No. Error handling is specified in `.claude/rules/CONVENTIONS.md` (CONV-020 … CONV-024). All errors return `Vec<…Error>` (phase-specific typed enum) with Span info.

**Q: What about cross-module testing?**
A: Create integration tests in `tests/` directory (integration tests), not unit tests inside crates.

**Q: When is the work done?**
A: When `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, every `tools/check_*.sh`, `tools/test_watchdogs.sh`, **and** the compile-and-run corpus (`cargo test -p axle_cli --test integration`) all pass. All of it is green on HEAD; any regression is yours. If you touched a gate, its fixtures are part of the change — see §"A green check is a claim, not a fact".

**Q: A `tests/samples/` sample or a sema invariant went red — can I adjust it?**
A: Only with explicit justification. `tests/samples/{compile_pass,compile_fail,pending_features}` and `crates/axle_sema/tests/invariants.rs` are the end-to-end language contract (CONV-034).

---

## Agent Routing

The repository ships **16 specialized agents** under `.claude/agents/`. Claude Code
delegates to one automatically by matching the task against each agent's `description`;
you can also invoke one explicitly by name (`@dev`, `@reviewer`, …), which bypasses the
automatic match and is the reliable path. Keep delegation sharp — **one agent per task**.
The parent session orchestrates: agents cannot call each other, so the "escalate to @x"
notes inside each agent are hints for *this* session to pick up next, not inter-agent calls.

### Delegate proactively when the task matches

_Build lifecycle_
| Agent | Use when the task is… |
|---|---|
| `@planner` | turning a feature idea into a full spec that traces lexer→parser→sema→codegen→runtime→tests |
| `@architect` | designing one feature's mechanics: HIR variant/field, which sema pass stamps it, which codegen lowerer reads it |
| `@dev` | implementing/modifying compiler Rust code under the CONV-001…036 constitution (code-first) |
| `@tests` | writing or fixing `tests/samples/{compile_pass,compile_fail,pending_features}` or a sema invariant |

_Guardians (review / QA)_
| Agent | Use when the task is… |
|---|---|
| `@reviewer` | a brutal quality/security review of written code (S1-S4) |
| `@coherence` | checking layer placement, dependency direction, circular deps (R-01…R-09) |
| `@bug-hunter` | a proactive sweep for what crashes/corrupts/miscompiles (surviving `.unwrap()`/panic, sema↔codegen drift, bare `unsafe`, missing memory guarantees) |
| `@diagnostics` | crafting or fixing an error message / allocating an E0xxx (the five non-negotiable rules + ariadne style) |

_Investigation_
| Agent | Use when the task is… |
|---|---|
| `@debugger` | diagnosing ONE concrete bug — miscompile, wrong/missing diagnostic, segfault of the produced binary, compiler panic, LSP glitch |
| `@fuzz` | writing/running `cargo-fuzz` harnesses on the front-end or runtime and triaging crashes |
| `@perf` | making a program faster — measure first, read the IR, fix the missing fact in sema (never a codegen hack) |

_Domain specialists_
| Agent | Use when the task is… |
|---|---|
| `@stdlib` | authoring `.axle` stdlib modules + their `#[axle_native]` shims (FFI layering, façade delegation) |
| `@concurrency` | `spawn`/`async`/`await`, `Task`/`Future` lowering, the io-reactor |
| `@simd` | vector types/builtins, CPU dispatch, `auto_vectorize`, `@vectorize`/`@unroll` |
| `@lsp` | hover/completion/semantic-tokens/lints in `axle_lsp` (transcoder, `for_lsp()` mode) |
| `@gpu` | GPU compute **design** only — nothing is implemented yet (SPEC-ONLY) |

### Invocation

```bash
# Explicit (reliable) — name the agent:
@reviewer on [file or directory]
@coherence on [file or directory or whole project]
@dev implement the new HirExprKind variant per .claude/docs/sema/…
@tests add a compile_fail sample that triggers E0501
```

Every agent loads `.claude/rules/CONVENTIONS.md` first and returns a structured report.
Agents are loaded at **startup**: after adding or editing a file in `.claude/agents/`,
restart the Claude Code session for it to take effect.

---

## Getting Help

- Check `.claude/docs/` first (it's comprehensive — and kept in sync with the code, CONV-035/036)
- Re-read the module spec if stuck (often the answer is there)
- Open work / known bugs: `.claude/roadmap/remaining.md`
