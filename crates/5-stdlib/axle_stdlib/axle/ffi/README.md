# `std::ffi` — direct foreign-function bindings

This directory exposes platform C libraries (libc, libm) and the Axle
runtime's own C-ABI symbols directly to Axle code via the
`@link(symbol = "symbol")` annotation, which bypasses the standard
`__axle_stdlib_*` symbol mangling. No Rust `#[axle_native]` wrapper is
required — the LLVM extern declaration resolves straight to the platform
linker (or to `libaxle_runtime.a` for the runtime bindings).

## Why

These bindings let pure-Axle stdlib code (collections, parsers, math, IO)
call libc / libm and the runtime directly, without routing every call
through a Rust FFI shim. A binding declared here is the single home for
its `@link` symbol, so the same C symbol is never declared twice in
one compiled module.

## Layout

`libc/` holds the C standard-library bindings; `libm.axle` sits beside it
because the math library is a separate link unit (`-lm` on Linux, folded
into the CRT elsewhere). `panic`, `path`, `file`, `env` and `args` bind the
Axle runtime's own `extern "C"` surface, one module per theme.

- `libc/mem.axle` — `malloc` / `calloc` / `realloc` / `free` / `memcpy` /
  `memcmp`. Takes and returns opaque `ptr`-typed values, for raw-buffer
  code.
- `libc/cstr.axle` — `<string.h>` functions taking an Axle `string`
  (marshalled as a NUL-terminated `i8*`) rather than a raw `ptr`, for
  pure-Axle text code. Both forms resolve to the same libc symbol; a
  module picks the binding matching its operands.
- `libc/fs.axle` — `fopen` / `fclose` / `fread` / `fwrite` / `fseek` /
  `ftell` / `remove` and the `SEEK_*` constants (ISO C `<stdio.h>`).
- `libm.axle` — transcendental functions (`sqrt` / `sin` / `cos` / `exp`
  / `log` / `pow` / …), reached as `libm::sqrt(...)`. All `f64`-only.
- `panic.axle` — the panic reporter (`axle_panic_msg`), which aborts with a
  described message.
- `path.axle` — the stat / mkdir / cwd / exe-path shims whose libc names
  diverge per OS (`axle_rt_path_kind`, `axle_rt_path_mtime_ms`,
  `axle_rt_mkdir`, `axle_rt_getcwd`, `axle_rt_exe_path`, …). Paths cross as
  Axle `string`; statuses use `0` = success.
- `file.axle` — `fileOpen` and its `OPEN_*` mode codes, the open that goes
  through the runtime so a non-ASCII name reaches the right file on Windows.
- `env.axle` — the environment shims (`axle_rt_env_get` / `_is_set` /
  `_set` / `_unset`) and the sizes a reader starts from.
- `args.axle` — the command line (`axle_rt_arg_count` / `axle_rt_arg_at`).

## Usage

```axle
use std::ffi::libc::{libc_malloc, libc_free};
use std::ffi::libm;

fn main() : i32 {
    unsafe {
        let p : ptr = libc_malloc(16);
        libc_free(p);
    }
    let r : f64 = libm::sqrt(16.0);
    return 0;
}
```

A raw-pointer cast outside an `unsafe { … }` block is rejected by sema
(E0707), mirrored at the stdlib boundary by
`tools/watchdogs/check_no_raw_ptr_outside_unsafe.sh`.

## Cross-platform notes

The libc symbols bound here are stable across the GNU / MS C runtimes.
The runtime bindings (`path`, `file`, `env`, `args`) are the seam for operations whose
libc spelling diverges per OS: the divergence is resolved once inside
`axle_runtime`, so the Axle side sees one stable symbol per operation.
`libm` (`sqrt`, `sin`, `cos`, …) is unconditionally portable.

## See also

- `crates/4-runtime/axle_runtime/` — the `axle_rt_*` symbols the runtime modules bind
- `axle_common::abi` — canonical names for the `__axle_*` runtime symbols
- `crates/7-dev/axle_doc/` — generates the per-module reference pages
  (`ffi/libc/mem`, `ffi/libc/cstr`, `ffi/libc/fs`, `ffi/libm`, `ffi/panic`, `ffi/path`,
  `ffi/file`, `ffi/env`, `ffi/args`)
