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

## [0.1.0] - 2026-04-26

First packaged release. The compiler is functional end-to-end and now
ships in two distributable formats.

### Added
- `axle` compiler driver and `axle-lsp` language server, distributed
  together as a `.deb` (Linux x86_64, GPG-signed) and an `.msi`
  (Windows x86_64, unsigned).
- GitLab CI pipeline (`.gitlab-ci.yml` + `.gitlab/ci/*.yml`) producing
  both formats on `v*.*.*` tags. Windows binaries are cross-compiled
  from a Linux runner via `cargo-xwin` and a prebuilt LLVM 18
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
