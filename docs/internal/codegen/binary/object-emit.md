# Object emit — `machine::verify_and_write`

**What.** The step that converts the finished LLVM module into an object file, assembly text, or a linked binary.

**Why.** LLVM's backend accepts an invalid module and writes an object from it. The linker then accepts that object and the program misbehaves, far from the cause. Verifying before every write closes that gap.

**How.** Every write goes through one kernel door that verifies the module first. The rest of this page covers the CPU, relocation and scratch-directory choices around that door.

```
 LLVM module (one per codegen unit, see codegen-units.md)
      │  pin_to_triple, pin_reloc_flags, fold stdlib, verify
      ▼
 machine::write_module ── MachineSource: Shared(pass machine) | Build{cpu, opt, reloc}
      │
      ▼
 axle_codegen_llvm_kernel::machine::verify_and_write (Module::verify, then write_to_file)
      │
      ▼
 scratch dir (TempBuildDir):  module.obj | module.<n>.obj | module.s
      │
      ▼
 linker::link_to_executable  (linker.md)  ──►  executable
```

`crates/3-codegen/axle_codegen/src/binary/object/` — converts the LLVM module
to an object file (`.o` / `.obj`), assembly, or a full binary through the
kernel's `Machine`. Split by step:

| File | What it owns |
|---|---|
| `plan.rs` | what an emit site asked for: `TargetCpu`, `MachineSource`, `ObjectEmit`, `BinaryEmitPlan` |
| `machine.rs` | one module → one file, and the stage timings around it |
| `scratch.rs` | the per-build directory, its RAII removal, and `object_path` |
| `compose.rs` | the entry points that put emission and the link together |

## Entry points

```rust
// Public surface (re-exported from axle_codegen::binary)
pub fn module_to_binary(context, module, target, output) -> Result<(), CodegenError>
pub fn module_to_binary_with_cpu(module, cpu: TargetCpu, opt, plan: &BinaryEmitPlan) -> Result<(), CodegenError>
pub fn module_to_binary_with_machine(module, machine, plan: &BinaryEmitPlan) -> Result<(), CodegenError>
pub fn ir_to_binary(ir: &str, target, output) -> Result<(), CodegenError>
pub fn objects_to_binary(plan: &BinaryEmitPlan, write_objs) -> Result<(), Vec<CodegenError>>

// Everything the object → executable half needs, other than the
// module and how to codegen it.
pub struct BinaryEmitPlan<'a> { target, output, link, reloc, prof }

// The crate's single door onto LLVM's backend: --emit=asm, --emit=object,
// the linked binary, and each worker of a split build.
pub(crate) fn write_module(module, output, emit: &ObjectEmit) -> Result<(), CodegenError>

// Where that call's Machine comes from. An enum, not an optional
// machine beside a cpu/opt/reloc trio: in each shape the other fields
// would mean nothing.
pub(crate) enum MachineSource<'a> {
    Shared(&'a Machine),                             // the pass pipeline's
    Build { cpu: TargetCpu, opt, reloc },            // built for this call
}
pub(crate) struct ObjectEmit<'a> { file_type, machine: MachineSource<'a>, prof }
```

`module_to_binary*` emits the object into a scratch dir then drives the linker ([`linker.md`](linker.md)). Both go through `objects_to_binary`, which owns the scratch dir and links whatever object files were written into it — one here, one per unit on the split path ([`codegen-units.md`](codegen-units.md)).

`BinaryEmitPlan` groups the five values both halves need; `reloc` is the reason it is a plan rather than five positionals — a built `Machine` exposes no getter for its relocation model, yet the linker needs it to decide `-no-pie`, so both ends must read one field rather than two arguments that can drift.

`module_to_binary_with_machine`
reuses the pass pipeline's machine so the pass run and the
emit agree on CPU/features. The fresh-machine paths build their
`Machine` through the one kernel constructor
`axle_codegen_llvm_kernel::machine::build_machine` (see *Reloc / code model*).

### The backend is reached through one door, and that door verifies

`machine.rs::write_module` is the only Axle-side caller of
`axle_codegen_llvm_kernel::machine::verify_and_write`, which is the only place in either
crate that reaches LLVM's own `write_to_file`. The LLVM kernel function verifies
the module and *then* writes it, and returns the two durations rather than
letting a caller run one without the other.

The pairing is the point. `write_to_file` accepts an invalid module: it writes an object, the linker accepts that object, the build is green, and the first sign is the produced program misbehaving — or, as the LLVM kernel's own guard shows, LLVM's backend faulting inside the write.

