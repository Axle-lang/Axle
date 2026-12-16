# Architecture

This document is the map of the Axle compiler: the pipeline, the layered crate workspace, and the one contract everything is built to protect. For the exhaustive internals — pass by pass, field by field — see [`docs/internal/`](docs/internal/README.md), which is written to be read *before* the source.

---

## The founding contract

> **Sema decides, codegen transcribes.**

A *shape decision* — does this allocation go on the stack or the heap? is this loop unrollable? is this index provably non-negative? — is made once, by a semantic-analysis pass, and **stamped as a field on the HIR**. The backend never re-derives it; it reads the stamped field and emits code.

This is not a stylistic preference. If codegen re-computed a fact that sema already knew, the two could diverge silently, and the binary would stop honouring the semantics the front-end verified — the costliest class of compiler bug (IR corruption with no diagnostic). Keeping the decision in exactly one place is what makes the memory model, the exception model, and the optimisations trustworthy.

Every other rule in [`.claude/rules/CONVENTIONS.md`](.claude/rules/CONVENTIONS.md) follows from this contract or protects it.

---

## The pipeline

```
             ┌──────────────────────────────────────────────────────────────┐
 project ──▶ │ axle_project: axle.toml + import graph → one merged unit      │
             └──────────────────────────────────────────────────────────────┘
   │
   ▼
 .axle ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──codegen──▶ LLVM IR ──lld──▶ native binary
                                          │
                                          ├─ ownership analysis      (borrow / mut / own)
                                          ├─ escape analysis         (which of 4 tiers)
                                          ├─ exception analysis      (the `! E` contract)
                                          ├─ type checking + inference
                                          └─ … every result stamped on the HIR
```

- **Lexer** (`logos`) turns source bytes into `Vec<SpannedToken>`.
- **Parser** (recursive descent + Pratt) builds the AST.
- **Sema** lowers AST → HIR and runs the analysis walkers, stamping every shape decision.
- **Codegen** lowers HIR → LLVM IR through the `axle_codegen_llvm_kernel` builder (`inkwell`), emits an object file, and links with `lld`.
- **Runtime** (`libaxle_runtime.a`) provides the C-ABI primitives the emitted code calls: arena, refcount, mutex, exception machinery, FFI.

Exceptions, strings, and generics are **not** separate phases — they are HIR variants handled by focused codegen lowerers.

---

## The layered workspace

Thirty-nine crates are filed in five layers. A `[dependencies]` edge never reaches a **higher** layer than its own crate: L4 → L3 → L2 → L1 → L0, and a crate may also depend on a crate of its own layer (`axle_parser` on `axle_lexer`, `axle_fmt` on `axle_project`). Climbing is a CI failure (`tools/watchdogs/check_layers.sh`).

No edge climbs. A kernel sits on the layer of the crates that drive it: the two codegen kernels on L3 beside `axle_codegen_lowering`.

`axle_sema_kernel` is the one kernel still on L0, because `axle_hir` (L1) stores its `Dbc` rows. That edge descends, though it reads as sideways in the directory tree because the kernel is filed under `crates/2-sema/`.

`[dev-dependencies]` are outside the rule: a test edge is not a layering edge, so `axle_sema`'s tests may pull in `axle_stdlib` (L3). The rules and the exceptions are in [`crate-layout.md`](docs/internal/overview/crate-layout.md).

```
L4  DRIVERS       axle_cli · axle_lsp · axle_bench · axle_stdlib_drift · axle_toolchain
                  (dev only) axle_doc · axle_doccheck · axle_internal_lint · axle_mcp · axle_sema_testkit
     │            pipeline orchestration, the CLI, the language server, tooling
     ▼
L3  BACK-END      axle_codegen_lowering · axle_codegen · axle_link · axle_runtime · axle_reactor
     │            · axle_stdlib · axle_stdlib_macros · axle_tls · axle_project
     │            · axle_fmt
     │            HIR → LLVM IR → object → binary; the C-ABI runtime and the two archives
     │            it reaches by symbol; the stdlib; the formatter
     ▼
L2  FRONT-END     axle_lexer · axle_parser · axle_sema_facts · axle_sema_ownership · axle_sema_decisions · axle_sema_core · axle_sema_lowering · axle_sema_passes · axle_sema
     │            tokenize → AST → HIR + analysis walkers (side-effect free)
     ▼
L1  TREES         axle_ast · axle_hir · axle_hir_exports
     │            the AST, the HIR and what a precompiled library exports of it
     ▼
L0  VOCABULARY    axle_common · axle_diagnostics · axle_interval · axle_hir_core
                  · axle_sema_kernel
                  what every phase names — ids, types, verdicts, Span, the interval
                  algebra — and the one kernel the HIR stores rows of
```

