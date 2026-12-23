# Axle — documentation

Internal compiler specs. Not an index of the whole project — per-crate
"what is this crate" docs live in each crate's `README.md`.

**What this tree is.** The design source of truth for Axle, a statically typed
language compiled to native code through LLVM. Each page says what was decided
and why; the Rust source says what happens. When the two disagree, one of them
is a bug, and the page is fixed in the same change as the code.

**How it is organised.** Three questions get three kinds of page:

| Question | Where it is answered |
|---|---|
| What is the language a user writes? | [`language.md`](language.md) and [`language/`](language/) |
| How does the compiler turn it into a binary? | [`overview/pipeline.md`](overview/pipeline.md), then the area folders |
| What is decided but not yet built? | [`north-star.md`](north-star.md) and each page's `Limits / Uncabled` section |

The compile pipeline, in one picture:

```text
source.axle
   │  axle_lexer, axle_parser        (1-frontend)
   ▼
AST  ── axle_ast
   │  axle_sema: lowering, checks, passes that stamp facts on the HIR
   ▼
HIR  ── axle_hir_core · axle_hir       (0-base, read by sema and codegen)
   │  axle_codegen: reads the stamps, never re-derives them
   ▼
LLVM IR ── inkwell / LLVM 21
   │  object emit, in-process lld
   ▼
binary, linked with the four runtime staticlibs
```

## Recommended reading order

