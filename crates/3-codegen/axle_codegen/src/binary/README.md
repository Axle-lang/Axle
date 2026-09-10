# binary/ — LLVM Module → native executable

Final stage of codegen: an in-memory inkwell `Module` (already built by
`hir_codegen`) is compiled to a native object via LLVM's `TargetMachine` and
linked into an executable with `lld`. There is **no** shelling out to `llc`, and
no textual `.ll` round-trip on the production path.

```
inkwell Module (in-memory IR, layout pinned to the target triple)
  ↓  axle_codegen_kernel::machine::verify_and_write(machine, module, EmitFormat::Object, …)
Object file (.o / .obj, in a per-build scratch dir, RAII-cleaned)
  ↓  link_to_executable  →  LLD in process (Windows target) | cc -fuse-ld=lld (Unix)
Native executable
```

## Entry points (`object.rs`)

| Function                                                                     | Role                                                                                                                                                 |
|------------------------------------------------------------------------------|------------------------------------------------------------------------------------------------------------------------------------------------------|
| `module_to_binary(context, module, target, output)`                          | Convenience wrapper: `Generic` CPU + `OptimizationLevel::Default`.                                                                                   |
| `module_to_binary_with_cpu(context, module, target, cpu, opt, output, link)` | The real entry the CLI uses. `cpu` (`Generic` vs host-`Native`) and `opt` (the user's `-O` level) flow straight to the LLVM code-gen scheduler.      |
| `module_to_binary_with_machine(module, target, machine, reloc, output, link)` | Reuses a `TargetMachine` the caller already built, so `Compiler::compile_hir_to_binary` shares one machine across `run_ir_passes` *and* object emit. `reloc` rides alongside (a built machine has no reloc getter) so the linker can decide `-no-pie`. |
| `ir_to_binary(ir: &str, target, output)`                                     | Parses a textual IR string into a `Module` and emits it — kept for tests / replays only, **not** the production path.                                |

Optimisation is **not** hard-coded to `O0`: `Compiler` runs the LLVM pass
pipeline (`default<O0/1/2/3>`) according to the configured `OptLevel`, and passes
the matching `OptimizationLevel` into object emission here.

## Target selection

`TargetSpec { platform, arch }` drives the triple (e.g.
`x86_64-pc-windows-msvc`, `aarch64-unknown-linux-gnu`), the `.obj` vs `.o`
extension, and the linker choice. Anything reading `cfg!(windows)` instead of
`target` would silently ignore a cross-compile request. LLVM targets are
initialised once per process (`ensure_llvm_targets_initialized`) before any
`TargetMachine` is created.

## Linking

`linker.rs` links the object together with `libaxle_runtime.a` and the embedded
stdlib/runtime bitcode, plus the platform system libraries. Library search order
is resolved by `lib_lookup.rs` (`AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_LIB_DIR`,
then paths relative to the compiler binary).

## Errors

Phase-typed `CodegenError`: `EmitError` (object write failed),
`LlvmError`/`RuntimeLibNotFound` (machine/lib resolution), plus I/O errors — each
carrying the path and the LLVM message.

## See also

- `.claude/docs/codegen/binary/{object-emit,linker,lib-lookup,target-spec}.md`
- `crates/3-codegen/axle_codegen/src/target.rs` — `TargetSpec`, `Arch`, `Platform`, host SIMD