A rule spelled "every emit path must verify" has nothing to check, because a path that reached the backend on its own is exactly the path with no `verify` line to find.

So the gate is on the call: `axle_internal_lint`'s `object-emit-outside-door` rule rejects `.write_to_file(` anywhere but the LLVM kernel's `emit.rs`, in both the inline and the rustfmt-split shape.

The split-binary path does not write through the pass pipeline's machine:
each unit goes through the same door, so a build of two or more codegen units is
verified exactly as a single-module build is.

## What `axle build --verbose` reports

`emit+link` is the codegen row; under it,

```
emit+link
├── obj-emit          LLVM turning the module into machine code
│   ├── machine       build_machine — skipped on the machine-sharing path
│   ├── verify        Module::verify at the shared choke point
│   └── backend       machine::verify_and_write's write half
└── link              the link step: a subprocess on Unix, in-process LLD on Windows
```

`verify` and `backend` are the two halves the LLVM kernel's door reports back
(`EmitTimings`), so they are filed with `Profiler::record` and their memory
columns read `—`: the block they wrap is on the far side of the crate boundary.
That is the price of the two being inseparable, and `obj-emit` above them still
carries the working-set delta for the pair.

They are reported apart because they answer different questions and
respond to different work. One fused number would hide which of them dominates a build.

`backend` is the largest of the three, and it is large because the module is
large, not because a pass misbehaves: the backend's passes whose cost follows
instruction and block count are instruction selection, the machine scheduler,
the register allocator and the coalescer.

## CPU selection

```rust
pub enum TargetCpu { Generic, Native }   // default: Generic
```

- `Generic` — `machine::GENERIC_CPU` (`generic`) + empty feature string. Reproducible
  outputs (CI, the stdlib bitcode build, a level below `-O2` that rebuilds a
  machine on the emit path).
- `Native` — `machine::host_cpu()`'s name + features, so
  tight loops light up AVX2 / SSE4 / etc.

The build's **default** CPU is neither: it is the effective target's portable baseline (`axle_codegen_llvm_kernel::machine::baseline_cpu` — `x86-64-v2` / `generic`), stamped per function at every level and carried into the pass machine's CPU string.

It never names the build machine, so a binary built at `-O3` on one host still runs on another.

An explicit `--target-cpu` / `--target-features` (`Compiler::with_target_cpu_attrs`) names its own axis and overrides that default; `--target-cpu native` (`Compiler::with_native_tuning`) is the one way back to the host CPU, and it is honoured only on a host target.

Every `-O ≥ 2` artefact — the linked binary and `--emit=asm|object` alike — is written through that pass machine (`MachineSource::Shared`), so the `TargetCpu` enum need not carry the flags; its `Native` variant is reached only where a level below `-O2` rebuilds a machine on the emit path, and a machine rebuilt as `Native` there would not do: a function whose attributes name only a CPU takes its features from the machine, so `--target-cpu x86-64-v3` on an AVX-512 host would emit AVX-512 into a binary meant for AVX2.

Priority per axis: explicit flag > the baseline-or-host default.

An explicit CPU name is refused before any machine exists when it is no
processor of the target architecture
(`CpuNameFault::as_processor_of`, in `axle_codegen_llvm_kernel::machine`). Two questions, in order:

| Question | Refused |
|---|---|
| Does the value read as one processor name? | empty; holding whitespace or a comma; a CPU feature (`avx512`, `+avx2` — a bare prefix family such as `avx*` / `sse*` / `fma*`, which no processor name starts with) |
| Does the architecture have that processor? | a name absent from its table (`haswel`, `Haswell`: LLVM compares exactly), answered with the closest known name; an x86 processor with no 64-bit mode (`pentium4`) |

LLVM's C API lists no processors and LLVM ends the process on an unknown one, so the names are held in `crates/3-codegen/axle_codegen_llvm_kernel/src/machine/processors.rs`: the ones `llc -mcpu=help` prints for the linked LLVM.

A test emits an object for every row, so a name LLVM does not know cannot stay in a table; a name LLVM gains is added there. A triple outside the two architectures is checked for spelling only.

The host's own CPU name (`machine::host_cpu`) is admitted on the host's architecture even when the table lacks it, because the `native` path hands LLVM's own answer to `build_machine` and a table older than the linked LLVM must not refuse the machine the compiler runs on; any other unlisted name stays refused.

An explicit `--target-features` string is refused the same way, entry by entry (`Features::refusal_of`, in `crates/3-codegen/axle_codegen_llvm_kernel/src/machine/features.rs`), because LLVM answers an unknown feature with a warning on stderr and builds the machine without it: the program loses the instructions it was asked for and the build says nothing.

