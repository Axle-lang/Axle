# axle_link — object files → native executable

The last step of a build: the object files a back end wrote, plus the Axle
archives and the platform's system libraries, become one executable.

The crate generates no code. Inside the workspace it depends on `axle_common` alone: no HIR, no LLVM, no
back end. The target it links for is `axle_common::target::Target`, the value
every layer of a build is handed. A back end hands it object files and gets an image.

```
object files (.o / .obj, written by the back end)
  │
  ▼
link_to_executable(LinkRequest)
  ├──► Windows target: the lld-link command line, run by the CoffLinker the caller lends
  └──► Unix target:    cc -fuse-ld=lld, spawned
  │
  ▼
native executable
```

## What it owns

| Module | Holds |
|---|---|
| `linker` | The link line for each platform (`linker/argv.rs`, `linker/flags.rs`) and the run. |
| `lib_lookup` | The search for the precompiled Axle staticlibs (`AXLE_STDLIB` / `AXLE_RUNTIME` / `AXLE_LIB_DIR`, then paths relative to the compiler binary), resolved as a set. |
| `system_libs` | The Windows system libraries a link names, and which source serves them: the `AXLE_SYSROOT` folder, the sysroot Axle manages, or the linker's own search. |
| `error` | `LinkError`, and the wording of every failure. |

## The lent linker

A Windows image is linked by LLD running inside the compiler, and LLD belongs to
the LLVM back end. `link_to_executable` therefore takes a `CoffLinker`: the
caller that holds LLD hands it in, and this crate stays free of it.

The request reads the target, never the host: anything reading `cfg!(windows)`
instead of `target` would silently ignore a cross-compile.

## Errors

`LinkError`, three variants: `Failed` (the linker could not run or refused the
line), `RuntimeLibNotFound` (an Axle archive is missing, with every path
searched) and `SystemLibsNotFound` (a missing Windows toolchain, with the two
ways out). A back end asks for the two "not found" variants before it
generates any code, through `RuntimeArchives::locate` and `SystemLibs::locate`.

## See also

- `docs/internal/codegen/binary/linker.md`, `lib-lookup.md`, `system-libs.md`, `target.md`
- `crates/3-codegen/axle_codegen/src/binary/README.md` — the object files this crate is handed
