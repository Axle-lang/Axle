# axle_codegen — HIR → LLVM IR → object files

**Layer L3** — HIR → LLVM IR → object files, linked by `axle_link`.

Translates [`axle_hir::HirProgram`] into LLVM IR through
[`axle_codegen_llvm_kernel`] (LLVM 21), runs the New Pass Manager, then emits an
object file and links it into a native executable through `lld`.

It names no LLVM type of its own: `inkwell` is absent from this crate's
manifest, so a file reaching for one does not compile. Everything comes out of
the kernel's `ir::Context` — the module it opens, the builder it emits
through, and the `types::Types` family the type mapper reads.

The crate's public surface is intentionally small:

| Entry point                          | Purpose                                           |
|--------------------------------------|---------------------------------------------------|
| [`Compiler`]                         | Builder driving every flavour of emission         |
| [`Compiler::compile_hir_to_binary`]  | Full pipeline → native executable                 |
| [`Compiler::compile_hir_to_ir_str`]  | Stops after IR text emission (`--emit=llvm`)      |
| [`Compiler::compile_hir_to_bitcode`] | Stops after bitcode (`--emit=bitcode`)            |
| [`Compiler::merge_bitcodes`]         | Folds N pre-emitted bitcode blobs into one        |
| [`Compiler::link_with_stdlib`]       | Same fold, gated on stdlib metadata being present |
| [`host_simd_capabilities`]           | Cached LLVM CPU feature snapshot of the host (sema takes `Compiler::simd_capabilities`, the emitted target's) |

Everything else (`hir_codegen::*`, `binary::*`, `optimization::*`) is
crate-internal.

## Pipeline at a glance

```
HirProgram
   │
   ▼  hir_codegen::compile_hir_to_module_with_meta
LLVM Module (axle_codegen_llvm_kernel::module::Module)
   │
   ▼  Compiler::run_passes — New Pass Manager, `default<O…>`
Optimised Module
   │
   ├──► IR text   (Compiler::compile_hir_to_ir_str)
   ├──► Bitcode   (Compiler::compile_hir_to_bitcode)
   └──► binary::module_to_binary_with_cpu
           │
           ▼  axle_codegen_llvm_kernel::machine::Machine — emit object
        .o file
           │
           ▼  axle_link::linker::link_to_executable (`lld` subprocess)
        Native executable
```

The HIR walk inside `hir_codegen` runs in two passes:

1. **Declare** — register every `HirFunction` with its LLVM signature
   and stamp function-level attributes (`fn_attrs`, `inline_hint`,
   `runtime_attrs`, the three `param_attrs/*` derivers,
   `nounwind`/`nofree`/`nosync` from sema's purity analysis).
2. **Lower bodies** — for each function, walk its `HirBlock` through
   the `expr::*` / `stmt::*` / `mem::*` / `exceptions::*` / `loops::*`
   shape modules. Statements that introduce control flow create their
   own basic blocks; the [`ctx::cleanup`] tower drives defer/unwind
   sequencing.

## What is here

**The driver.** `compiler/` holds the `Compiler` builder and the opt-level
wiring, the New Pass Manager pipeline, and the per-format `compile_hir_to_*`
entry points. `bitcode_link.rs` folds pre-emitted bitcode blobs into one,
written in the order a whole fold creates their symbols so a user compile can
fold them by need (`compiler/pipeline.rs`), and `post_link.rs` internalises
and `globaldce`s what the merge left unreferenced.
`binary/` emits the object and hands it to `axle_link`, which owns the target,
the archive search and the link line.
`abi_resolver.rs` resolves runtime symbols through `axle_common::abi`, and
`labels/` is the one place an LLVM label is spelled (CONV-006).
`units.rs` partitions a program into several objects, `timings.rs` and
`attribution.rs` account for where the time and the debug locations went.

**The lowering**, under `hir_codegen/`, organised by the taxonomy of the
*language* rather than of the Rust (CONV-018): `expr/` and `stmt/` are the two
dispatchers and their per-shape lowerers; `functions/` the declare pass and body
emission; `mem/` fields, indexing and `new T[n]` buffers; `aggregates/` arrays and their
storage; `alloc/` the four allocation tiers; `assignment/`; `loops/`;
`exceptions/` for throw, landing pads and unwind tables; `concurrency/` for
spawn, futures and the mutex bridges; `closures/`; `builtins/` and
`vector_builtins/`; `runtime/` for the calls into the C ABI; `types/` for how an
HIR type becomes an LLVM one — the mapping table, the RTTI tag slot, the struct
definitions and the nullable representation; `state/` for where a binding's
value lives and what a whole module shares; `exit/` for the clean-exit chain
and the block-termination probes.

Two of its directories are load-bearing beyond their contents:

- **`ctx/`** — `ProgramCodegen`, `EmitState`, the attribute API, and the cleanup
  tower that sequences defer and unwind. `EmitState` may hold no map that
  mirrors a field already stamped on a `HirLocal`; a codegen cache re-storing
  HIR data reopens the drift channel this crate exists to keep shut (CONV-004).
- **`read/`** — the *only* place `cg.hir` is reachable from. That is the
  access-level half of CONV-001: a lowerer with no way to reach the HIR has
  nothing to re-derive from it, and `axle_internal_lint` `hir-read-outside-reading-surface` holds the
  boundary.

**`optimization/`** is where sema's stamps become LLVM's vocabulary: the
attribute derivers, the per-instruction metadata attachers, and the
floating-point modes.

## This crate chooses shapes; the kernel builds IR

Every IR operation goes through the guarded builder, `cg.ir()` — the
`FnBuilder` in [`axle_codegen_llvm_kernel`], which owns the terminator / φ / type
guards and the fallible `expect_*` downcasts. Reaching `cg.mcg.builder`
directly bypasses them. The one exception is the general pointer GEP, and it
now lives on `cg.ir()` too (`gep_in_bounds` / `byte_gep`, `unsafe fn` because
the in-bounds proof is the caller's and no wrapper can discharge it).

The line between the two crates is mechanical: **if a helper names no Axle
type, it is plumbing and belongs in the kernel.** What stays here is the
decision — which shape to emit for a stamped HIR fact.

`axle_internal_lint`'s `raw-builder-in-codegen` enforces this: a raw
`cg.mcg.builder` use bypasses the kernel's guards and is rejected. It is asked of
the syntax tree, so the formatter's line breaks are not part of the question —
which is what the shell gate it replaces got wrong.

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
| `check_layers.sh` | this crate depends on `axle_common` and `axle_hir` only: never the AST, never sema |

The first eight are `axle_internal_lint` rules, asked of the syntax tree; the
last two are properties of the tree around the code. What each holds and why is
[`docs/internal/overview/watchdogs.md`](../../../docs/internal/overview/watchdogs.md).

## Build prerequisites

```bash
# Ubuntu/Debian
sudo apt-get install llvm-21 llvm-21-dev lld-21 clang-21
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21

# macOS
brew install llvm@21
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)
```

## See also

- [`docs/internal/codegen/`](../../../docs/internal/codegen/) — full design docs
  organised by area (`pipeline/`, `lowering/`, `types/`, `optimization/`,
  `runtime-interface/`, `binary/`).
- [`docs/internal/overview/pipeline.md`](../../../docs/internal/overview/pipeline.md)
  — where codegen fits in the AST → HIR → IR → binary pipeline.

[`Compiler`]: src/compiler/mod.rs

[`Compiler::compile_hir_to_binary`]: src/compiler/emit.rs

[`Compiler::compile_hir_to_ir_str`]: src/compiler/emit.rs

[`Compiler::compile_hir_to_bitcode`]: src/compiler/emit.rs

[`Compiler::merge_bitcodes`]: src/bitcode_link.rs

[`Compiler::link_with_stdlib`]: src/bitcode_link.rs

[`host_simd_capabilities`]: src/lib.rs

[`ctx::cleanup`]: src/hir_codegen/ctx/cleanup/

[`axle_hir::HirProgram`]: ../../0-base/axle_hir/src/lib.rs

