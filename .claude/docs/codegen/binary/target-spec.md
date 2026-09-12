# `TargetSpec` — arch / OS / ABI

`crates/3-codegen/axle_codegen/src/target.rs::TargetSpec` — compilation target spec.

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

The macOS triples carry no minimum-version suffix — the toolchain picks
the SDK default (override via `--target` for older deployment targets).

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
