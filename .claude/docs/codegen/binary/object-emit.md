# Object emit — `TargetMachine::write_to_file`

`crates/3-codegen/axle_codegen/src/binary/object.rs` — converts the LLVM module
to an object file (`.o` / `.obj`), assembly, or a full binary via
`TargetMachine`.

## Entry points

```rust
// Public surface (re-exported from axle_codegen::binary)
pub fn module_to_binary(context, module, target, output) -> Result<(), CodegenError>
pub fn module_to_binary_with_cpu(module, target, cpu: TargetCpu, opt, reloc, output, link) -> Result<(), CodegenError>
pub fn module_to_binary_with_machine(module, target, machine, reloc, output, link) -> Result<(), CodegenError>
pub fn ir_to_binary(ir: &str, target, output) -> Result<(), CodegenError>

// Crate-internal worker behind --emit=asm / --emit=object
pub(crate) fn write_module_to_file(module, output, file_type, cpu, opt, reloc) -> Result<(), CodegenError>
```

`module_to_binary*` emits the object into a scratch dir then drives the
linker ([`linker.md`](linker.md)). `module_to_binary_with_machine`
reuses the pass pipeline's host-tuned machine so the pass run and the
emit agree on CPU/features. The fresh-machine paths build their
`TargetMachine` through the one kernel constructor
`axle_codegen_kernel::build_machine` (see *Reloc / code model*).

## CPU selection

```rust
pub enum TargetCpu { Generic, Native }   // default: Generic
```

- `Generic` — `GENERIC_CPU` + empty feature string. Reproducible
  outputs (CI, the stdlib bitcode build, `-O0`).
- `Native` — `TargetMachine::get_host_cpu_name()` + host features, so
  tight loops light up AVX2 / SSE4 / etc.

An explicit `--target-cpu` / `--target-features`
(`Compiler::with_target_cpu_attrs`) overrides the host-tuned default. It
reaches codegen as the per-fn `"target-cpu"` / `"target-features"`
attributes (which LLVM honours over the machine's own CPU during isel)
and as the pass machine's CPU string, so the object-emit machine's
`TargetCpu` enum need not carry it. Priority: explicit flag > host-tuned
(when target == host, `-O ≥ 1`) > generic; the generic default on a
cross target with no flag guards bitcode reproducibility.

## Optimization level

The user's `-O` level **is** forwarded to the codegen scheduler:
`OptLevel::to_inkwell()` maps `O0 → None`, `O1 → Less`,
`O2`/`Os`/`Oz → Default`, `O3 → Aggressive` (the IR pipeline string
carries the size-vs-speed signal for `Os`/`Oz`; see
[`../optimization/overview.md`](../optimization/overview.md)).

## Reloc / code model

Every `TargetMachine` — here, the pass machine
([`../pipeline`](../optimization/overview.md)), and the layout scrape
(`lib::cached_layout_string`) — is built through the single kernel
constructor `axle_codegen_kernel::build_machine(triple, cpu, features,
opt, reloc, code_model)` (SSOT, CONV-005/007). The relocation and
code-model choices live in one place:

- relocation model — `Compiler::reloc_mode()`, whose precedence is: an
  explicit `Compiler::with_reloc_mode` override always wins; otherwise a
  final ELF/Linux executable (`Compiler::with_final_exe`, set by the
  driver only when the output is a linked binary) resolves to
  `RelocMode::Static` (non-PIE), and every other case — macOS, Windows,
  the relocatable-artefact paths (`--emit=object|asm`), and the
  reproducible bitcode blobs — keeps `axle_codegen_kernel::DEFAULT_RELOC`
  (`RelocMode::PIC`). See [`linker.md`](linker.md) §"Relocation / PIE
  policy" for the linker-side `-no-pie` that pairs with the static exe.
- code model — `axle_codegen_kernel::DEFAULT_CODE_MODEL`
  (`CodeModel::Small`, the default for user-size binaries).

For reloc↔flag coherence, `lib::pin_module_layout` stamps the
`PIC Level` / `PIE Level` module flags (value `2`) matching the default
PIC machine; the stamp is idempotent across the 2-3 pins one compile
performs.

Target registration is triple-aware (`ensure_targets_for_triple`):
native-only init for the host (cheap), full all-targets init only when
cross-compiling.

> inkwell 0.9 exposes no `TargetMachine` setter for `function-sections`,
> so the ELF path emulates it manually: on a Linux target
> `post_link::apply_section_partitioning` puts every defined **function**
> in its own `.text.<name>` section (invoked from `prepare_user_module`
> after internalize/globaldce), letting the linker's `--gc-sections` /
> `--icf` drop or fold dead functions. **Data-sections is deliberately not
> done** — a thread-local global (`axle_arena_cursor`, `SHF_TLS`) placed
> in a `.data.*` section conflicts with `.data`'s flags at link time.
> COFF (no `--gc-sections`) and Mach-O (already subsection-granular
> `-dead_strip`) are left untouched.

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
