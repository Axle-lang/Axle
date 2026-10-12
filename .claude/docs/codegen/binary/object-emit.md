# Object emit — `machine::verify_and_write`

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

`module_to_binary*` emits the object into a scratch dir then drives the
linker ([`linker.md`](linker.md)). Both go through `objects_to_binary`, which
owns the scratch dir and links whatever object files were written into it — one
here, one per unit on the split path ([`codegen-units.md`](codegen-units.md)). `BinaryEmitPlan` groups the five
values both halves need; `reloc` is the reason it is a plan rather than
five positionals — a built `Machine` exposes no getter for its
relocation model, yet the linker needs it to decide `-no-pie`, so both
ends must read one field rather than two arguments that can drift.

`module_to_binary_with_machine`
reuses the pass pipeline's machine so the pass run and the
emit agree on CPU/features. The fresh-machine paths build their
`Machine` through the one kernel constructor
`axle_codegen_kernel::machine::build_machine` (see *Reloc / code model*).

### The backend is reached through one door, and that door verifies

`machine.rs::write_module` is the only Axle-side caller of
`axle_codegen_kernel::machine::verify_and_write`, which is the only place in either
crate that reaches LLVM's own `write_to_file`. The kernel function verifies
the module and *then* writes it, and returns the two durations rather than
letting a caller run one without the other.

The pairing is the point. `write_to_file` accepts an invalid module: it writes
an object, the linker accepts that object, the build is green, and the first
sign is the produced program misbehaving — or, as the kernel's own guard shows,
LLVM's backend faulting inside the write. A rule spelled "every emit path must
verify" has nothing to check, because a path that reached the backend on its own is
exactly the path with no `verify` line to find. So the gate is on the call:
`axle_internal_lint`'s `object-emit-outside-door` rule rejects
`.write_to_file(` anywhere but the kernel's `emit.rs`, in both the inline and
the rustfmt-split shape.

That is a fix, not a description: the split-binary path reused the pass
pipeline's machine and called `write_to_file` on it inline, so every `-O ≥ 2`
build of two or more codegen units skipped the verification a single-module
build does — on the one path where every module is freshly lowered.

## What `axle build --verbose` reports

`emit+link` is the codegen row; under it,

```
emit+link
├── obj-emit          LLVM turning the module into machine code
│   ├── machine       build_machine — skipped on the machine-sharing path
│   ├── verify        Module::verify at the shared choke point
│   └── backend       machine::verify_and_write's write half
└── link              the linker subprocess
```

`verify` and `backend` are the two halves the kernel's door reports back
(`EmitTimings`), so they are filed with `Profiler::record` and their memory
columns read `—`: the block they wrap is on the far side of the crate boundary.
That is the price of the two being inseparable, and `obj-emit` above them still
carries the working-set delta for the pair.

They are reported apart because they answer different questions and
respond to different work, and one fused number is what let the shape of
the cost stay unattributed. Reported apart, the reading puts `backend`
far above `link` — the belief that a build waits on the linker is off by
an order of magnitude, and nothing in the instrumentation could have said
so.

`backend` dominates because the module is large, not because any pass
misbehaves: `llc -time-passes` over the same module attributes nearly all
of it to the passes whose cost follows instruction and block count —
DAG→DAG instruction selection first, then the machine scheduler, the
greedy register allocator and the coalescer. See the ledger's perf entry
for the measured split and for what makes the module that large.

## CPU selection

```rust
pub enum TargetCpu { Generic, Native }   // default: Generic
```

- `Generic` — `GENERIC_CPU` + empty feature string. Reproducible
  outputs (CI, the stdlib bitcode build, a level below `-O2` that rebuilds a
  machine on the emit path).
- `Native` — `machine::host_cpu()`'s name + features, so
  tight loops light up AVX2 / SSE4 / etc.

