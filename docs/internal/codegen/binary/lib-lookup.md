# Library lookup — Axle staticlibs

**What.** How the linker finds the four precompiled Axle archives (stdlib, runtime, TLS, reactor).

**Why.** The search must be relocatable, so a release archive works wherever it is unpacked, and it must never link a set of archives built at different times.

**How.** The four archives are searched as one set first, then one at a time, with an error that lists every path tried.

`crates/3-codegen/axle_codegen/src/binary/lib_lookup.rs` — locates the
precompiled Axle staticlibs (`libaxle_stdlib.a` / `libaxle_runtime.a`,
or their `.lib` counterparts on Windows) at link time. The search is
**relocatable**: nothing is baked into the binary at build time, so
unzipping a release archive anywhere on disk works.

## Search order — `find_axle_lib(target, stem, env_var_full)`

The per-archive full-path override first, then the relocatable layouts
around the running executable, then the directory override. Steps 2 to 6 are
one list, `search_directories`, that the set rule and the per-archive search
both read, so a layout is added in one place and the diagnostic names it from
the same row.

The four archives are resolved **as a set**: the first directory below that
holds all of them answers for all of them. Resolved one at a time, a tree
predating the newest archive — any dev or install tree built before it — has
three of four beside the executable and takes the fourth from `AXLE_LIB_DIR`,
linking a stdlib and a runtime from one build against a TLS or a reactor from
another, with nothing downstream able to tell. The per-archive search below is
the fallback when no directory holds the set, and it is what produces the
diagnostic; a full-path override (`AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_TLS` /
`AXLE_REACTOR`) is a deliberate mix and stands the set rule down.

1. `AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_TLS` / `AXLE_REACTOR` env —
   explicit full-path override, one per archive. First, because it is the
   only entry a caller names on purpose: behind the relocatable layouts, the
   dev archives a `cargo build` leaves beside `axle.exe` would shadow it and
   be linked without a word
2. `<exe_dir>/<lib_name>` — standard `rustc` / `clang` layout
3. `<exe_dir>/lib/<lib_name>` — `bin/` + `lib/` split
4. `<exe_dir>/../<lib_name>` — `cargo test` layout (test bin in
   `target/{profile}/deps/`, staticlib in `target/{profile}/`)
5. `<exe_dir>/../lib/axle/<lib_name>` — Debian FHS / prefix install
   (binary at `<prefix>/bin/axle`, libs under `<prefix>/lib/axle/`)
6. `AXLE_LIB_DIR` env — directory override
7. Typed `CodegenError::RuntimeLibNotFound { lib_name, searched }` —
   the error lists every path tried

```
                resolve {stdlib, runtime, tls, reactor} archives
                              │
        does one directory among 1..4 hold all four?  ── yes ──▶ that directory
                              │                                    answers for all four
                              │ no
                              ▼
              per-archive fallback (steps 1-6 above, independently
              for each of stdlib / runtime / tls / reactor)
                              │
              found for this archive?  ── yes ──▶ use it
                              │ no
                              ▼
              CodegenError::RuntimeLibNotFound { lib_name, searched }
```

A full-path override (`AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_TLS` /
`AXLE_REACTOR`) is a deliberate mix. When any one of them is set, the set rule
is skipped for all four archives, and each archive is then resolved on its own
by the per-archive search, even the archives that no override names.

Env var names and the stems come from `axle_common::abi::libraries`
(`STDLIB_STEM` / `RUNTIME_STEM` / `TLS_STEM` / `REACTOR_STEM` /
`STDLIB_PATH_ENV` / `RUNTIME_PATH_ENV` / `TLS_PATH_ENV` /
`REACTOR_PATH_ENV` / `LIB_DIR_ENV`). The same lookup is
exposed as `TargetSpec::runtime_lib_paths` so the driver's build cache can fold
the archives it will link against into its key.

`TargetSpec::verify_runtime_libs_available` (`crates/3-codegen/axle_codegen/src/binary/lib_lookup.rs`) runs the
same lookup as a pre-flight from `compile_hir_to_binary` (`crates/3-codegen/axle_codegen/src/compiler/emit.rs`),
so a missing staticlib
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
cc driver), ten `/DEFAULTLIB:` entries on Windows, found in a sysroot or by
lld-link's own search ([`system-libs.md`](system-libs.md)). See
[`linker.md`](linker.md) for both lists and the glibc/musl caveat.

## See also

- [`linker.md`](linker.md) — lld invocation consuming these paths
- [`target-spec.md`](target-spec.md) — TargetSpec dictates suffix shape
- `crates/5-stdlib/axle_stdlib/build.rs` — produces `libaxle_stdlib.a`

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Same-build check across the four archives | the set rule tests presence in one directory, not that the four were built together; a hand-assembled directory passes | a build stamp carried by each archive and compared in `lib_lookup` before the set is accepted |