Each entry carries a sign, has no whitespace around it, and names a feature the target defines in the spelling the target defines it: a capitalised name is `Unknown`, with the lowercase feature offered. A value starting with `-` (`--target-features -avx2`) is a value, not an option.

The shape of an entry is one grammar, `FeatureEntry::parse` (`crates/0-base/axle_common/src/target/feature_entry.rs`).

The refusal reads it, and so do the readers that derive capabilities from the same string (`SimdCapabilities`, `enabled_features`), which skip an entry it rejects: the entry the user is refused for is the entry the planner ignores, and whitespace is never forgiven by one reader and passed through to LLVM by another.

| Fault | Entry | Offered |
|---|---|---|
| `Empty` | the whole value is blank | the form `+avx2,+fma` |
| `NoName` | a comma with nothing beside it (`+avx2,,+fma`, a trailing comma), a bare sign | the form |
| `Padded` | whitespace before or after an entry (`+avx2, +fma`), which LLVM does not trim | the form, with no space |
| `MissingSign` | a known feature with no `+` or `-` (`avx2`) | `+avx2` |
| `Unknown` | no feature of that name on this architecture (`+avx512`, `+avx22`, `+neon` on x86), a doubled sign (`++avx2`) or a capitalised name (`+AVX2`) | the features the entry is the start of (`avx512f`, `avx512bw`, …), else the nearest spelling (looked up lower-cased), with the sign the user wrote |

The names are not held here. `crates/3-codegen/axle_codegen_llvm_kernel/feature_shim.cpp` reads the table the target's own backend was built from (`MCSubtargetInfo`), the one thing LLVM's C API does not list, so a feature the linked LLVM gains is accepted with no table to update and a name it does not define cannot sit in one.

`Compiler::admit_target` runs `check_target_cpu` and `check_target_features` at the head of `compile_hir_to_binary`, before the runtime archives are looked for, so a refusal does not depend on which archives the machine has built, and at the head of `compile_module` and `prepare_user_module`; a split build asks it once before its codegen units fan out, so one refusal is one diagnostic and no worker builds a machine to repeat it.

`axle_codegen::target_features` is the one door to the table, so the refusal and
the `help` listing read the same set. The refusal is worded by
`msg::invalid_target_features`.

`--target`, `--target-cpu` and `--target-features` each take `help` in place of a value (`axle_common::target::OPTION_HELP_VALUE`): the CLI prints the triples, the processors of the target (`Processors::names`, plus `native` (`axle_common::target::NATIVE_CPU`) only when the target is the host, since host tuning is refused on a cross target), or the features of its backend with LLVM's description of each, and builds nothing.

A listing is written to a locked stdout and a closed pipe (`| head`) ends it quietly. A value is otherwise learnt by getting it wrong.

Two names mean "no tuning", and both live in `machine::target`: `GENERIC_CPU` is the
explicit `generic` model an object is emitted for, and `UNNAMED_CPU` (empty) is the
baseline of the triple's architecture, the key of the machines that only run
target-independent passes and so skip the processor table.

`Compiler::check_target_cpu` runs at the head of `compile_module`, the door of every user-facing compile, so a build below `-O2` (no machine built from the name; LLVM meets it only as a function attribute) is refused as well; `build_machine` repeats the check as a safety net for a caller that bypasses the compiler.

The refusal is `TargetMachineError::InvalidCpuName`, worded by `msg::invalid_target_cpu`.

## Optimization level

The user's `-O` level **is** forwarded to the codegen scheduler:
`MachineLevel::to_machine()`, the driver's reading of an `OptLevel`
(`compiler/machine_level.rs`), maps `O0 → None`, `O1 → Less`,
`O2`/`Os`/`Oz → Default`, `O3 → Aggressive` (the IR pipeline string
carries the size-vs-speed signal for `Os`/`Oz`; see
[`../optimization/overview.md`](../optimization/overview.md)).

## Reloc / code model

Every machine — here, the pass machine
([`../optimization/overview.md`](../optimization/overview.md)), and the layout scrape the
kernel's own triple pin performs — is built through the single kernel
constructor `axle_codegen_llvm_kernel::machine::build_machine(triple, cpu, features,
opt, reloc)` (SSOT, CONV-005/007). The relocation choice lives in one place:

