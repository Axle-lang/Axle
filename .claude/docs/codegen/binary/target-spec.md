# `TargetSpec` — arch / OS / ABI

**What.** The compilation target: which operating system and which CPU architecture the emitted code is for.

**Why.** The target decides the LLVM triple, the data layout, the calling conventions, the library file suffixes and the linker. Each of these must come from one value, or a cross-compile would mix them.

**How.** A `TargetSpec` is a platform and an architecture. Everything downstream derives its choices from it.

`crates/3-codegen/axle_codegen/src/target.rs::TargetSpec` — compilation target spec (the struct is at `target.rs:17`). The two enums it holds are defined in `crates/0-base/axle_common/src/target.rs`.

> **Unverified:** the two enum definitions were not located by search in `crates/0-base/axle_common/src/target.rs`; the triple constants (`TARGET_TRIPLE_*`) are there.

## Shape

```rust
pub struct TargetSpec {
    pub platform: Platform, // Windows, MacOs, Linux
    pub arch: Arch,         // X86_64, Aarch64
}

pub enum Arch     { X86_64, Aarch64 }
pub enum Platform { Windows, MacOs, Linux }
```

Constructors: `TargetSpec::new(platform, arch)`, `TargetSpec::host()`
(compile-time `cfg!` detection; unrecognised host arches warn and fall
back to x86_64), and `TargetSpec::from_triple_str(&str) -> Option<Self>`
(the CLI gates `--target` arguments through it so an unknown triple is a
typed CLI error, not a deep LLVM panic). Predicates: `is_windows()` /
`is_macos()` / `is_linux()`; the static/import library suffix is derived
from `is_windows()` at the lookup sites.

## Supported triples (`triple()`)

| Arch + Platform | LLVM triple |
|---|---|
| `X86_64 + Linux` | `x86_64-unknown-linux-gnu` |
| `X86_64 + Windows` | `x86_64-pc-windows-msvc` |
| `X86_64 + MacOs` | `x86_64-apple-darwin` |
| `Aarch64 + Linux` | `aarch64-unknown-linux-gnu` |
| `Aarch64 + Windows` | `aarch64-pc-windows-msvc` |
| `Aarch64 + MacOs` | `aarch64-apple-darwin` |

The macOS triples carry no minimum-version suffix (`TARGET_TRIPLE_MACOS_*` in `axle_common::target`), so the toolchain picks the SDK default; an older deployment target is not set by this table.

## Cross-compilation

`Compiler::new(name).with_target(spec)` routes to the `Machine` matching the triple. Codegen generates generally portable IR; the only differences come from:
- Per-platform calling conventions
- Library lookup ([`lib-lookup.md`](lib-lookup.md)) which changes the suffix (`.lib` Windows vs `libfoo.a` Unix)
- Linker invocation ([`linker.md`](linker.md)) — `lld-link` (Windows) vs the cc-driven `ld.lld` path (Unix)

## Default

Without `.with_target(...)`, `Compiler::effective_target()` falls back
to `TargetSpec::host()` (compile-time `cfg!` detection).

## See also

- [`object-emit.md`](object-emit.md) — the machine, and the door that emits through it
- [`linker.md`](linker.md) — lld subprocess per-platform
- [`lib-lookup.md`](lib-lookup.md) — stdlib + system lib resolution

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| musl and other non-glibc ABIs | not in `triple()`; a musl user needs a wrapper around the linker | a new ABI axis on `TargetSpec` in `target.rs`, a `triple()` row per combination, and the linker's system-library list in `binary/linker` |
| Target OS versions (macOS deployment target) | no minimum-version suffix; the toolchain's SDK default applies | a version field on `TargetSpec` threaded into the triple |
