# `std::ffi` — direct foreign-function bindings

This directory exposes platform C libraries (libc, libm, …) directly
to Axle code via the `@link_name("symbol")` annotation, which
bypasses the standard `__axle_stdlib_*` symbol mangling. No Rust
`#[axle_native]` wrapper is required — the LLVM extern declaration
resolves straight to the platform linker.

## Why

Phase 0 of the stdlib Rust → Axle migration. The goal is to let
Axle code call libc / libm directly so we can rewrite collections,
parsers, math, and IO in Axle without going through a Rust FFI
bridge. See `.claude/audit/sprint-03/STDLIB_MIGRATION_18_05_2026.md`.

## Layout

- `libc/mem.axle` — `malloc` / `free` / `memcpy` / `memset` /
  `strlen` / `strcmp`. Returns / takes opaque `ptr` typed values.
- `libc/math.axle` — libm transcendental functions (`sqrt` / `sin`
  / `cos` / `exp` / `log` / `pow` / …). All `f64`-only.

Future modules (Phase 1+):

- `libc/fs.axle` — `open` / `close` / `read` / `write` / `lseek`
- `libc/proc.axle` — `getpid` / `getcwd` / `getenv`
- `libc/socket.axle` — BSD sockets
- `libc/time.axle` — `clock_gettime` / `nanosleep`

## Usage

```axle
use std::ffi::libc::mem::libc_malloc;
use std::ffi::libc::mem::libc_free;

fn main() : i32 {
    unsafe {
        let p : ptr = libc_malloc(16);
        libc_free(p);
    }
    return 0;
}
```

## Cross-platform notes

Symbols documented here are stable across the GNU / MS C runtimes
unless noted. POSIX-only entries (`getpid`, `read`, …) will gate on
the future `@cfg(unix)` attribute (Phase 5+); for now they are
omitted from this directory.

`libm` (`sqrt`, `sin`, `cos`, …) is the only domain that is
unconditionally portable in Phase 0.
