# Object emit — `TargetMachine::write_to_file`

`crates/axle_codegen/src/binary/object.rs` — converts the LLVM module
to an object file (`.o` / `.obj`), assembly, or a full binary via
`TargetMachine`.

## Entry points

```rust
// Public surface (re-exported from axle_codegen::binary)
pub fn module_to_binary(module, target, output) -> Result<(), CodegenError>
pub fn module_to_binary_with_cpu(module, target, output, cpu: TargetCpu, opt) -> Result<(), CodegenError>
pub fn module_to_binary_with_machine(module, target, output, machine) -> Result<(), CodegenError>
pub fn ir_to_binary(ir: &str, target, output) -> Result<(), CodegenError>

// Crate-internal worker behind --emit=asm / --emit=object
pub(crate) fn write_module_to_file(module, output, file_type, cpu, opt) -> Result<(), CodegenError>
```

`module_to_binary*` emits the object into a scratch dir then drives the
linker ([`linker.md`](linker.md)). `module_to_binary_with_machine`
reuses the pass pipeline's host-tuned machine so the pass run and the
emit agree on CPU/features.

## CPU selection

```rust
pub enum TargetCpu { Generic, Native }   // default: Generic
```

- `Generic` — `GENERIC_CPU` + empty feature string. Reproducible
  outputs (CI, the stdlib bitcode build, `-O0`).
- `Native` — `TargetMachine::get_host_cpu_name()` + host features, so
  tight loops light up AVX2 / SSE4 / etc.

## Optimization level

The user's `-O` level **is** forwarded to the codegen scheduler:
`OptLevel::to_inkwell()` maps `O0 → None`, `O1 → Less`,
`O2`/`Os`/`Oz → Default`, `O3 → Aggressive` (the IR pipeline string
carries the size-vs-speed signal for `Os`/`Oz`; see
[`../optimization/overview.md`](../optimization/overview.md)).

## Reloc / code model

- `RelocMode::PIC` — needed for ELF + Mach-O
- `CodeModel::Small` — the default code model for user-size binaries

Target registration is triple-aware (`ensure_targets_for_triple`):
native-only init for the host (cheap), full all-targets init only when
cross-compiling.

## Scratch dir — `TempBuildDir`

Object + linker artefacts land in a per-build scratch directory whose
leaf name combines PID + thread id + a monotonic sequence + a
nanosecond timestamp, so concurrent compiles in one process (parallel
test harnesses) never collide. RAII `Drop` removes it.

## File type

- `FileType::Object` → `.o` (ELF / COFF / Mach-O per triple)
- `FileType::Assembly` → `.s` (assembly text) — used by `--emit=asm`

## See also

- [`target-spec.md`](target-spec.md) — TargetSpec determining triple
- [`linker.md`](linker.md) — links the object file into a binary
- [`lib-lookup.md`](lib-lookup.md) — which libs are linked
