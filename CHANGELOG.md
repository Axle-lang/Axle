# Changelog

All notable changes to the Axle compiler are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- Release profile retuned for runtime speed over binary size:
  `opt-level = 3`, `lto = true`, `codegen-units = 1`, `panic = "abort"`,
  `strip = "symbols"`. The workspace also builds `libaxle_runtime.a` and
  `libaxle_stdlib.a`, which are linked into every user program, so their
  hot paths (arena alloc, refcount, println, collections) need real
  codegen — `axle_runtime` / `axle_stdlib` are pinned to `opt-level = 3`
  in dev and test as well.

## [0.5.2] - 2026-07-13

Additive release. The language only gains capabilities — v0.5.1 sources
compile and run identically. `ArrayList<T>.sort()`, written entirely in
Axle, now beats Rust `slice::sort_unstable` and C++ `std::sort` on 2M
random i64 (53.8 ms vs 59.4 ms vs 149 ms, -O3 -march=native, identical
output).

### Added
- `ArrayList<T>.sort()` picks its algorithm by element type via a
  `match type T`: an in-place **LSD radix sort** for integer / `bool` /
  `char` / `f32` / `f64`, and the comparison **introsort** over
  `compare(a, b)` for `string` / class.
- `ArrayList<T>.sort(dir : Sort)` overload with `enum Sort { Up, Down }`,
  and `reserve(capacity)` (pre-sizes the backing buffer, like
  `Vec::with_capacity`). `sortDescending()` now radixes on the inverted
  key — descending with no separate reverse pass.
- `getUnchecked` / `setUnchecked` (E0708) — trusted bounds-guard-skipping
  array read/write, confined to `unsafe` (the Axle counterpart of Rust
  `slice::get_unchecked`).
- `sortKey(x) : i64` builtin — an order-preserving radix key,
  type-dispatched at codegen (a sibling of `compare`).
- `|`-alternation in `match type` patterns (`i8 | i16 | i32 => …`), and
  `match type` usable in statement position.

### Changed
- The kernel `BuiltinDispatcher` is built once per compilation (stored on
  `ProgramCodegen`, consulted via a copy-out `lookup`) instead of rebuilt
  on every builtin call; codegen wires its builtins as one declarative
  table fed to `from_entries`.

### Fixed
- Method overloading on a generic stdlib class: slot remap by (name,
  ordinal), per-occurrence metadata lookup, user-side enum resolution +
  global dedup, and a generic-body type-map that resolves referenced
  enums / traits, not only classes.
- `char` excluded from the three-way compare fold (it lowers unsigned;
  the fold stamped signed). The out-of-range builtin message no longer
  names the removed `BUILTIN_NAMES`.

## [0.1.0] - 2026-04-26

First packaged release. The compiler is functional end-to-end and now
ships in two distributable formats.

### Added
- `axle` compiler driver and `axle-lsp` language server, distributed
  together as a `.deb` (Linux x86_64, GPG-signed) and an `.msi`
  (Windows x86_64, unsigned).
- GitLab CI pipeline (`.gitlab-ci.yml` + `.gitlab/ci/*.yml`) producing
  both formats on `v*.*.*` tags. Windows binaries are cross-compiled
  from a Linux runner via `cargo-xwin` and a prebuilt LLVM 21
  Windows static archive baked into the CI image.
- FHS-aware runtime library lookup: `axle` installed at `/usr/bin/axle`
  finds `libaxle_stdlib.a` / `libaxle_runtime.a` under `/usr/lib/axle/`
  automatically (4th relocatable lookup path
  `<exe_dir>/../lib/axle/{lib_name}`).

### Changed
- Release profile tuned for size: `opt-level = "z"`, `panic = "abort"`,
  `strip = "symbols"`. Combined effect: `axle-lsp` 5.3 MB → 2.2 MB.
  `axle.exe` stays around 81 MB (LLVM static link is the dominant cost).
- `find_axle_lib` search order is now distribution-friendly:
  `<exe_dir>/`, `<exe_dir>/lib/`, `<exe_dir>/../`, `<exe_dir>/../lib/axle/`,
  `AXLE_STDLIB` / `AXLE_RUNTIME` env, `AXLE_LIB_DIR` env. No build-time
  absolute path is baked into shipped binaries.
