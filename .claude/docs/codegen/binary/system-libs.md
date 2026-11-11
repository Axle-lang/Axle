# System libraries of a Windows link

**What.** A Windows image imports from the operating system and the C runtime
through ten import libraries. They ship with neither Axle nor Windows: they
belong to the Windows SDK and the MSVC toolset. This page says which libraries a
link names, where they are found, and what a machine without them is told.

**Why.** A machine that has only the Axle installer cannot link, and the linker
says so in its own words: `could not open 'kernel32.lib'`, a file the user never
named. The compiler knows what that means and says it.

Code: `crates/3-codegen/axle_codegen/src/binary/system_libs/`.

## The list

`WINDOWS_SYSTEM_LIBS` in `binary/system_libs/required.rs` is the one list. It is
read three times, so a library added there is covered at once:

| Reader | What it does with the list |
|---|---|
| The link line (`binary/linker/argv.rs`) | asks for each one with `/DEFAULTLIB:` |
| A sysroot (`Sysroot::missing`) | is complete only when it holds each one |
| A failed link (`system_libs_missing_in`) | is a missing toolchain when LLD's report names one |

## Where they come from

```
SystemLibs::locate(target, host)
 │
 ├─ target is not Windows ─────────────▶ nothing added
 │
 ├─ AXLE_SYSROOT is set
 │    ├─ holds the whole list ─────────▶ its three directories, as /LIBPATH:
 │    └─ misses a library ─────────────▶ refused, naming the library
 │
 ├─ the Axle sysroot holds the list ───▶ its three directories, as /LIBPATH:
 │
 └─ otherwise ─────────────────────────▶ nothing added: the linker searches
                                          %LIB%, then the Visual Studio it detects
```

| Source | Where | When it is incomplete |
|---|---|---|
| `AXLE_SYSROOT` | the directory the variable names | **refused**: an explicit choice that silently fell through to another install would override nothing |
| The Axle sysroot | `%LOCALAPPDATA%\Axle\toolchains\windows-msvc` (elsewhere `~/.axle/toolchains/windows-msvc`) | stepped over: it is Axle's own guess, and a Visual Studio install gets its chance |
| The linker's search | `%LIB%`, then the install LLD detects | the link fails, and the failure is turned into the refusal below |

A sysroot's directories go on the line **after** the user's own `/LIBPATH:`
entries and ahead of the linker's search, so a machine holding both a sysroot
and Visual Studio links against the sysroot every time.

Nothing here reads the registry or looks for a Visual Studio install. LLD
already does, and a second detection would disagree with the one that decides.
That is also why the missing case is recognised **after** the link and not
predicted before it: the only exact answer to "are they there" is the link.

## The sysroot layout

The layout is the one `xwin splat` writes, so a tree that tool produces is a
sysroot as it stands:

```
<root>/crt/lib/<arch>/        msvcrt.lib, vcruntime.lib
<root>/sdk/lib/um/<arch>/     kernel32.lib, ntdll.lib, user32.lib, ws2_32.lib,
                              advapi32.lib, userenv.lib, bcrypt.lib
<root>/sdk/lib/ucrt/<arch>/   ucrt.lib
```

`<arch>` is `x86_64` or `aarch64`, read from the **target**. A sysroot serves a
link only as a set: a tree missing one library does not answer for the nine it
has, because two C runtimes of different versions on one line is what a set rule
exists to prevent.

## What a machine without them is told

`CodegenError::SystemLibsNotFound` names the libraries, every place searched,
and the two ways out (the Visual Studio Build Tools, or `AXLE_SYSROOT`). It is
raised at two points:

| Point | Trigger |
|---|---|
| Before any LLVM work (`TargetSpec::verify_system_libs_located`, called beside the archive check) | `AXLE_SYSROOT` is set and incomplete |
| After a refused link (`SystemLibs::missing_toolchain`) | LLD's report says it could not open a library of the list |

A link refused for any other reason, or for a library the user named, keeps
LLD's own report.

## `axle toolchain`

`crates/6-tools/axle_cli/src/commands/toolchain.rs`.

| Command | Prints |
|---|---|
| `axle toolchain status [--target <triple>]` | the two sysroots (unset, absent, complete, or what each lacks), the source that serves a link, then the result of **linking a program** |
| `axle toolchain path` | the directory of the Axle sysroot, one line |

The status report ends with a real link because a source that looks complete is
a prediction. The probe compiles `fn main() : i32 { return 0; }` through the
ordinary build path into a scratch directory and removes it.

## Guards

- `binary::system_libs` unit tests: the sysroot set rule and its per-architecture
  reading, the three sources and their order, the refused override, and both
  directions of the failed-link recognition.
- `test_windows_argv_searches_a_sysroot_after_the_user_directories`
  (`binary/linker/argv.rs`): every library of the list is asked for, and a
  sysroot's directories follow the user's.

## Limits

| Limit | Status |
|---|---|
| Nothing fetches a sysroot: it is produced by another tool and pointed at, or placed in the managed directory by hand | Open: the ledger carries the decision on how `axle toolchain install` obtains it |
| The managed sysroot is not versioned: one tree per user | Accepted until a second toolset version has to coexist |
| A Unix target links through the system C compiler driver and its own library paths | Out of scope here; see [`linker.md`](linker.md) |

## See also

- [`linker.md`](linker.md) — the link line these directories join.
- [`lib-lookup.md`](lib-lookup.md) — the four Axle archives, found by their own search.
