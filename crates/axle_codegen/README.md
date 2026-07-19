# axle_codegen — HIR → LLVM IR → native binary

Translates [`axle_hir::HirProgram`] into LLVM IR via [inkwell] (LLVM 21),
runs the New Pass Manager, then emits an object file and links it
into a native executable through `lld`.

The crate's public surface is intentionally small:

| Entry point                          | Purpose                                           |
|--------------------------------------|---------------------------------------------------|
| [`Compiler`]                         | Builder driving every flavour of emission         |
| [`Compiler::compile_hir_to_binary`]  | Full pipeline → native executable                 |
| [`Compiler::compile_hir_to_ir_str`]  | Stops after IR text emission (`--emit=llvm`)      |
| [`Compiler::compile_hir_to_bitcode`] | Stops after bitcode (`--emit=bitcode`)            |
| [`Compiler::merge_bitcodes`]         | Folds N pre-emitted bitcode blobs into one        |
| [`Compiler::link_with_stdlib`]       | Same fold, gated on stdlib metadata being present |
| [`host_simd_capabilities`]           | Cached LLVM CPU feature snapshot for sema         |

Everything else (`hir_codegen::*`, `binary::*`, `optimization::*`) is
crate-internal.

## Pipeline at a glance

```
HirProgram
   │
   ▼  hir_codegen::compile_hir_to_module_with_meta
LLVM Module (inkwell::module::Module)
   │
   ▼  Compiler::run_ir_passes — New Pass Manager, `default<O…>`
Optimised Module
   │
   ├──► IR text   (Compiler::compile_hir_to_ir_str)
   ├──► Bitcode   (Compiler::compile_hir_to_bitcode)
   └──► binary::module_to_binary_with_cpu
           │
           ▼  inkwell::TargetMachine — emit object
        .o file
           │
           ▼  linker::link_object_with_stdlib (`lld` subprocess)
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

## Module map

| Module                          | Role                                                                 |
|---------------------------------|----------------------------------------------------------------------|
| `compiler.rs`                   | `Compiler` builder, opt-level wiring, output multiplexing            |
| `config.rs`                     | `OptLevel`                                                           |
| `target.rs` + `abi_resolver.rs` | Target triple selection, ABI symbol resolution                       |
| `labels.rs`                     | LLVM label / intrinsic-name formatters (no inline literals anywhere) |
| `linker.rs`                     | Bitcode-merge driver around `Compiler::merge_bitcodes`               |
| `binary/`                       | Object emission, stdlib lookup, `lld` invocation                     |
| `error/`                        | `CodegenError` + the `msg::*` diagnostic templates                   |
| `hir_codegen/ctx`               | `ProgramCodegen`, `EmitState`, attr API, cleanup tower               |
| `hir_codegen/expr`              | Per-shape expression lowering                                        |
| `hir_codegen/stmt`              | Statement dispatcher + per-shape lowering                            |
| `hir_codegen/functions`         | Declare pass + body emission                                         |
| `hir_codegen/mem`               | Field / index / struct-init / `malloc<T>` lowering                   |
| `hir_codegen/exceptions`        | `throw`, landing pads, `try/catch`, unwind tables                    |
| `hir_codegen/loops`             | `for`/`while`/`for-of` lowering, idiom recognition                   |
| `hir_codegen/aggregates`        | Array / scoped-path / fill / repeat lowering                         |
| `hir_codegen/concurrency`       | `spawn`, futures, mutex bridges                                      |
| `hir_codegen/simd`              | Vector intrinsics                                                    |
| `hir_codegen/optimization`      | Attribute derivers + per-instruction `!md` attachers + FP modes      |

## This crate chooses shapes; the kernel builds IR

Every IR operation goes through the guarded builder, `cg.ir()` — the
`FnBuilder` in [`axle_codegen_kernel`], which owns the terminator / φ / type
guards and the fallible `expect_*` downcasts. Reaching `cg.mcg.builder`
directly bypasses them. The one exception is the general pointer GEP, and it
now lives on `cg.ir()` too (`gep_in_bounds` / `byte_gep`, `unsafe fn` because
the in-bounds proof is the caller's and no wrapper can discharge it).

The line between the two crates is mechanical: **if a helper takes inkwell
values and returns inkwell values, naming no Axle type, it is plumbing and
belongs in the kernel.** What stays here is the decision — which shape to
emit for a stamped HIR fact.

This is worth stating plainly because the gate that enforces it was blind for
months: it grepped `cg.mcg.builder.build_*` on a single line, rustfmt splits
long chains across three, and **68** raw builder calls sat behind that. They
were not doing anything exotic — they were re-rolling `extract_value`,
`int_add`, `int_compare`, `is_null`, which the kernel already exposed. The
gate now understands split chains and has fixtures proving it catches both
forms (`tools/test_watchdogs.sh`).

## Invariants enforced by CI watchdogs

- `tools/check_no_burst_builder.sh` — every IR op goes through `cg.ir()`; no
  raw `cg.mcg.builder`, inline **or** split across lines by rustfmt.
- `tools/check_no_into_value_panic.sh` — no panicking inkwell
  `into_*_value()`; use the kernel's fallible `expect_*` family.
- `tools/check_no_inline_abi_symbol.sh` — every runtime symbol name comes from
  `axle_common::abi::*`; no string literal at the call site.
- `tools/check_no_inline_ll_label.sh` — every LLVM label is produced by
  `labels::*`, never inline `format!("then{}", i)`.
- `tools/check_no_debug_format_in_diag.sh` — no `{:?}` in user-facing
  diagnostic strings.
- `tools/check_no_format_in_diag.sh` — no multi-line `format!(…)` at
  diagnostic sites; templates live in `error::msg::*`.
- `tools/check_no_hir_visit_in_codegen.sh` — `HirVisit`/`HirVisitMut`
  belong to sema; codegen walks the HIR directly.
- `tools/check_unsupported_in_codegen.sh` — caps the number of
  `unsupported(...)` call sites at the current baseline.
- `tools/check_layers.sh` — `axle_codegen` depends only on `axle_common`
  and `axle_hir` (never AST, never sema).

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

- [`.claude/docs/codegen/`](../../.claude/docs/codegen/) — full design docs
  organised by area (`pipeline/`, `lowering/`, `types/`, `optimization/`,
  `runtime-interface/`, `binary/`).
- [`.claude/docs/overview/pipeline.md`](../../.claude/docs/overview/pipeline.md)
  — where codegen fits in the AST → HIR → IR → binary pipeline.

[`Compiler`]: src/compiler.rs

[`Compiler::compile_hir_to_binary`]: src/compiler.rs

[`Compiler::compile_hir_to_ir_str`]: src/compiler.rs

[`Compiler::compile_hir_to_bitcode`]: src/compiler.rs

[`Compiler::merge_bitcodes`]: src/compiler.rs

[`Compiler::link_with_stdlib`]: src/linker.rs

[`host_simd_capabilities`]: src/lib.rs

[`ctx::cleanup`]: src/hir_codegen/ctx/cleanup/

[`axle_hir::HirProgram`]: ../axle_hir/src/lib.rs

[inkwell]: https://github.com/TheDan64/inkwell
