# `Target` — the operating system and the architecture of a build

**What.** The compilation target: which operating system and which CPU
architecture the emitted code is for.

**Why.** The target decides which port of a module tree compiles, which
`@target(…)` declarations sema keeps, the LLVM triple, the data layout, the
library file suffixes and the linker. Each of these must come from one value,
or a cross-compile would mix them.

**How.** A `Target` is an operating system and an architecture, defined once
in `axle_common`. The driver resolves it and every layer below is handed the
same value.

```
           --target <triple>            (none)
                  │                        │
                  ▼                        ▼
        Target::from_triple          Target::host
                  └───────────┬────────────┘
                              ▼
                    Target { os, arch }
                              │
      ┌──────────────┬────────┴────────┬───────────────────┐
      ▼              ▼                 ▼                   ▼
 TargetFacts     triple()          library suffix      linker
 (+ one crate's  pinned on the     lib<stem>.a or      lld-link in-process
  features):     module with its   <stem>.lib          | cc + ld.lld
  ports, @target data layout       (is_windows())      (is_windows / is_linux)
```

## Where it lives

| Item | Location |
|---|---|
| `Target`, `Platform`, `Arch` | `crates/0-base/axle_common/src/target/identity.rs` |
| Triple constants (`TARGET_TRIPLE_*`), `triple_for`, `axes_of_triple` | `crates/0-base/axle_common/src/target/identity.rs` |
| `TargetFacts`: a `Target` and one crate's features | `crates/0-base/axle_common/src/target/identity.rs` |
| `TargetPredicate`: what a port or a `@target(…)` asks of those facts | `crates/0-base/axle_common/src/target/predicate.rs` |

The value sits in the base layer because the layers that read it may not
depend on one another: the project resolver names no back end, and the link
names none either.

## Shape

```rust
pub struct Target {
    pub os: Platform, // Windows, MacOs, Linux
    pub arch: Arch,   // X86_64, Aarch64
}
```

A `Target` is built as a literal. Its doors:

| Door | Answers |
|---|---|
| `Target::host()` | the machine the compiler runs on |
| `Target::from_triple(&str)` | the target a triple names, or `None` |
| `Target::of_cargo_build_env()` | the target cargo builds the current crate for, or a typed refusal |
| `triple()` | the triple naming the target |
| `is_windows()`, `is_macos()`, `is_linux()` | the operating system, as a question |
| `probes_its_own_stack()` | whether a large frame must probe its own stack |

The CLI gates `--target` through `from_triple`, so an unknown triple is a
typed CLI error and not a deep LLVM failure.

A build script reads its target through `of_cargo_build_env`, never through
`host()`: the script runs on the build machine, and the blob it compiles is
embedded in a compiler that may be built for another.

## Supported triples (`triple()`)

| Arch + Platform | LLVM triple |
|---|---|
| `X86_64 + Linux` | `x86_64-unknown-linux-gnu` |
| `X86_64 + Windows` | `x86_64-pc-windows-msvc` |
| `X86_64 + MacOs` | `x86_64-apple-darwin` |
| `Aarch64 + Linux` | `aarch64-unknown-linux-gnu` |
| `Aarch64 + Windows` | `aarch64-pc-windows-msvc` |
| `Aarch64 + MacOs` | `aarch64-apple-darwin` |

The macOS triples carry no minimum-version suffix (`TARGET_TRIPLE_MACOS_*` in
`axle_common::target`), so the toolchain picks the SDK default. An older
deployment target is not set by this table.

## Cross-compilation

`Compiler::new(name).with_target(target)` routes to the `Machine` matching the
triple. Codegen emits generally portable IR. Three things differ per target:

1. the calling conventions;
2. the library lookup, which changes the suffix (`.lib` on Windows, `lib<name>.a`
   elsewhere) — see [`lib-lookup.md`](lib-lookup.md);
3. the linker invocation — `lld-link` on Windows, the cc-driven `ld.lld` path
   on Unix — see [`linker.md`](linker.md).

## Default

A build with no `--target` is for the host, and `Target::host()` is the one
definition of the host.

`PipelineOptions::effective_target()` is where the driver resolves it; the
facts sema is given are built from that same answer. `Compiler` and
`AnalyzeOptions` still accept an absent target and resolve it to
`Target::host()` themselves, which serves the callers that build them without
a driver (build scripts, tests, the fuzz harnesses).

The module is pinned to the triple and its data layout by
`axle_codegen_lowering::ctx::module_target::pin`.

## See also

- [`object-emit.md`](object-emit.md) — the machine, and the door that emits through it
- [`linker.md`](linker.md) — lld subprocess per-platform
- [`lib-lookup.md`](lib-lookup.md) — stdlib + system lib resolution

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| musl and other non-glibc ABIs | not in `triple()`; a musl user needs a wrapper around the linker | a new ABI axis on `Target`, a `triple()` row per combination, and the linker's system-library list in `crates/3-codegen/axle_link/src/system_libs/` |
| Target OS versions (macOS deployment target) | no minimum-version suffix; the toolchain's SDK default applies | a version field on `Target` threaded into the triple |
| CPU, feature string and native tuning | carried beside the target, as separate `Compiler` and `PipelineOptions` fields | the resolved value the driver hands down |
