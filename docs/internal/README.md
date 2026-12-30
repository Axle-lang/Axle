# Axle — documentation

**What.** The design source of truth for Axle, a statically typed language compiled
to native code through LLVM. Internal compiler specs, not an index of the whole
project: each crate's own `README.md` says what that crate is.

**Why.** A page says what was decided and why; the Rust source says what happens.
When the two disagree, one of them is a bug, and the page is fixed in the same
change as the code.

**How to read it.** Find your question in [*Start from the question*](#start-from-the-question)
and go straight to that page.

## Start from the question

### The compiler, phase by phase

| You want to know | Read |
|---|---|
| Which phase does what, and in which crate | [`overview/pipeline.md`](overview/pipeline.md) |
| Which crate may depend on which | [`overview/crate-layout.md`](overview/crate-layout.md) |
| How text becomes an AST, why a parse error says what it says | [`frontend/README.md`](frontend/README.md) |
| How the AST becomes HIR | [`sema/lowering/ast-to-hir-contract.md`](sema/lowering/ast-to-hir-contract.md) |
| The order of every sema step | [`sema/pipeline/sequence.md`](sema/pipeline/sequence.md) |
| Why a program is refused (a check) | [`sema/pipeline/blocking-checks.md`](sema/pipeline/blocking-checks.md) |
| A rewrite of the HIR (inlining, LICM, drops) | [`sema/transforms/overview.md`](sema/transforms/overview.md) |
| A fact stamped on the HIR and read by codegen | [`sema/analyses/lowering-stamps.md`](sema/analyses/lowering-stamps.md) |
| How HIR becomes LLVM IR | [`codegen/README.md`](codegen/README.md) |
| Object files and linking | [`codegen/binary/linker.md`](codegen/binary/linker.md) |

### A subject of the language

| Subject | Read |
|---|---|
| Allocation, ownership, leaks, double free | [`memory/README.md`](memory/README.md) |
| `spawn`, `await`, `Future<T>`, threads | [`concurrency/README.md`](concurrency/README.md) |
| Exceptions: what carries one between functions | [`errors/failure-transport.md`](errors/failure-transport.md) |
| An `E0xxx` code | [`errors/catalogue.md`](errors/catalogue.md) |
| Traits, generics, `match type` | [`sema/typing/traits-and-generics.md`](sema/typing/traits-and-generics.md) |
| Nullable values and narrowing | [`sema/typing/nullable-narrowing.md`](sema/typing/nullable-narrowing.md) |
| What may be assigned to what | [`sema/typing/assignability.md`](sema/typing/assignability.md) |
| Vector types and auto-vectorisation | [`simd/README.md`](simd/README.md) |
| What a user can write | [`language.md`](language.md) |

### The surroundings

| You want to | Read |
|---|---|
| Ask the compiler why an optimisation did not apply | [`overview/introspection.md`](overview/introspection.md) |
| Know which test holds which contract | [`overview/test-suite.md`](overview/test-suite.md) |
| Add or understand a CI gate | [`overview/watchdogs.md`](overview/watchdogs.md) |
| Write or restructure a page | [`overview/writing-docs.md`](overview/writing-docs.md) |
| Plan commits | [`overview/commits.md`](overview/commits.md) |
| Cut a release | [`overview/releases.md`](overview/releases.md) |
| Profile a program | [`overview/profiler.md`](overview/profiler.md) |
| Work on the editor support | [`lsp/README.md`](lsp/README.md) |
| Work on the formatter | [`fmt/README.md`](fmt/README.md) |

## The compile pipeline in one picture

```text
source.axle
   │  axle_lexer, axle_parser        (1-frontend)
   ▼
AST  ── axle_ast
   │  axle_sema: lowering, checks, passes that stamp facts on the HIR
   ▼
HIR  ── axle_hir_core · axle_hir     (0-base, read by sema and codegen)
   │  axle_codegen: reads the stamps, never re-derives them
   ▼
LLVM IR ── inkwell / LLVM 21
   │  object emit, then link (axle_link)
   ▼
binary, linked with the Axle static libraries
```

## Areas

| Folder | Holds |
|---|---|
| [`overview/`](overview/pipeline.md) | pipeline, crates, kernels, ports, gates, process pages |
| [`frontend/`](frontend/README.md) | lexer, parser, AST, parse errors |
| [`sema/`](sema/README.md) | lowering, checks, transforms, analyses, typing |
| [`codegen/`](codegen/README.md) | lowering to LLVM, optimisation attributes, binary emission |
| [`memory/`](memory/README.md) | the four tiers, ownership, escape analysis, teardown |
| [`concurrency/`](concurrency/README.md) | the two backings of `Future<T>`, event loop, IO reactor, `Thread` |
| [`errors/`](errors/README.md) | error style rules, code catalogue, failure transport |
| [`runtime/`](runtime/README.md) | the `libaxle_runtime.a` contract and its modules |
| [`stdlib/`](stdlib/README.md) | one page per `std/*` module |
| [`lsp/`](lsp/README.md) | language server, editor extensions |
| [`fmt/`](fmt/README.md) | the source formatter |
| [`simd/`](simd/README.md) | vector types and builtins; the auto-vectoriser is partial |
| [`gpu/`](gpu/README.md) | GPU compute: specification only, no code |
| [`language/`](language.md) | the user-facing language spec, indexed by [`language.md`](language.md) |

The overview pages that are not in a table above:

- [`overview/philosophy.md`](overview/philosophy.md): no garbage collector, no lifetime annotations, readable source.
- [`overview/kernels.md`](overview/kernels.md): the shared engines (pass scheduler, fixpoints, intervals, guarded IR builder).
- [`overview/ports.md`](overview/ports.md): one module path, one implementation per backend, no `#[cfg]`.
- [`overview/doctrine.md`](overview/doctrine.md): why a green check is a claim.
- [`overview/doc-integrity.md`](overview/doc-integrity.md): what keeps this tree true (CONV-035, `axle_doccheck`).
- [`north-star.md`](north-star.md): the target language surface and what of it ships.

## Recommended reading order

For a first contact with the compiler:

1. **`overview/philosophy.md`**: the language choices.
2. **`overview/pipeline.md`**: how AST, HIR and LLVM fit together.
3. **`overview/crate-layout.md`**: the crates and the L0-L4 layering rules.
4. **`overview/kernels.md`**: the shared engines.
5. **`overview/ports.md`**: per-backend implementations.
6. **`north-star.md`**: the target surface.
7. **`language.md`**: the shipped user surface.

## Status convention

A page describing a feature that is not fully shipped says so at its top:

| Marker | Meaning |
|---|---|
| `> **STATUS** : SPEC ONLY` | designed, no code |
| `> **STATUS** : PARTIAL — …` | part of it ships; the header says which |
| no marker | the page describes production code |

The [`gpu/`](gpu/README.md) folder states `SPEC ONLY — NOT IMPLEMENTED` once, on
its README.

## Per-crate docs

The workspace has 39 crates, and each carries a README. Two more, `axle_fuzz` and
`axle_fuzz_kernel`, sit outside it (`exclude` in the root `Cargo.toml`) because
they are nightly-only `cargo-fuzz` targets.
`crates/7-dev/axle_fuzz/seed_corpus.sh` fills their corpus from `tests/samples/`,
since coverage-guided fuzzing converges faster from inputs that already exercise
diverse pipeline paths.

| Crate | README |
|---|---|
| `axle_common` | `crates/0-base/axle_common/README.md` |
| `axle_diagnostics` | `crates/0-base/axle_diagnostics/README.md` |
| `axle_interval` | `crates/0-base/axle_interval/README.md` |
| `axle_hir_core` | `crates/0-base/axle_hir_core/README.md` |
| `axle_hir_exports` | `crates/0-base/axle_hir_exports/README.md` |
| `axle_ast` | `crates/0-base/axle_ast/README.md` |
| `axle_hir` | `crates/0-base/axle_hir/README.md` |
| `axle_lexer` | `crates/1-frontend/axle_lexer/README.md` |
| `axle_parser` | `crates/1-frontend/axle_parser/README.md` |
| `axle_sema_kernel` | `crates/2-sema/axle_sema_kernel/README.md` |
| `axle_sema_ownership` | `crates/2-sema/axle_sema_ownership/README.md` |
| `axle_sema_facts` | `crates/2-sema/axle_sema_facts/README.md` |
| `axle_sema_decisions` | `crates/2-sema/axle_sema_decisions/README.md` |
| `axle_sema_core` | `crates/2-sema/axle_sema_core/README.md` |
| `axle_sema_lowering` | `crates/2-sema/axle_sema_lowering/README.md` |
| `axle_sema_passes` | `crates/2-sema/axle_sema_passes/README.md` |
| `axle_sema` | `crates/2-sema/axle_sema/README.md` |
| `axle_codegen_kernel` | `crates/3-codegen/axle_codegen_kernel/README.md` |
| `axle_codegen_llvm_kernel` | `crates/3-codegen/axle_codegen_llvm_kernel/README.md` |
| `axle_codegen_lowering` | `crates/3-codegen/axle_codegen_lowering/README.md` |
| `axle_codegen` | `crates/3-codegen/axle_codegen/README.md` |
| `axle_link` | `crates/3-codegen/axle_link/README.md` |
| `axle_runtime` | `crates/4-runtime/axle_runtime/README.md` |
| `axle_reactor` | `crates/4-runtime/axle_reactor/README.md` |
| `axle_stdlib` | `crates/5-stdlib/axle_stdlib/README.md` |
| `axle_stdlib_macros` | `crates/5-stdlib/axle_stdlib_macros/README.md` |
| `axle_tls` | `crates/5-stdlib/axle_tls/README.md` |
| `axle_project` | `crates/6-tools/axle_project/README.md` |
| `axle_fmt` | `crates/6-tools/axle_fmt/README.md` |
| `axle_cli` | `crates/6-tools/axle_cli/README.md` |
| `axle_lsp` | `crates/6-tools/axle_lsp/README.md` |
| `axle_bench` | `crates/6-tools/axle_bench/README.md` |
| `axle_stdlib_drift` | `crates/6-tools/axle_stdlib_drift/README.md` |
| `axle_toolchain` | `crates/6-tools/axle_toolchain/README.md` |
| `axle_doc` | `crates/7-dev/axle_doc/README.md` |
| `axle_doccheck` | `crates/7-dev/axle_doccheck/README.md` |
| `axle_internal_lint` | `crates/7-dev/axle_internal_lint/README.md` |
| `axle_mcp` | `crates/7-dev/axle_mcp/README.md` |
| `axle_sema_testkit` | `crates/7-dev/axle_sema_testkit/README.md` |
| `axle_fuzz` | `crates/7-dev/axle_fuzz/README.md` |
| `axle_fuzz_kernel` | `crates/7-dev/axle_fuzz_kernel/README.md` |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| GPU compute (`@gpu`, kernels, fat binary) | SPEC ONLY: no GPU code in `crates/` | A backend under `crates/3-codegen/` and a runtime ABI in `crates/4-runtime/`, as specified in [`gpu/`](gpu/README.md) |
| Auto-vectorisation | PARTIAL: the typed vector surface, the builtins and the dispatch kernels are wired; the sema rewrite covers a subset of loops | [`simd/auto-vectorize.md`](simd/auto-vectorize.md) |