- relocation model — `Compiler::reloc_mode()`, whose precedence is: an
  explicit `Compiler::with_reloc_mode` override always wins; otherwise a
  final ELF/Linux executable (`Compiler::with_final_exe`, set by the
  driver only when the output is a linked binary) resolves to
  `Reloc::Static` (non-PIE), and every other case — macOS, Windows,
  the relocatable-artefact paths (`--emit=object|asm`), and the
  reproducible bitcode blobs — keeps `axle_codegen_llvm_kernel::machine::DEFAULT_RELOC`
  (`Reloc::Pic`). See [`linker.md`](linker.md) §"Relocation / PIE
  policy" for the linker-side `-no-pie` that pairs with the static exe.
- code model — not a parameter at all. Every machine is built `Small`, and a
  knob no caller varies is one whose other settings nothing checks.

For reloc↔flag coherence, `axle_codegen_llvm_kernel::machine::pin_reloc_flags`
stamps the `PIC Level` / `PIE Level` module flags (value `2`) for a PIC build
and nothing for a static one; the stamp is idempotent across the repeated pins one
compile performs, because a module flag is write-once and a second write is
what `verify()` rejects.

Target registration is triple-aware — `machine::ensure_backends_for`, `Once`-guarded per triple family: native-only init for the host (cheap), the x86-64 + AArch64 pair only when the triple is not the host's.

`build_machine` calls it first thing, so every path that reaches a machine — the object emit, the pass pipeline, and `pin_to_triple` through its layout probe — registers what it needs without a caller remembering to.

The split build calls it once up front as well, to keep that process-global `Once` uncontended across the worker threads.

### The layout is pinned before the first instruction, from the target

`axle_codegen_lowering::ctx::module_target::pin` installs the triple **and** the data layout on the empty module, reading `CodegenOptions::target` (filled from `Compiler::effective_target`; `None` means the host).

That ordering is not a preference: LLVM reads the ABI alignment of a load or store from the data layout *at the moment the instruction is created*, so a layout installed afterwards changes the header and nothing else.

So the pin cannot read the host. A layout taken from the host under a cross-compiled
triple gives an x86 layout (`f80` is x86's alone, as are the `p270`/`p271`
address spaces) under an AArch64 triple, with the instructions built to
match:

```llvm
target datalayout = "…-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "aarch64-unknown-linux-gnu"
```

`prepare_user_module`'s later `pin_reloc_flags` call is what stamps the
relocation flags, which are only known once the driver has read the options.
The guard is
`tests::with_target_sets_matching_data_layout_not_the_host_one`. A test that checks only
the triple cannot see a wrong layout, so the layout is asserted on its own.

> The LLVM kernel's `build_machine` does not expose a `function-sections` setter,
> so the ELF path emulates it manually: on a Linux target
> `post_link::apply_section_partitioning` puts every defined **function**
> in its own `.text.<name>` section (invoked from `prepare_user_module`
> after internalize/globaldce), letting the linker's `--gc-sections` /
> `--icf` drop or fold dead functions. **Data-sections is deliberately not
> done** — a thread-local global (`axle_arena_cursor`, `SHF_TLS`) placed
> in a `.data.*` section conflicts with `.data`'s flags at link time.
> COFF (no `--gc-sections`) and Mach-O (already subsection-granular
> `-dead_strip`) are left untouched.

## Scratch dir — `TempBuildDir` (`scratch.rs`)

Object + linker artefacts land in a per-build scratch directory whose
leaf name combines PID + thread id + a monotonic sequence + a
nanosecond timestamp, so concurrent compiles in one process (parallel
test harnesses) never collide. RAII `Drop` removes it — including on the `?`
out of a failed emit, so a build that lost one unit leaves no partial object
set behind for anything to link.

`object_path(scratch, target, index)` names the files inside it: `module.obj` /
`module.o` at index 0 — the name a one-object build has always used — and
`module.<index>.<ext>` after that.

## File type

- `EmitFormat::Object` → `.o` (ELF / COFF / Mach-O per triple)
- `EmitFormat::Assembly` → `.s` (assembly text) — used by `--emit=asm`

## See also

- [`target.md`](target.md) — the target determining the triple
- [`linker.md`](linker.md) — links the object file into a binary
- [`lib-lookup.md`](lib-lookup.md) — which libs are linked

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Data sections for ELF globals | deliberately not done: a thread-local global placed in a `.data.*` section conflicts with `.data`'s flags at link time | a per-global section rule in `post_link::apply_section_partitioning` that excludes thread-locals explicitly |
| Code model | not a parameter: every machine is built `Small` | a `code model` argument on `build_machine`, once a caller needs another model |
