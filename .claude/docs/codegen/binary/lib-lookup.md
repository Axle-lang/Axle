# Library lookup — stdlib + system libs

`crates/axle_codegen/src/binary/lib_lookup.rs` — resolves paths to `libaxle_runtime.a` / `libaxle_stdlib.a` + system libs.

## Stdlib + runtime resolution

`find_axle_lib(target, stem, env_var)` searches for `libaxle_<stem>.a` (or `axle_<stem>.lib` on Windows) in this order:

1. **Env override**: `AXLE_STDLIB_PATH` (direct file path)
2. **`AXLE_LIB_DIR` env**: directory to search
3. **Next to `axle.exe`**: `<exe_dir>/libaxle_<stem>.a`
4. **`target/{profile}/`**: cargo standard layout
5. **System**: `/usr/local/lib/`, `/usr/lib/` (rare)

Loud-fails if not found, with list of paths tried.

## Per-target suffix

| Platform | Suffix |
|---|---|
| Linux / macOS | `libaxle_<stem>.a` (`lib` prefix, `.a` suffix) |
| Windows MSVC | `axle_<stem>.lib` (no prefix, `.lib` suffix) |

`TargetSpec::lib_suffix()` returns the right shape per target (not host — important for cross-compile).

## System libs

On glibc-style Linux:
```
-lpthread -ldl -lm -lrt -lutil
```

Hardcoded today. Tracking for per-lib fallback (try each independently + fallback) or doc "Axle assumes glibc": [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §9.

On Windows: `kernel32.lib`, `user32.lib`, `advapi32.lib`, `ws2_32.lib` per needs. Auto-resolved by lld-link via the MSVC SDK.

## See also

- [`linker.md`](linker.md) — lld invocation consuming these paths
- [`target-spec.md`](target-spec.md) — TargetSpec dictates suffix shape
- `crates/axle_stdlib/build.rs` — produces `libaxle_stdlib.a` (step 2)