| Layer | Crate | Role |
|---|---|---|
| **L0** vocabulary | [`axle_common`](crates/0-base/axle_common/) | Shared constants, ABI symbol names, limits, `NodeId` |
| | [`axle_diagnostics`](crates/0-base/axle_diagnostics/) | `Span` / `SourceId` / `SourceMap` / `SourceSpan` |
| | [`axle_hir_core`](crates/0-base/axle_hir_core/) | The vocabulary of the HIR — ids, types, operators, verdicts, stamps, the builtin tables — naming no node |
| | [`axle_interval`](crates/0-base/axle_interval/) | The integer interval domain and the window obligation: pure algebra, stored by the HIR and solved over by the sema kernel |
| | [`axle_sema_kernel`](crates/2-sema/axle_sema_kernel/) | Pass scheduler, monotone fixpoint engines, the relational domain, CFG/dominators, scope stack — reusable apart from Axle |
| **L1** trees | [`axle_ast`](crates/0-base/axle_ast/) | AST nodes + visitor traits (pure, zero external deps) |
| | [`axle_hir`](crates/0-base/axle_hir/) | Resolved, typed HIR — the sema↔codegen contract: the tree, the program and what walks or rebuilds them |
| | [`axle_hir_exports`](crates/0-base/axle_hir_exports/) | What a precompiled library exports to the compilations that import it: the schema, its codec and its lookups |
| **L2** front end and analysis | [`axle_lexer`](crates/1-frontend/axle_lexer/) | Source bytes → tokens (`logos`) |
| | [`axle_parser`](crates/1-frontend/axle_parser/) | Tokens → AST |
| | [`axle_sema_facts`](crates/2-sema/axle_sema_facts/) | The derivations several sema pass families read and none owns — call graph, HIR→CFG descent, place classifiers, ownership tables, integer transfers |
| | [`axle_sema_ownership`](crates/2-sema/axle_sema_ownership/) | The exactly-once release engine: the ledger, the exit frames, the reach relation, the decision rule table — generic over names and plans, verdicts from `axle_hir_core` |
| | [`axle_sema_decisions`](crates/2-sema/axle_sema_decisions/) | The decision journal: what each pass concluded at a site and what it refused, with the premise it lacked |
| | [`axle_sema_core`](crates/2-sema/axle_sema_core/) | What the lowering and the passes over the HIR both read — the diagnostic type and its codes, assignability, the literal-integer evaluator |
| | [`axle_sema_lowering`](crates/2-sema/axle_sema_lowering/) | AST → typed, resolved HIR — names, types, overloads, generics, coercions. The only sema crate that reads the AST; no edge to the passes |
| | [`axle_sema_passes`](crates/2-sema/axle_sema_passes/) | Everything done to a program once it is HIR — the checks, the rewriting passes, the analyses that stamp what codegen reads, and the tables that order them. No edge to the AST |
| | [`axle_sema`](crates/2-sema/axle_sema/) | The public API of semantic analysis and its driver: lower, then run the passes |
| **L3** back-end | [`axle_project`](crates/6-tools/axle_project/) | `axle.toml` + import-graph resolution, shared by CLI & LSP |
| | [`axle_fmt`](crates/6-tools/axle_fmt/) | Source formatter (tokenize + parse → Doc → text) |
| | [`axle_codegen_kernel`](crates/3-codegen/axle_codegen_kernel/) | The back end's neutral core: scoped caches, the release walk above a floor, the builtin router. No dependency |
| | [`axle_codegen_llvm_kernel`](crates/3-codegen/axle_codegen_llvm_kernel/) | The guarded `FnBuilder` over `inkwell`: terminator / φ / type guards, fallible downcasts |
| | [`axle_codegen_lowering`](crates/3-codegen/axle_codegen_lowering/) | The lowering: HIR → LLVM modules (through `axle_codegen_llvm_kernel`) |
| | [`axle_codegen`](crates/3-codegen/axle_codegen/) | The back end's driver: lowered modules → pass pipeline → object |
| | [`axle_link`](crates/3-codegen/axle_link/) | Object files → binary (`lld`): the archive search, the system libraries, the link line. Names no back end |
| | [`axle_runtime`](crates/4-runtime/axle_runtime/) | `libaxle_runtime.a`: arena, refcount, locks, exception, FFI |
| | [`axle_reactor`](crates/4-runtime/axle_reactor/) | `libaxle_reactor.a`: the IO readiness queue, reached from the runtime by C symbol so that `polling` — and through it `std` — stays out of the runtime's dependency graph |
| | [`axle_stdlib`](crates/5-stdlib/axle_stdlib/) | Standard library (`.axle` modules + `#[axle_native]` shims) |
| | [`axle_stdlib_macros`](crates/5-stdlib/axle_stdlib_macros/) | The `#[axle_native]` proc-macro backing the stdlib FFI layer |
| | [`axle_tls`](crates/5-stdlib/axle_tls/) | `libaxle_tls.a`: rustls behind a C surface, so a program that names no TLS symbol links none of it |
| **L4** drivers | [`axle_cli`](crates/6-tools/axle_cli/) | The `axle` binary — pipeline orchestration + CLI |
| | [`axle_lsp`](crates/6-tools/axle_lsp/) | The `axle-lsp` language server |
| | [`axle_bench`](crates/6-tools/axle_bench/) | Benchmark + profile harness |
| | [`axle_toolchain`](crates/6-tools/axle_toolchain/) | The `axle-toolchain` binary: downloads the Windows SDK and MSVC runtime import libraries from Microsoft. Its own binary so that the compiler links no network client; it depends on no `axle_*` crate |
| | [`axle_doc`](crates/7-dev/axle_doc/) | *(dev)* Stdlib doc-comment extractor → reference pages |
| | [`axle_doccheck`](crates/7-dev/axle_doccheck/) | *(dev)* Reference watchdog — every citation in `docs/internal/`, `docs/public/` **and every Rust comment** resolves, plus the mesh and coverage readings |
| | [`axle_internal_lint`](crates/7-dev/axle_internal_lint/) | *(dev)* The `CONVENTIONS.md` invariants, asked of the syntax tree |
| | [`axle_mcp`](crates/7-dev/axle_mcp/) | *(dev)* MCP server exposing tooling endpoints |
| | [`axle_sema_testkit`](crates/7-dev/axle_sema_testkit/) | *(dev)* The source-to-HIR test harness the sema crates share, a dev-dependency only |
| | [`axle_stdlib_drift`](crates/6-tools/axle_stdlib_drift/) | Are the stdlib artefacts a driver embeds still the sources on disk? Its own crate because the tree walk names `std::fs`, which cannot live in the archive every compiled program links |
| _(dev, outside the workspace)_ | [`axle_fuzz`](crates/7-dev/axle_fuzz/) | Nightly-only `cargo-fuzz` harnesses for the front-end + runtime |
| | [`axle_fuzz_kernel`](crates/7-dev/axle_fuzz_kernel/) | Nightly-only harnesses for the L0 mechanism that is pure algebra; depends on `axle_common`, `axle_interval`, `axle_sema_kernel` and `axle_codegen_kernel` alone, so a kernel that stops being self-contained fails to build there |

