# binary/ — LLVM Module → native executable

Final stage of codegen: an in-memory `Module` (already built by `hir_codegen`)
is compiled to a native object through the kernel's `Machine` and linked into
an executable with `lld`. There is **no** shelling out to `llc`, and no textual
`.ll` round-trip on the production path.

```
Module (in-memory IR, layout pinned to the target triple)
  ↓  axle_codegen_kernel::machine::verify_and_write(machine, module, EmitFormat::Object, …)
Object file (.o / .obj, in a per-build scratch dir, RAII-cleaned)
  ↓  link_to_executable  →  LLD in process (Windows target) | cc -fuse-ld=lld (Unix)
Native executable
```

## Entry points (`object/`)

The five fields every entry threads — target, output, link config, relocation
model, profiler — travel as one `BinaryEmitPlan` rather than as positionals:
`reloc` is the reason, since a built `Machine` exposes no getter for its
relocation model and the linker stage needs it to decide `-no-pie`, so the
value has to arrive at both ends unchanged.

| Function | Role |
|---|---|
| `module_to_binary(context, module, target, output)` | Convenience wrapper: `Generic` CPU + `OptLevel::Default`, default link config, default reloc. |
| `module_to_binary_with_cpu(module, cpu, opt, plan)` | The real entry the CLI uses. `cpu` (`Generic` vs host-`Native`) and `opt` (the user's `-O` level) flow straight to the LLVM code-gen scheduler. |
| `module_to_binary_with_machine(module, machine, plan)` | Reuses a `Machine` the caller already built, so `Compiler::compile_hir_to_binary` shares one machine across the pass pipeline *and* object emit. |
| `objects_to_binary(plan, write_objs)` | The split-build entry: the closure writes one object per unit into the scratch dir, then the whole set is linked once. |
| `ir_to_binary(ir, target, output)` | Parses a textual IR string into a `Module` and emits it — kept for tests / replays only, **not** the production path. |

`write_module(module, output, emit)` is the crate's single door onto LLVM's
backend: every path above, plus `--emit=object` and `--emit=asm`, reaches the
machine through it, and it verifies before it writes
`axle_internal_lint`'s `object-emit-outside-door` rule.

Optimisation is **not** hard-coded to `O0`: `Compiler` runs the LLVM pass
pipeline (`default<O0/1/2/3>`) according to the configured `OptLevel`, and
`OptLevel::to_machine` carries the matching code-gen tier into object emission
here.

## Target selection

`TargetSpec { platform, arch }` drives the triple (e.g.
`x86_64-pc-windows-msvc`, `aarch64-unknown-linux-gnu`), the `.obj` vs `.o`
extension, and the linker choice. Anything reading `cfg!(windows)` instead of
`target` would silently ignore a cross-compile request. The backends a triple
needs are registered before a machine is built for it — `build_machine` does it
itself, and `ensure_backends_for` is the door a caller takes to fail early on a
triple this build has no backend for.

## Linking

`linker.rs` links the object together with `libaxle_runtime.a` and the embedded
stdlib/runtime bitcode, plus the platform system libraries. Library search order
is resolved by `lib_lookup.rs` (`AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_LIB_DIR`,
then paths relative to the compiler binary).

The ten Windows system libraries a link names are one table in `system_libs/`,
which also decides where they are searched: the `AXLE_SYSROOT` folder, the
sysroot Axle manages, or LLD's own search. A link LLD refuses for want of one
becomes `CodegenError::SystemLibsNotFound`.

## Errors

Phase-typed `CodegenError`: `EmitError` (object write failed),
`LlvmError`/`RuntimeLibNotFound` (machine/lib resolution), plus I/O errors — each
carrying the path and the LLVM message.

## See also

- `docs/internal/codegen/binary/{object-emit,linker,lib-lookup,target-spec}.md`
- `crates/3-codegen/axle_codegen/src/target.rs` — `TargetSpec`, `Arch`, `Platform`, host SIMD
