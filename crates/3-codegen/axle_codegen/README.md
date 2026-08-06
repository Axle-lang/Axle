# axle_codegen — HIR → LLVM IR → native binary

**Layer L3** — HIR → LLVM IR → native binary.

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
   ▼  Compiler::run_passes — New Pass Manager, `default<O…>`
Optimised Module
   │
   ├──► IR text   (Compiler::compile_hir_to_ir_str)
   ├──► Bitcode   (Compiler::compile_hir_to_bitcode)
   └──► binary::module_to_binary_with_cpu
           │
           ▼  inkwell::TargetMachine — emit object
        .o file
           │
           ▼  binary::linker::link_to_executable (`lld` subprocess)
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
| `compiler/`                     | `Compiler` builder + opt-level wiring (`mod.rs`), the pass pipeline (`pipeline.rs`), the per-format `compile_hir_to_*` entry points (`emit.rs`) |
| `config.rs`                     | `OptLevel`                                                           |
| `target.rs` + `abi_resolver.rs` | Target triple selection, ABI symbol resolution                       |
| `labels.rs`                     | LLVM label / intrinsic-name formatters (no inline literals anywhere) |
| `bitcode_link.rs`               | Bitcode-merge driver — `Compiler::merge_bitcodes` / `link_with_stdlib` |
| `post_link.rs`                  | Post-merge internalisation + `globaldce` of the unreferenced stdlib  |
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
| `hir_codegen/vector_builtins`   | Vector builtins — splat / fma / reduce / blend / mask / shuffle      |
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

`tools/watchdogs/check_no_burst_builder.sh` enforces this: a raw `cg.mcg.builder` use —
inline **or** split across lines by rustfmt — bypasses the kernel's guards and
is rejected. The gate carries fixtures proving it catches both forms
(`tools/watchdogs/test_watchdogs.sh`).

## Invariants enforced by CI watchdogs

- `tools/watchdogs/check_no_burst_builder.sh` — every IR op goes through `cg.ir()`; no
  raw `cg.mcg.builder`, inline **or** split across lines by rustfmt.
- `tools/watchdogs/check_no_into_value_panic.sh` — no panicking inkwell
  `into_*_value()`; use the kernel's fallible `expect_*` family.
- `tools/watchdogs/check_no_inline_abi_symbol.sh` — every runtime symbol name comes from
  `axle_common::abi::*`; no string literal at the call site.
- `tools/watchdogs/check_no_inline_ll_label.sh` — every LLVM label is produced by
  `labels::*`, never inline `format!("then{}", i)`.
- `tools/watchdogs/check_no_debug_format_in_diag.sh` — no `{:?}` in user-facing
  diagnostic strings.
- `tools/watchdogs/check_no_format_in_diag.sh` — no multi-line `format!(…)` at
  diagnostic sites; templates live in `error::msg::*`.
- `tools/watchdogs/check_no_hir_visit_in_codegen.sh` — `HirVisit`/`HirVisitMut`
  belong to sema; codegen walks the HIR directly.
- `tools/watchdogs/check_unsupported_in_codegen.sh` — caps the number of
  `unsupported(...)` call sites at the current baseline.
- `tools/watchdogs/check_layers.sh` — `axle_codegen` depends only on `axle_common`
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

- [`.claude/docs/codegen/`](../../../.claude/docs/codegen/) — full design docs
  organised by area (`pipeline/`, `lowering/`, `types/`, `optimization/`,
  `runtime-interface/`, `binary/`).
- [`.claude/docs/overview/pipeline.md`](../../../.claude/docs/overview/pipeline.md)
  — where codegen fits in the AST → HIR → IR → binary pipeline.

[`Compiler`]: src/compiler/mod.rs

[`Compiler::compile_hir_to_binary`]: src/compiler/emit.rs

[`Compiler::compile_hir_to_ir_str`]: src/compiler/emit.rs

[`Compiler::compile_hir_to_bitcode`]: src/compiler/emit.rs

[`Compiler::merge_bitcodes`]: src/bitcode_link.rs

[`Compiler::link_with_stdlib`]: src/bitcode_link.rs

[`host_simd_capabilities`]: src/lib.rs

[`ctx::cleanup`]: src/hir_codegen/ctx/cleanup/

[`axle_hir::HirProgram`]: ../axle_hir/src/lib.rs

[inkwell]: https://github.com/TheDan64/inkwell
