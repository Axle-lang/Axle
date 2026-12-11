# Crate layout

**What it is.** The map of the Cargo workspace: which crate owns which part
of the compiler, and which crates may depend on which. **Why it matters.** The
layering is what keeps codegen from re-deriving sema's decisions and keeps the
runtime free of compiler code. **How to use it.** Find the crate that owns your
question in the table, then check the layer rule before adding a dependency.

39 workspace crates organised in 5 layers (L0–L4). Two further crates,
`axle_fuzz` and `axle_fuzz_kernel`, are kept outside the workspace
(`exclude` in the root `Cargo.toml`) because they are nightly-only
`cargo-fuzz` targets — see `crates/7-dev/axle_fuzz/README.md`.

| Crate | Layer | Role | README |
|---|---|---|---|
| `axle_common` | L0 | NodeId, ABI constants (`abi::*`), `limits::*`, `VectorizeHint`, `SimdCapabilities`, `Profiler` | `crates/0-base/axle_common/README.md` |
| `axle_diagnostics` | L0 | Span, SourceId, SourceMap, SourceFile, SourceSpan, LspPosition/LspRange | `crates/0-base/axle_diagnostics/README.md` |
| `axle_ast` | L1 | AST nodes + AstVisitor | `crates/0-base/axle_ast/README.md` |
| `axle_hir_core` | L0 | The vocabulary of the HIR, which names no node: the ids (`TypeId`, `LocalId`, `HirNodeId`, …), `HirType` and its classifiers (`ty/`), the operators, `verdict/` (the total enums a node holds for a decision sema makes and codegen transcribes), `stamp/` (the pass and rule behind each), `tables/` (builtins, primitive methods, intrinsics, atomics, vector math) and `naming/`. Reaches `axle_interval` (L0) for the interval a proven range stores | `crates/0-base/axle_hir_core/README.md` |
| `axle_hir` | L1 | The tree and the program: the HIR nodes (`expr/`, `stmt/`, `pattern/`), `HirProgram` and its analysis side tables (`program/`), `HirVisit` / `HirVisitMut`, `build/` (rebuilding a sub-tree), `query/` (read-only derivations over one subtree, as methods), `pretty/` and `integrity/` (fingerprint, invariants, id census). Reaches `axle_hir_core` for everything a node is typed by or stamped with, `axle_sema_kernel` (L0) for the difference-bound store its tables carry | `crates/0-base/axle_hir/README.md` |
| `axle_hir_exports` | L1 | What a precompiled library exports to the compilations that import it: its modules, classes, traits, function signatures, constants, prelude and generic bodies (`schema/`), the bincode codec and the door that refuses a blob of another schema (`codec`), the searches by name and module path (`lookup/`). The standard library and the runtime's preloaded modules each ship one blob. Sits above `axle_hir` because an export embeds whole `HirFunction` bodies | `crates/0-base/axle_hir_exports/README.md` |
| `axle_interval` | L0 | The integer interval domain: `Interval` (`[lo, hi]` over `i128` with ∓∞ sentinels — join / meet / widening, saturating arithmetic, bitwise and conversion transfers, the trip ceiling of a counted range) and `arith_fit` (whether a value or an operation's result stays inside its type's window). Depends only on `axle_common`; a crate of its own so the program model stores an interval without depending on a pass scheduler | `crates/0-base/axle_interval/README.md` |
| `axle_sema_kernel` | L0 | Language-agnostic semantic kernel: `pass::Pipeline` (ordered pass driver, with tier + edge validation), `dataflow` (fixpoint engines incl. `solve_forward` and `forward_dataflow_widened`), `scope` (shadowing scope stack), `graph` (CFG assembly: `cfg::CfgGraph` predecessor accumulator + `dominators::DomTree`), `relational` (the difference-bound domain — sparse `hi − lo ≤ c` constraints over opaque keys with a hop-capped transitive query), `bounds` (the access obligation `0 ≤ idx < bound`, discharged from the interval and difference stores together), `induction` (what an index is worth on each iteration of a loop nest), `annotation` (whether an `@name(…)` means something on a declaration), `claim` (the first-claimant table) and `provenance` (the justification an engine computes beside its answer). Depends on `axle_common` and on `axle_interval`, the interval domain its range engines solve over; references no Axle type. `axle_sema` builds its policy on top. See [`kernels.md`](kernels.md). | `crates/2-sema/axle_sema_kernel/README.md` |
| `axle_sema_ownership` | L2 | The exactly-once release engine of sema: `Backings` (which names reach one storage), `ReleaseLedger` (one release per storage), `SharingLedger`, `Reach`, `ExitFrames`, `CallerHandovers`, and `decide` (the rule table, the retention and result-alias fixpoints). Generic over the name and the plan; the verdicts it answers with are `axle_hir_core`'s (`Retention`, `ResultAlias`, `UnwindOwner`, `LeakReason`, `DepartureKind`) | `crates/2-sema/axle_sema_ownership/README.md` |
| `axle_codegen_kernel` | L3 | The back end's neutral core: the scoped caches (`BlockScoped` / `FnScoped`, `ScopedCacheSet`), `DenseMap`, the release walk above a floor (`Floor`, `Pending`, `Termination`) and the builtin router (`BuiltinDispatcher`). No dependency, so nothing in it can name LLVM or the HIR | `crates/3-codegen/axle_codegen_kernel/README.md` |
| `axle_codegen_llvm_kernel` | L3 | Language-agnostic IR-construction kernel: `FnBuilder` (guarded block / branch / φ / memory assembly), the `downcast::expect_*` family, the `regions` that open and close a control-flow shape (`CondBranch`, `CondGuard`, `GuardChain`, `NullGuard`, `CountedLoop`, `TagSwitch`, `FastPath`, `SynthFn`), `bounds` and the `IndexProof` an `inbounds` GEP takes, `types::Repr`, `AbiLayout`, `globals`, `machine` (target machine, pass pipeline, object emit) and the `lld` door that links an image in-process. Depends only on `inkwell`, LLVM's own archives and the mechanism half of `axle_common`; references no HIR / Axle type. `axle_codegen` reaches it via `cg.ir()`; `IrError` maps back through one `From`. See [`kernels.md`](kernels.md). | `crates/3-codegen/axle_codegen_llvm_kernel/README.md` |
| `axle_lexer` | L2 | Tokenisation via logos | `crates/1-frontend/axle_lexer/README.md` |
| `axle_parser` | L2 | Recursive descent + Pratt → AST | `crates/1-frontend/axle_parser/README.md` |
| `axle_sema_facts` | L2 | The derivations several `axle_sema` pass families read and none owns: the call graph and its resolution, the one HIR→CFG descent and the unwind-site list, the place classifiers, the ownership tables, the integer window/transfer pair. Sits **below** every pass family; `check_layers.sh` pins the edges that would invert that | `crates/2-sema/axle_sema_facts/README.md` |
| `axle_sema_decisions` | L2 | The decision journal: a `Decision` per site a pass looked at, with its `Subject` (the axis asked), its `Outcome` (applied with a `Reason`, or declined with a `Blocker` naming the missing premise) and the repair each blocker suggests. A thread-local recorder, off unless a tool listens. The passes write it; `axle_cli` and `axle_mcp` read it | `crates/2-sema/axle_sema_decisions/README.md` |
| `axle_sema_core` | L2 | What the lowering and the passes over the HIR both read and neither owns: `SemanticError` with its codes and message factories, the assignability rules, the literal-integer evaluator. Walks no program and holds no state | `crates/2-sema/axle_sema_core/README.md` |
| `axle_sema_lowering` | L2 | The elaboration: `hir_builder` resolves names and types, types every expression, instantiates generics and stdlib classes and places the coercions; `lowering` is the one ordered run over the crates of a build. The only crate of sema that reads the AST, and it has no edge to the passes | `crates/2-sema/axle_sema_lowering/README.md` |
| `axle_sema_passes` | L2 | Everything done to a program once it is HIR: `hir_checks` (verify), `hir_passes` (rewrite), `hir_analyses` (stamp) and `pipeline`, the one ordered run of the four pass tables. Depends on no AST crate and not on the lowering: a pass cannot ask how the HIR was produced | `crates/2-sema/axle_sema_passes/README.md` |
| `axle_sema` | L2 | The public API of semantic analysis (`analyze*`, `AnalyzeOptions`) and the driver that lowers, then runs the passes on a program lowering left clean | `crates/2-sema/axle_sema/README.md` |
| `axle_project` | L3 | Package model shared by CLI + LSP: `axle.toml` manifest (including `[profile]` and the `[package] axle` version requirement, `version_req::enforce`), import graph, dependencies-first source merge (the CLI's single translation unit), per-file `ProjectModel` (LSP), `layout::` canonical package-layout spellings. Depends only on `axle_common` / `axle_diagnostics` / `axle_ast` / `axle_hir_core` / `axle_lexer` / `axle_parser` | `crates/6-tools/axle_project/README.md` |
| `axle_fmt` | L3 | Source formatter (driver-shared tool): tokenize + parse, AST → Wadler/Prettier-style `Doc`, render under `FmtConfig`; the line diff both reporting drivers show. Called by `axle_cli` (`axle fmt`), `axle_lsp` (`textDocument/formatting`) and the MCP's `axle_fmt` tool; depends on `axle_project` for the one project-model → config conversion (`config_for_project`), and never reaches sema or codegen | `crates/6-tools/axle_fmt/README.md` |
| `axle_codegen_lowering` | L3 | The lowering: HIR → LLVM modules through `axle_codegen_llvm_kernel`'s doors (it names no LLVM type, and `inkwell` is absent from its manifest). It runs no pass, emits no object and links nothing | `crates/3-codegen/axle_codegen_lowering/README.md` |
| `axle_codegen` | L3 | The back end's driver: has `axle_codegen_lowering` write the modules, folds the foreign bitcode in, runs the pass pipeline and emits the object files it hands to `axle_link` | `crates/3-codegen/axle_codegen/README.md` |
| `axle_link` | L3 | Object files → executable: the Axle archive search, the Windows system libraries, the link line. Depends on `axle_common` alone and names no back end; the in-process linker is lent by its caller | `crates/3-codegen/axle_link/README.md` |
| `axle_runtime` | L3 | libaxle_runtime.a: arena, refcount, mutex, exception, FFI | `crates/4-runtime/axle_runtime/README.md` |
| `axle_reactor` | L3 | libaxle_reactor.a: the IO readiness queue, reached from the runtime by C symbol so `polling` — and through it `std` — stays out of the runtime's graph. A separate archive for the same reason as the four-stem rule: an archive is taken all or nothing, and a program that parks on no IO links none of it | `crates/4-runtime/axle_reactor/README.md` |
| `axle_stdlib` | L3 | Stdlib .axle + embedded bitcode + native FFI | `crates/5-stdlib/axle_stdlib/README.md` |
| `axle_stdlib_macros` | L3 | `#[axle_native]` proc-macro | `crates/5-stdlib/axle_stdlib_macros/README.md` |
| `axle_tls` | L3 | libaxle_tls.a: `rustls` behind a C surface, so a program naming no TLS symbol links none of the stack | `crates/5-stdlib/axle_tls/README.md` |
| `axle_cli` | L4 | `axle` executable (clap), pipeline orchestration | `crates/6-tools/axle_cli/README.md` |
| `axle_lsp` | L4 | Language Server Protocol (tower-lsp). See [`../lsp/`](../lsp/) | `crates/6-tools/axle_lsp/README.md` |
| `axle_bench` | L4 | Benchmarking + profiling (perf, flamegraphs, blondie/inferno) | `crates/6-tools/axle_bench/README.md` |
| `axle_toolchain` | L4 | The `axle-toolchain` binary: downloads the Windows SDK and MSVC runtime import libraries from Microsoft into a sysroot (`xwin`). Its own binary so the compiler links no network client, and it depends on no `axle_*` crate, so it builds without LLVM. Run by `axle toolchain install`. | `crates/6-tools/axle_toolchain/README.md` |
| `axle_doc` | L4 | `axle_doc` binary — scans `crates/5-stdlib/axle_stdlib/axle/`, extracts doc-comments via `axle_lexer`, emits one JSON per module (+ `index.json`) into the docs site's generated reference directory (web/apps/docs/src/content/reference/, produced by `pnpm gen` and gitignored), which the site renders | `crates/7-dev/axle_doc/README.md` |
| `axle_doccheck` | L4 | `axle_doccheck` binary + library — the documentation watchdog. Reads the two markdown trees and the compiler's *closed* namespaces (error catalogue, watchdog directory, HIR enums, crate manifests) as plain text, so it runs whether or not the compiler builds. Depends on no compiler crate, deliberately: a doc gate that needs a green build is unavailable exactly when it is needed | `crates/7-dev/axle_doccheck/README.md` |
| `axle_stdlib_drift` | L4 | Answers whether the `stdlib.bc` / `stdlib_meta.bin` a driver embedded still describe the tree on disk. Separate from `axle_stdlib` for a link reason, not an organisational one: that crate also produces the staticlib linked into every compiled program, and re-hashing the tree names `std::fs` / `std::path` — one such name in that object costs every binary `std`'s panic hook and backtrace reader, since an archive is taken all or nothing | `crates/6-tools/axle_stdlib_drift/README.md` |
| `axle_mcp` | L4 | `axle-mcp` MCP server fronting the compiler-as-a-library: verdict-first, token-thin tools (build / diagnostics / `.ll` / HIR queries) returning small bounded JSON envelopes instead of shelling out to `axle` and re-reading multi-thousand-line dumps | `crates/7-dev/axle_mcp/README.md` |
| `axle_sema_testkit` | L4 | The test harness the sema crates share: it compiles a source through the public API and hands back the program or the diagnostics. A crate of its own because a `#[cfg(test)]` module is invisible to another crate's tests; named by `[dev-dependencies]` only | `crates/7-dev/axle_sema_testkit/README.md` |
| `axle_internal_lint` | L4 | The invariants of `CONVENTIONS.md` asked of a **syntax tree** rather than of text — the half of enforcement a grep cannot hold, since a text scanner is written against one spelling of a shape and rustfmt is free to produce another. Reads this repository's own `.rs` and `.axle`; lints no Axle program | `crates/7-dev/axle_internal_lint/README.md` |

> The single sema entry point is `axle_sema::analyze_with_opts(&Program, AnalyzeOptions) -> Result<HirProgram, Vec<SemanticError>>`.
> It builds a `Lowering` and hands it to `driver::SemaPipeline`, which runs it and then, on a clean program, `axle_sema_passes::pipeline::ProgramRun`. Together they drive:
> - AST→HIR lowering
> - `hir_checks::*` blocking diagnostics (sequenced as data by the schedule table in `pipeline/checks_schedule.rs`, run by `axle_sema_kernel`'s `Pipeline`)
> - `hir_passes::*` HIR rewrites
> - `hir_analyses::*` read-only stamps
>
> See [`../sema/pipeline/overview.md`](../sema/pipeline/overview.md).

## Layers

```
          no [dependencies] edge reaches a higher layer — R-01, check_layers.sh

  L4  handlers          axle_cli · axle_lsp · axle_bench · axle_doc ·
                         axle_doccheck · axle_stdlib_drift · axle_mcp ·
                         axle_internal_lint · axle_toolchain ·
                         axle_sema_testkit
                                       │
  L3  infrastructure    axle_project · axle_fmt · axle_codegen_kernel ·
                         axle_codegen_llvm_kernel · axle_codegen_lowering ·
                         axle_codegen · axle_link · axle_runtime ·
                         axle_reactor · axle_stdlib ·
                         axle_stdlib_macros · axle_tls
                                       │
  L2  analysis           axle_lexer · axle_parser · axle_sema_facts · axle_sema_ownership · axle_sema_decisions · axle_sema_core · axle_sema_lowering · axle_sema_passes · axle_sema
                                       │
  L1  trees               axle_ast · axle_hir · axle_hir_exports
                                       │
  L0  vocabulary          axle_common · axle_diagnostics · axle_interval · axle_hir_core ·
                          axle_sema_kernel (kept here while the HIR stores its `Dbc`
                          rows; R-09 — references no Axle domain type)
```

- **L0 (vocabulary)** — what every phase names: ids, types, verdicts, `Span`, the interval algebra; plus `axle_sema_kernel`, the one kernel the HIR stores rows of (R-09)
- **L1 (trees)** — the AST and the HIR; pure, no side effects, types + traits only
- **L2 (analysis)** — pure functions on L1 structures (lexer, parser, sema)
- **L3 (infrastructure)** — concrete implementations (LLVM codegen, runtime FFI, stdlib) + front-end support shared by the drivers (project/module resolution, source formatting)
- **L4 (handlers)** — user entry points (CLI, LSP, bench, doc generator, MCP server)

## Architectural rules (R-01 … R-09)

### R-01 — Zero circular dependencies
`tools/watchdogs/check_layers.sh` validates in CI. A `[dependencies]` block only mentions crates of layer ≤ its own: a same-layer edge is allowed (`axle_parser` → `axle_lexer`, `axle_stdlib` → `axle_runtime`), a higher one is not, bar the three kernel edges to `axle_common` that the gate allowlists (R-09). `[dev-dependencies]` are not read by the gate and do reach upward (`axle_sema` tests use `axle_stdlib`). The script also pins `axle_project`'s edges: it must not depend on `axle_sema`, `axle_codegen`, `axle_runtime`, `axle_cli`, or `axle_lsp` — project resolution stops at the parser.

### R-02 — L2 = pure functions
No disk/network I/O, no mutable global state, no `process::exit`. Diagnostics are returned.

### R-03 — Single source for shared types
`Span`/`SourceId`/`SourceMap` → `axle_diagnostics`. `NodeId`/ABI constants → `axle_common`. `AxleType` → `axle_ast`. `TypeId`/`HirType`/the verdicts → `axle_hir_core`. `HirProgram` → `axle_hir`.

### R-04 — ABI names in `axle_common::abi`
All runtime symbols are `pub const &str` in `axle_common::abi`. Never hand-typed string literals on the codegen or runtime side.

### R-05 — `IR → object` stays in `axle_codegen::binary`, `object → binary` in `axle_link`
`axle_cli` orchestrates, doesn't shell-exec `llc` / `lld` directly. Nor does
`axle_codegen`: LLD is **linked into the compiler** and called through
`axle_codegen_llvm_kernel::machine::lld_link`, so a Windows image needs no `lld-link.exe` on the
user's `PATH`. Held by `axle_internal_lint`'s `lld-reached-outside-door` rule.
The Unix path still spawns `cc`, which is not the linker but what supplies
`crt1.o`, the dynamic loader and the sysroot paths.

`axle_link` builds the link line and names no back end: it depends on
`axle_common` alone, and the linker that runs in the compiler's process is lent
to it by `axle_codegen` (`CoffLinker`). Held by `tools/watchdogs/check_layers.sh`,
whose rows refuse `axle_link` an edge to the LLVM kernel, to `inkwell` and to the
HIR though each of them descends.

### R-06 — the back end reads the HIR and nothing above it
`axle_codegen_lowering` and `axle_codegen` depend only on `axle_common` + `axle_diagnostics` + `axle_interval` + `axle_hir_core` + `axle_hir` + `axle_hir_exports` among the domain crates, plus the kernels (`axle_codegen_kernel`, `axle_codegen_llvm_kernel`) and `axle_link`.
Never `axle_ast` / `axle_sema` / `axle_parser` / `axle_lexer` in either `Cargo.toml` `[dependencies]`.

Between the two the edge runs one way: the driver names the lowering, and the lowering names no driver.

### R-07 — Layer declaration in every `lib.rs`
```rust
//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L0), axle_diagnostics (L0), axle_hir_core (L0), axle_interval (L0), axle_sema_kernel (L0).
```

The header exists because the directory tree and the layer model are different
partitions and disagree exactly at the kernels, which are filed under the
phase that consumes them — so `crates/0-base/axle_hir` depending on
`crates/2-sema/axle_sema_kernel` reads as an upward edge and is not one. The
declaration answers that where the question is asked.

`tools/watchdogs/check_layer_declaration.sh` enforces both lines **and**
cross-checks the `Depends on:` list against the manifest's `[dependencies]`:
adding an `axle_*` dependency fails the gate until the header names it. Without
the cross-check the header is an ordinary comment about a list that changes, and
rots on the first edit (CONV-031). `[dev-dependencies]` are out of scope — a
test edge is not a layering edge, which is why `axle_sema_facts` can depend on
`axle_sema` for its test harness alone.

### R-08 — `axle_runtime` is linked into user binaries
`crate-type = ["staticlib", "rlib"]`. The `staticlib` produces `libaxle_runtime.a`, linked by `axle_link` (via `lld`) into every user binary. The `rlib` is also depended on by `axle_cli`, `axle_lsp`, `axle_stdlib` (and, dev-only, the sema / codegen test suites) for shared type definitions (`AxleException`, `marshal::*`, class-name constants consumed by `axle_hir_exports`). What R-08 actually forbids is _string-literaling runtime symbol names on the compiler side_ — those go through `axle_common::abi::*`.

### R-09 — kernel crates stay Axle-agnostic
The kernel crates (`axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`, `axle_codegen_llvm_kernel`) hold *mechanism*, not *policy*: an interval algebra, a generic pass scheduler, a monotone fixpoint engine, an LLVM IR builder. They reference no Axle domain type (`HirProgram`, `HirExpr`, `AxleType`, …), and beyond `inkwell` and LLVM's archives they depend on **one half** of `axle_common`.

The rule is about modules, not crates, because the crate holds both kinds. `IntKind` / `IntBits`, `strength_reduce`, `word` and `edit_distance` are mechanism — a width, an extension rule, the number theory of a magic multiply, a machine word's byte order, a string metric — and name no language, so a kernel reads them. `axle_common::limits`, `axle_common::abi` and `axle_common::word_access` are policy: `limits` states where a field of an *Axle* object lives (a dynamic array's `[cap|len]` prefix, a `Shared<T>`'s refcount header, a string's tagged length), `abi` names the symbols of Axle's runtime, and `word_access` names the word intrinsics an Axle program calls. A kernel that reads any of them is one a back end for another language cannot reuse, which is the whole of the rule. That half is what separates a mechanism worth extracting from a second copy of the back end. `axle_sema` / `axle_codegen` build their policy on top. `tools/watchdogs/check_l0_purity.sh` greps their sources and manifests; `tools/watchdogs/check_layers.sh` pins the forbidden edges. This is what makes the mechanic reusable and testable in isolation from Axle's semantics.

## Centralised strings

| Kind | Location |
|---|---|
| Codegen error messages | `axle_codegen_lowering::error::msg::*` |
| Sema error messages | `SemanticError::*` factories |
| ABI constants | `axle_common::abi::*` |
| LLVM labels | `axle_codegen_lowering::labels::*` |

No multi-line `format!(` at diagnostic sites. `grep` must return zero results.

## Toolchain

| Tool | Version |
|---|---|
| Rust | `1.94.1` — pinned in `rust-toolchain.toml`, whose channel is the one that ships LLVM 21.1.8 |
| LLVM | 21 (`llvm21-1` via `inkwell`) |
| `lld` | 21 |

```bash
# Linux
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21
# macOS
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)
```

## See also

- [`pipeline.md`](pipeline.md) — how the crates fit together
- [`kernels.md`](kernels.md) — the kernels in detail (R-09 mechanism)
- Detailed setup: project root `README.md`