The build's **default** CPU is neither: it is the effective target's portable
baseline (`machine::baseline_cpu` — `x86-64-v2` / `generic`), stamped per
function at every level and carried into the pass machine's CPU string. It
never names the build machine, so a binary built at `-O3` on one host still
runs on another. An explicit `--target-cpu` / `--target-features`
(`Compiler::with_target_cpu_attrs`) names its own axis and overrides that
default; `--target-cpu native` (`Compiler::with_native_tuning`) is the one way
back to the host CPU, and it is honoured only on a host target. Every
`-O ≥ 2` artefact — the linked binary and `--emit=asm|object` alike — is
written through that pass machine (`MachineSource::Shared`), so the
`TargetCpu` enum need not carry the flags; its `Native` variant is reached
only where a level below `-O2` rebuilds a machine on the emit path, and a
machine rebuilt as `Native` there would not do: a function whose attributes
name only a CPU takes its features from the machine, so `--target-cpu x86-64-v3`
on an AVX-512 host would emit AVX-512 into a binary meant for AVX2. Priority
per axis: explicit flag > the baseline-or-host default.

## Optimization level

The user's `-O` level **is** forwarded to the codegen scheduler:
`OptLevel::to_machine()` maps `O0 → None`, `O1 → Less`,
`O2`/`Os`/`Oz → Default`, `O3 → Aggressive` (the IR pipeline string
carries the size-vs-speed signal for `Os`/`Oz`; see
[`../optimization/overview.md`](../optimization/overview.md)).

## Reloc / code model

Every machine — here, the pass machine
([`../pipeline`](../optimization/overview.md)), and the layout scrape the
kernel's own triple pin performs — is built through the single kernel
constructor `axle_codegen_kernel::machine::build_machine(triple, cpu, features,
opt, reloc)` (SSOT, CONV-005/007). The relocation choice lives in one place:

- relocation model — `Compiler::reloc_mode()`, whose precedence is: an
  explicit `Compiler::with_reloc_mode` override always wins; otherwise a
  final ELF/Linux executable (`Compiler::with_final_exe`, set by the
  driver only when the output is a linked binary) resolves to
  `Reloc::Static` (non-PIE), and every other case — macOS, Windows,
  the relocatable-artefact paths (`--emit=object|asm`), and the
  reproducible bitcode blobs — keeps `axle_codegen_kernel::machine::DEFAULT_RELOC`
  (`Reloc::Pic`). See [`linker.md`](linker.md) §"Relocation / PIE
  policy" for the linker-side `-no-pie` that pairs with the static exe.
- code model — not a parameter at all. Every machine is built `Small`, and a
  knob no caller varies is one whose other settings nothing checks.

For reloc↔flag coherence, `axle_codegen_kernel::machine::pin_reloc_flags`
stamps the `PIC Level` / `PIE Level` module flags (value `2`) for a PIC build
and nothing for a static one; the stamp is idempotent across the 2-3 pins one
compile performs, because a module flag is write-once and a second write is
what `verify()` rejects.

Target registration is triple-aware — `machine::ensure_backends_for`,
`Once`-guarded per triple family: native-only init for the host (cheap), the
x86-64 + AArch64 pair only when the triple is not the host's. `build_machine`
calls it first thing, so every path that reaches a machine — the object emit,
the pass pipeline, and `pin_to_triple` through its layout probe — registers
what it needs without a caller remembering to. The split build calls it once
up front as well, to keep that process-global `Once` uncontended across the
worker threads.

### The layout is pinned before the first instruction, from the target

`hir_codegen::ctx::module_target::pin` installs the triple **and** the data
layout on the empty module, reading `CodegenOptions::target` (filled from
`Compiler::effective_target`; `None` means the host). That ordering is not
a preference: LLVM reads the ABI alignment of a load or store from the data
layout *at the moment the instruction is created*, so a layout installed
afterwards changes the header and nothing else.

Which is why the pin cannot read the host. It did, and a cross compile
emitted this — an x86 layout (`f80` is x86's alone, as are the `p270`/`p271`
address spaces) under an AArch64 triple, with the instructions built to
match:

```llvm
target datalayout = "…-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "aarch64-unknown-linux-gnu"
```

`prepare_user_module`'s later `pin_reloc_flags` call is what stamps the
relocation flags, which are only known once the driver has read the options.
The guard is
`tests::with_target_sets_matching_data_layout_not_the_host_one`; the
sibling test that checks only the triple stayed green through the whole
defect, which is why the layout half had to be asserted separately.

> The kernel's `build_machine` exposes no `function-sections` setter,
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

- [`target-spec.md`](target-spec.md) — TargetSpec determining triple
- [`linker.md`](linker.md) — links the object file into a binary
- [`lib-lookup.md`](lib-lookup.md) — which libs are linked
