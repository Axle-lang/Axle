# `TargetSpec` — arch / OS / ABI

**What.** The compilation target: which operating system and which CPU
architecture the emitted code is for.

**Why.** The target decides the LLVM triple, the data layout, the calling
conventions, the library file suffixes and the linker. Each of these must come
from one value, or a cross-compile would mix them.

**How.** A `TargetSpec` is a platform and an architecture. Everything
downstream derives its choices from it.

```
                 TargetSpec { platform, arch }
                              │
      ┌──────────────┬────────┴────────┬───────────────────┐
      ▼              ▼                 ▼                   ▼
 triple()      data layout        library suffix      linker
 (LLVM triple  pinned on the      lib<stem>.a or      lld-link in-process
  for Machine) module before any  <stem>.lib          | cc + ld.lld
                instruction      (is_windows())      (is_windows / is_linux)
```

## Where it lives

| Item | Location |
|---|---|
| `TargetSpec` struct and its methods | `crates/3-codegen/axle_codegen/src/target.rs` (struct at `target.rs:19`) |
| `Arch` and `Platform` enums | `crates/0-base/axle_common/src/target.rs` |
| Triple constants (`TARGET_TRIPLE_*`) and `triple_for` | `crates/0-base/axle_common/src/target.rs` |

The enums sit in `axle_common` beside the triple spellings, so the CLI and
codegen read the same vocabulary.

## Shape

```rust
pub struct TargetSpec {
    pub platform: Platform, // Windows, MacOs, Linux
    pub arch: Arch,         // X86_64, Aarch64
}

pub enum Arch     { X86_64, Aarch64 }
pub enum Platform { Windows, MacOs, Linux }
```

Constructors and predicates:

- `TargetSpec::new(platform, arch)`.
- `TargetSpec::host()` detects the host with compile-time `cfg!`. An
  unrecognised host architecture prints a warning and falls back to x86_64.
- `TargetSpec::from_triple_str(&str) -> Option<Self>` parses a recognised
  triple. The CLI gates `--target` through it, so an unknown triple is a typed
  CLI error rather than a deep LLVM failure.
- `is_windows()`, `is_macos()`, `is_linux()`. The static and import library
  suffix is derived from `is_windows()` at the lookup site
  (`binary/lib_lookup.rs`).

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

`Compiler::new(name).with_target(spec)` routes to the `Machine` matching the
triple. Codegen emits generally portable IR. Three things differ per target:

1. the calling conventions;
2. the library lookup, which changes the suffix (`.lib` on Windows, `lib<name>.a`
   elsewhere) — see [`lib-lookup.md`](lib-lookup.md);
3. the linker invocation — `lld-link` on Windows, the cc-driven `ld.lld` path
   on Unix — see [`linker.md`](linker.md).

## Default

Without `.with_target(...)`, `Compiler::effective_target()` falls back to
`TargetSpec::host()`. The module is pinned to that triple and its data layout
by `hir_codegen::ctx::module_target::pin`, which treats an unresolved target as
the host.

## See also

- [`object-emit.md`](object-emit.md) — the machine, and the door that emits through it
- [`linker.md`](linker.md) — lld subprocess per-platform
- [`lib-lookup.md`](lib-lookup.md) — stdlib + system lib resolution

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| musl and other non-glibc ABIs | not in `triple()`; a musl user needs a wrapper around the linker | a new ABI axis on `TargetSpec` in `target.rs`, a `triple()` row per combination, and the linker's system-library list in `binary/linker` |
| Target OS versions (macOS deployment target) | no minimum-version suffix; the toolchain's SDK default applies | a version field on `TargetSpec` threaded into the triple |
