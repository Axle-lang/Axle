# `TargetSpec` — arch / OS / ABI

`crates/axle_codegen/src/target.rs::TargetSpec` — compilation target spec.

## Shape

```rust
pub struct TargetSpec {
    pub arch: Arch,         // X86_64, AArch64
    pub platform: Platform, // Linux, Windows, Darwin
}

pub enum Arch {
    X86_64,
    AArch64,
}

pub enum Platform {
    Linux,
    Windows,
    Darwin,
}
```

## Supported triples

| Arch + Platform | LLVM triple |
|---|---|
| `X86_64 + Linux` | `x86_64-unknown-linux-gnu` |
| `X86_64 + Windows` | `x86_64-pc-windows-msvc` |
| `X86_64 + Darwin` | `x86_64-apple-darwin` |
| `AArch64 + Linux` | `aarch64-unknown-linux-gnu` |
| `AArch64 + Windows` | `aarch64-pc-windows-msvc` |
| `AArch64 + Darwin` | `aarch64-apple-darwin` |

## Cross-compilation

`Compiler::new(name).with_target(spec)` routes to the `TargetMachine` matching the triple. Codegen generates generally portable IR; the only differences come from:
- Per-platform calling conventions
- Library lookup ([`lib-lookup.md`](lib-lookup.md)) which changes the suffix (`.lib` Windows vs `libfoo.a` Unix)
- Linker invocation ([`linker.md`](linker.md)) — `lld-link` (Windows) vs `ld.lld` (Unix)

## Default

Without `.with_target(...)`, `TargetMachine::get_default_triple()` is used (= host).

## See also

- [`object-emit.md`](object-emit.md) — TargetMachine emit
- [`linker.md`](linker.md) — lld subprocess per-platform
- [`lib-lookup.md`](lib-lookup.md) — stdlib + system lib resolution