1. **`overview/philosophy.md`** — language philosophy (no GC, no lifetime annotations, readable source)
2. **`overview/pipeline.md`** — how AST → HIR → LLVM fits together
3. **`overview/crate-layout.md`** — the 39 crates and the L0-L4 layering rules
4. **`overview/kernels.md`** — the kernels (pass scheduler, fixpoint / interval domain, the back end's neutral core, guarded IR builder)
5. **`overview/ports.md`** — how one module path gets a per-backend implementation with no `#[cfg]`
6. **`north-star.md`** — the coherent target surface (trait / `=>` / bounds / `match type` / `@derive`) and what is shipped vs design-only
7. **`language.md`** — the shipped user surface: an index over one page per area in [`language/`](language/)

## Areas

| Area | Contents |
|---|---|
| [`overview/`](overview/) | Philosophy + pipeline + layering + kernels + [introspection](overview/introspection.md) (asking the compiler *why* an optimisation did not apply) + [the test suite](overview/test-suite.md) (which surface holds which contract) + [doctrine](overview/doctrine.md) (why a green check is a claim, with the bug behind each rule) + [doc integrity](overview/doc-integrity.md) (what keeps this tree true: CONV-035, `axle_doccheck`, the mesh and coverage readings) + [profiler](overview/profiler.md) (`axle profile`: the instrumented call tree, from the emitted hooks to the flamegraphs, and where it stops) + [writing a page](overview/writing-docs.md) (what a page has to be for the gate to have something worth keeping true) + [commits](overview/commits.md) (the plan before the first commit, one subject per commit, the branch order, and verifying each commit compiles alone) + [ports](overview/ports.md) (one module path, one implementation per declared backend) + [releases](overview/releases.md) (a tag is a version, a release has a name that says what changed, and where each is written) + [watchdogs](overview/watchdogs.md) (what each CI gate holds, and the harness that proves it still looks for something) |
| [`memory/`](memory/) | Memory model: 4 tiers, ownership, escape analysis (flagship) |
| [`concurrency/`](concurrency/) | The two backings of `Future<T>` (a task with a stack, a coroutine frame), the spawn backing, the coroutine lifecycle, event loop, handle space, IO reactor, `Thread` |
| [`frontend/`](frontend/) | Lexer, parser and AST: total and recovering, speculation, signposted parse errors, the constructs of other languages refused by name |
| [`sema/`](sema/) | Sema internals: pipeline, transforms, checks, analyses |
| [`codegen/`](codegen/) | LLVM codegen: lowering, optimization, binary emission |
| [`lsp/`](lsp/) | Language Server Protocol: capabilities, semantic tokens, completion, identifier spans, VS Code extension |
| [`fmt/`](fmt/) | Source formatter (`axle_fmt`): Wadler/Prettier-style pretty-printer, stops at the parser |
| [`simd/`](simd/) | SIMD types + auto-vectorize (PARTIAL) |
| [`gpu/`](gpu/) | GPU compute (SPEC ONLY) |
| [`errors/`](errors/) | Error code catalogue + style guide |
| [`runtime/`](runtime/) | libaxle_runtime contract (console, lang, …) |
| [`stdlib/`](stdlib/) | Per-module stdlib specs (collections, io, net, …) |
| [`language.md`](language.md) + [`language/`](language/) | User-facing language spec — `language.md` is the index, one page per area under `language/` (declarations, types, modules & imports, classes, traits, enums, expressions, exceptions, concurrency, resources, interop, unimplemented) |

## Status convention

Every file describing a not-yet-fully-shipped feature carries a
`> **STATUS** : SPEC ONLY` or `> **STATUS** : PARTIAL — …` header.
Files without a marker describe production code.

## Per-crate docs

The workspace has 39 crates. Two more — `axle_fuzz` and
`axle_fuzz_kernel` — sit outside it (`exclude` in the root `Cargo.toml`)
because they are nightly-only `cargo-fuzz` targets; `crates/7-dev/axle_fuzz/seed_corpus.sh`
fills their corpus from `tests/samples/`, since coverage-guided fuzzing
converges faster from inputs that already exercise diverse pipeline paths.
Each crate carries its own README :

| Crate | README |
|---|---|
| `axle_common` | `crates/0-base/axle_common/README.md` |
| `axle_diagnostics` | `crates/0-base/axle_diagnostics/README.md` |
| `axle_interval` | `crates/0-base/axle_interval/README.md` |
| `axle_hir_core` | `crates/0-base/axle_hir_core/README.md` |
| `axle_lexer` | `crates/1-frontend/axle_lexer/README.md` |
| `axle_parser` | `crates/1-frontend/axle_parser/README.md` |
| `axle_ast` | `crates/0-base/axle_ast/README.md` |
| `axle_hir` | `crates/0-base/axle_hir/README.md` |
| `axle_sema_facts` | `crates/2-sema/axle_sema_facts/README.md` |
| `axle_sema_decisions` | `crates/2-sema/axle_sema_decisions/README.md` |
| `axle_sema_kernel` | `crates/2-sema/axle_sema_kernel/README.md` |
| `axle_sema_core` | `crates/2-sema/axle_sema_core/README.md` |
| `axle_sema_lowering` | `crates/2-sema/axle_sema_lowering/README.md` |
| `axle_sema_passes` | `crates/2-sema/axle_sema_passes/README.md` |
| `axle_sema` | `crates/2-sema/axle_sema/README.md` |
| `axle_project` | `crates/6-tools/axle_project/README.md` |
| `axle_fmt` | `crates/6-tools/axle_fmt/README.md` |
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
| GPU compute (`@gpu`, kernels, fat binary) | SPEC ONLY: no GPU code in `crates/` | A new backend under `crates/3-codegen/` and a runtime ABI in `crates/4-runtime/`, as specified in [`gpu/`](gpu/) |
| Auto-vectorize and SIMD multi-version dispatch | PARTIAL: see [`simd/`](simd/) for the shipped subset | The `VectorOp` builtins in codegen and the runtime dispatch kernels, as described in [`simd/`](simd/) |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| SIMD row: the `VectorOp` builtins and dispatch kernels are where it "would plug in" | Both already exist and are wired: codegen `vector_builtins`, runtime `simd_dispatch` | wrong | `crates/3-codegen/axle_codegen_lowering/src/vector_builtins/mod.rs`, `crates/4-runtime/axle_runtime/src/simd_dispatch/mod.rs` |
| Area table: `simd/` is "SIMD types + auto-vectorize (PARTIAL)" | `simd/README.md` STATUS: typed surface is shipped; only the sema auto-vectoriser is PARTIAL | contradiction (`simd/README.md`) | `docs/internal/simd/README.md` |
| Status convention: unshipped pages carry `> **STATUS** : SPEC ONLY` | `gpu/` pages carry no STATUS line; `gpu/README.md` uses a bare `SPEC ONLY — NOT IMPLEMENTED` blockquote | contradiction (`gpu/README.md`) | `docs/internal/gpu/README.md` |
