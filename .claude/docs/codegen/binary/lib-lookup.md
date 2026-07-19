# Library lookup — Axle staticlibs

`crates/3-codegen/axle_codegen/src/binary/lib_lookup.rs` — locates the
precompiled Axle staticlibs (`libaxle_stdlib.a` / `libaxle_runtime.a`,
or their `.lib` counterparts on Windows) at link time. The search is
**relocatable**: nothing is baked into the binary at build time, so
unzipping a release archive anywhere on disk works.

## Search order — `find_axle_lib(target, stem, env_var_full)`

Relocatable layouts around the running executable first, then env
overrides:

1. `<exe_dir>/<lib_name>` — standard `rustc` / `clang` layout
2. `<exe_dir>/lib/<lib_name>` — `bin/` + `lib/` split
3. `<exe_dir>/../<lib_name>` — `cargo test` layout (test bin in
   `target/{profile}/deps/`, staticlib in `target/{profile}/`)
4. `<exe_dir>/../lib/axle/<lib_name>` — Debian FHS / prefix install
   (binary at `<prefix>/bin/axle`, libs under `<prefix>/lib/axle/`)
5. `AXLE_STDLIB` / `AXLE_RUNTIME` env — explicit full-path override
6. `AXLE_LIB_DIR` env — directory override
7. Typed `CodegenError::RuntimeLibNotFound { lib_name, searched }` —
   the error lists every path tried

Env var names and the stems come from `axle_common::abi::libraries`
(`STDLIB_STEM` / `RUNTIME_STEM` / `STDLIB_PATH_ENV` /
`RUNTIME_PATH_ENV` / `LIB_DIR_ENV`).

`verify_runtime_libs_available(target)` runs the same lookup as a
pre-flight from `compile_hir_to_binary`, so a missing staticlib
surfaces as a typed error before any LLVM work instead of a doomed
link step.

## Per-target suffix

| Platform | Shape |
|---|---|
| Linux / macOS | `lib<stem>.a` (`lib` prefix, `.a` suffix) |
| Windows MSVC | `<stem>.lib` (no prefix, `.lib` suffix) |

The suffix is computed from `target.is_windows()` — the **target**, not
the host, so cross-compiling picks the right shape (pinned by the
`find_axle_lib_suffix_follows_target_not_host` test).

## System libs

System libraries are not looked up here — the linker stage adds them
directly: `-lpthread -ldl -lm -lrt -lutil` on glibc-style Unix (via the
cc driver), nine `/DEFAULTLIB:` entries on Windows (resolved by
lld-link via the MSVC SDK). See [`linker.md`](linker.md) for both
lists and the glibc/musl caveat.

## See also

- [`linker.md`](linker.md) — lld invocation consuming these paths
- [`target-spec.md`](target-spec.md) — TargetSpec dictates suffix shape
- `crates/5-stdlib/axle_stdlib/build.rs` — produces `libaxle_stdlib.a`
