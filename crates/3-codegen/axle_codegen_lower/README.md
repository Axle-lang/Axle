# axle_codegen_lower — HIR → LLVM modules

**Layer L3** — the lowering of a typed HIR program into in-memory LLVM modules.

Translates [`axle_hir::HirProgram`] into LLVM IR through
[`axle_codegen_llvm_kernel`] and returns the module. It runs no pass pipeline,
emits no object and links nothing: [`axle_codegen`] does those to what this
crate returns.

It names no LLVM type of its own: `inkwell` is absent from this crate's
manifest, so a file reaching for one does not compile. Everything comes out of
the kernel's `ir::Context` — the module it opens, the builder it emits
through, and the `types::Types` family the type mapper reads.

| Entry point | Purpose |
|---|---|
| `compile_hir_to_module` | one program, one module, default options |
| `compile_hir_to_module_with_meta` | the same, with the stdlib metadata the runtime roles are resolved through |
| `compile_hir_to_module_with_meta_and_opts` | the general door: takes `CodegenOptions` |
| `CodegenOptions`, `OptLevel` | what a run is tuned by |
| `units::UnitPlan` | the share of the program one module emits |
| `labels` | the one place an LLVM label is spelled (CONV-006) |
| `attribution` | which lowered node produced which SSA value |

## Three passes

1. **Declare the types** — one LLVM struct per user type, so every signature
   and body can name them.
2. **Declare the functions** — register every `HirFunction` with its LLVM
   signature and stamp function-level attributes (`fn_attrs`, `inline_hint`,
   `runtime_attrs`, the three `param_attrs/*` derivers,
   `nounwind`/`nofree`/`nosync` from sema's purity analysis).
3. **Lower bodies** — for each function, walk its `HirBlock` through
   the `expr::*` / `stmt::*` / `mem::*` / `exceptions::*` / `loops::*`
   shape modules. Statements that introduce control flow create their
   own basic blocks; the [`ctx::cleanup`] tower drives defer/unwind
   sequencing.

## What is here

The folders follow the taxonomy of the *language*, not of the Rust (CONV-018):
`expr/` and `stmt/` are the two dispatchers and their per-shape lowerers;
`functions/` the declare pass and body emission; `mem/` fields, indexing and
`new T[n]` buffers; `aggregates/` arrays and their storage; `alloc/` the four
allocation tiers; `assignment/`; `loops/`; `exceptions/` for throw, landing
pads and unwind tables; `concurrency/` for spawn, futures and the mutex
bridges; `closures/`; `builtins/` and `vector_builtins/`; `runtime/` for the
calls into the C ABI; `types/` for how an HIR type becomes an LLVM one — the
mapping table, the RTTI tag slot, the struct definitions and the nullable
representation; `state/` for where a binding's value lives and what a whole
module shares; `exit/` for the clean-exit chain and the block-termination
probes.

Two of its directories are load-bearing beyond their contents:

- **`ctx/`** — `ProgramCodegen`, `EmitState`, the attribute API, and the cleanup
  tower that sequences defer and unwind. `EmitState` may hold no map that
  mirrors a field already stamped on a `HirLocal`; a codegen cache re-storing
  HIR data reopens the drift channel this crate exists to keep shut (CONV-004).
- **`read/`** — the *only* place `cg.hir` is reachable from. That is the
  access-level half of CONV-001: a lowerer with no way to reach the HIR has
  nothing to re-derive from it, and `axle_internal_lint`
  `hir-read-outside-reading-surface` holds the boundary.

**`optimization/`** is where sema's stamps become LLVM's vocabulary: the
attribute derivers, the per-instruction metadata attachers, and the
floating-point modes.

Beside the families: `labels/` and `error/` are the two string tables,
`abi_resolver.rs` resolves runtime symbols through `axle_common::abi`,
`units.rs` partitions a program into several modules, `opt_level.rs` is the
level a run is asked for, and `attribution.rs` records which node produced
which value.

## This crate chooses shapes; the kernel builds IR

Every IR operation goes through the guarded builder, `cg.ir()` — the
`FnBuilder` in [`axle_codegen_llvm_kernel`], which owns the terminator / φ / type
guards and the fallible `expect_*` downcasts. Reaching `cg.mcg.builder`
directly bypasses them. The one exception is the general pointer GEP, and it
lives on `cg.ir()` too (`gep_in_bounds` / `byte_gep`, `unsafe fn` because
the in-bounds proof is the caller's and no wrapper can discharge it).

The line between the two crates is mechanical: **if a helper names no Axle
type, it is plumbing and belongs in the kernel.** What stays here is the
decision — which shape to emit for a stamped HIR fact.

`axle_internal_lint`'s `raw-builder-in-codegen` enforces this: a raw
`cg.mcg.builder` use bypasses the kernel's guards and is rejected. It is asked of
the syntax tree, so the formatter's line breaks are not part of the question.

## Invariants under gate

| gate | what it holds |
|---|---|
| `raw-builder-in-codegen` | every IR op goes through `cg.ir()`; no raw `cg.mcg.builder`, however it is formatted |
| `panicking-downcast` | no panicking LLVM `into_*_value()` — the kernel's fallible `expect_*` family instead |
| `inline-symbol-literal` | every runtime symbol comes from `axle_common::abi::*` and every label from `labels::*`; no literal at the call site |
| `diag-message-inline` | no `{:?}` on a type and no inline `format!` in a user-facing message; templates live in `error::msg::*` |
| `hir-visit-in-codegen` | `HirVisit` / `HirVisitMut` belong to sema |
| `raw-cond-br-outside-region` | a two-way branch is opened by a kernel region, not written by hand |
| `raw-llvm-handle-in-codegen` | no `AsValueRef` / `AsTypeRef` / `llvm_sys` — the raw handle is where an `unsafe` block and its bounds guard get re-derived beside the kernel copy |
| `inkwell-does-not-grow` | no folder here names `inkwell` at all — the import that would put it back in the manifest |
| `axle_internal_lint` `unsupported-ratchet` | caps the `unsupported(…)` sites — each is a feature sema should have refused upstream with an E0xxx |
| `check_layers.sh` | this crate never names the AST, the parser, sema, or the driver that calls it |

The first eight are `axle_internal_lint` rules, asked of the syntax tree and of
both back-end crates; the last two are properties of the tree around the code.
What each holds and why is
[`docs/internal/overview/watchdogs.md`](../../../docs/internal/overview/watchdogs.md).

## See also

- [`docs/internal/codegen/`](../../../docs/internal/codegen/) — full design docs
  organised by area (`pipeline/`, `lowering/`, `types/`, `optimization/`,
  `runtime-interface/`, `binary/`).
- [`docs/internal/overview/pipeline.md`](../../../docs/internal/overview/pipeline.md)
  — where codegen fits in the AST → HIR → IR → binary pipeline.

[`axle_hir::HirProgram`]: ../../0-base/axle_hir/src/lib.rs

[`axle_codegen_llvm_kernel`]: ../axle_codegen_llvm_kernel/README.md

[`axle_codegen`]: ../axle_codegen/README.md

[`ctx::cleanup`]: src/ctx/cleanup/