**Why the isolation matters:** each crate can be worked on — and tested — independently; incremental builds stay fast; a crate can be replaced without rewriting its neighbours.

The kernels are deliberately **Axle-agnostic**: they name no HIR, AST, or Axle type, so the pass scheduler, the fixpoint engine, and the IR builder stay reusable and testable apart from the language's semantics (enforced by `tools/watchdogs/check_l0_purity.sh`).

---

## The memory model

Escape analysis routes every allocation to one of four tiers, and the compiler inserts every cleanup:

| Tier | Chosen when | Cleanup |
|------|------------|---------|
| **Stack** | The value provably stays local | Frame pop |
| **Arena** | Scoped / short-lived | O(1) bulk reset |
| **Owned heap** | Escapes its frame | Compiler-inserted free at the owner's scope exit |
| **Shared** | Crosses threads / aliased | Refcount, atomic only for a class that can reach another thread; `Weak<T>` for cycles |

Ownership is three parameter keywords (borrow / `mut` / `own`), checked by a branch-aware flow lattice. Use-after-move and double-free are compile errors.

Underneath, one sema ledger (`axle_sema_ownership`) does two things:

- grants at most one release per storage;
- reports storage acquired and never released.

One structure of the same crate answers which releases each way out of a scope runs: a return, a loop jump, a raise. No pass slices the scope stack by hand.

Full model: [`docs/internal/memory/`](docs/internal/memory/README.md).

---

## How the invariants are enforced

The architecture is not upheld by convention alone. It is mechanically gated, by two mechanisms split on what the invariant is a property *of*.

| The invariant is a property of… | Example | Mechanism |
|---|---|---|
| the **code** | no HIR walker in codegen, no `panic!`/`unwrap` in production, no `Span::dummy()`, an ABI symbol spelled inline | a rule of `axle_internal_lint`, which parses each source once and asks the syntax tree |
| the **text or the tree around the code** | layering and dependency direction, a comment's wording, a build line, a file's length, a manifest | a `tools/watchdogs/check_*.sh`, one per invariant |

The line is not tidiness: a text scanner is written against one spelling of a shape, and a formatter produces another.

Both mechanisms are themselves tested against a fixture they must reject and one they must accept. A gate nobody has watched fail proves nothing.

What each gate holds is [`docs/internal/overview/watchdogs.md`](docs/internal/overview/watchdogs.md); which mechanism enforces which `CONV-XXX` is §11 of [`.claude/rules/CONVENTIONS.md`](.claude/rules/CONVENTIONS.md).
