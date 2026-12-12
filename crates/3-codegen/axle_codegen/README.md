# axle_codegen — the back end's driver

**Layer L3** — from LLVM modules to a native artefact, linked by `axle_link`.

Takes an [`axle_hir::program::HirProgram`], has [`axle_codegen_lowering`] write it as LLVM
modules, folds the foreign bitcode into them, runs the New Pass Manager, emits
the objects and links them into a native executable through `lld`.

It names no LLVM type of its own: `inkwell` is absent from this crate's
manifest, so a file reaching for one does not compile. Everything it asks of
LLVM goes through [`axle_codegen_llvm_kernel`] — the context it opens, the
pass pipeline, the target machine.

The crate's public surface is intentionally small:

| Entry point                          | Purpose                                           |
|--------------------------------------|---------------------------------------------------|
| [`Compiler`]                         | Builder driving every flavour of emission         |
| [`Compiler::compile_hir_to_binary`]  | Full pipeline → native executable                 |
| [`Compiler::compile_hir_to_ir_str`]  | Stops after IR text emission (`--emit=llvm`)      |
| [`Compiler::compile_hir_to_bitcode`] | Stops after bitcode (`--emit=bitcode`)            |
| [`Compiler::merge_bitcodes`]         | Folds N pre-emitted bitcode blobs into one        |
| [`Compiler::link_with_stdlib`]       | Compiles a program and folds one stdlib blob into it; the stdlib crate and the tests drive it |
| [`host_simd_capabilities`]           | Cached LLVM CPU feature snapshot of the host; sema takes `Compiler::simd_capabilities`, the emitted target's |

`OptLevel` and `CodegenError` are re-exported because the builder takes the
one and every flavour returns the other; both are defined in
[`axle_codegen_lowering`]. Everything else is crate-internal.

## Pipeline at a glance

```
HirProgram
   │
   ▼  axle_codegen_lowering::ProgramLowering::lower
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

## What is here

`compiler/` holds the `Compiler` builder, the per-format `compile_hir_to_*`
entry points, the fold of foreign bitcode, the pass-pipeline drive, which CPU and
feature set the code targets (`compiler/cpu_attrs.rs`), and what the pass
manager and the target machine are asked for at each optimisation level
(`compiler/machine_level.rs`).

`bitcode_link.rs` folds pre-emitted bitcode blobs into one, written in the
order a whole fold creates their symbols so a user compile can fold them by
need (`compiler/pipeline.rs`). `post_link.rs` internalises and `globaldce`s
what the merge left unreferenced.

`binary/` emits the object and hands it to `axle_link`, which owns the target,
the archive search and the link line. `error/` holds the wording of what fails
after lowering; `timings.rs` accounts for where the time went.

## The line with the lowering

The lowering writes modules and stops there: it runs no pass, emits no object
and links nothing. This crate never opens a HIR node to decide a shape; it
hands the program over and works on the modules that come back.

The edge runs one way. `axle_codegen_lowering` does not depend on this crate, and
`check_layers.sh` refuses the manifest line that would close the cycle.

## Invariants under gate

The `axle_internal_lint` rules about the back end read both crates, this one
and the lowering: the list is in
[`axle_codegen_lowering`'s README](/crates/3-codegen/axle_codegen_lowering/README.md). Two hold
this crate's own edges:

| gate | what it holds |
|---|---|
| `inkwell-does-not-grow` | no folder here names `inkwell` at all — the import that would put it back in the manifest |
| `check_layers.sh` | this crate never names the AST, the parser or sema |

What each holds and why is
[`docs/internal/overview/watchdogs.md`](/docs/internal/overview/watchdogs.md).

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

- [`docs/internal/codegen/`](/docs/internal/codegen) — full design docs
  organised by area (`pipeline/`, `lowering/`, `types/`, `optimization/`,
  `runtime-interface/`, `binary/`).
- [`docs/internal/overview/pipeline.md`](/docs/internal/overview/pipeline.md)
  — where codegen fits in the AST → HIR → IR → binary pipeline.

[`Compiler`]: src/compiler/builder.rs

[`Compiler::compile_hir_to_binary`]: src/compiler/emit.rs

[`Compiler::compile_hir_to_ir_str`]: src/compiler/emit.rs

[`Compiler::compile_hir_to_bitcode`]: src/compiler/emit.rs

[`Compiler::merge_bitcodes`]: src/bitcode_link.rs

[`Compiler::link_with_stdlib`]: src/bitcode_link.rs

[`host_simd_capabilities`]: src/lib.rs

[`axle_codegen_lowering`]: /crates/3-codegen/axle_codegen_lowering/README.md

[`axle_codegen_llvm_kernel`]: /crates/3-codegen/axle_codegen_llvm_kernel/README.md

[`axle_hir::program::HirProgram`]: /crates/0-base/axle_hir/src/lib.rs

