# Linker — LLD in process, `ld.lld` through `cc`

**What.** The step that turns the object files into an executable: the Windows image is linked in this process, the Unix one by a C compiler driver that runs `ld.lld`.

**Why.** The two platforms have different entry points, system libraries and startup code, and the linker must match the runtime's expectations on each. A Windows user should not need a separate `lld-link.exe` installed.

**How.** `linker/argv.rs` builds the complete argument list for both platforms, and each platform's path runs that list. `linker/driver.rs` finds what the Unix path drives: the C driver, `ld.lld` and the alias a versioned-only distro needs.

```
 objects (one per unit) + four archives (lib-lookup.md)
      │
      ▼
 linker::link_to_executable ── argv.rs: Vec<OsString>, the same order on both platforms
      │
      ├── Windows ─► CoffLinker, lent by axle_codegen ─► axle_codegen_llvm_kernel::machine::lld_link
      │                 (in-process lld-link, no subprocess)
      │                 └─ refused re-entry / fatal error ─► LldRefusal ─► LinkError
      │
      └── Unix ────► cc | gcc | clang  -fuse-ld=lld  ─► ld.lld  (subprocess, crt1.o from the driver)
      │
      ▼
 executable  ─► deploy_link_dlls copies each [link] lib's <lib>.dll beside it, when one is found
```

`crates/3-codegen/axle_link/src/linker.rs` — turns the object files into an executable. The crate names no back end: it depends on `axle_common` alone, so the linker that runs in the compiler's process is handed in by the caller as a `CoffLinker`.

The one implementation is `crates/3-codegen/axle_codegen/src/binary/in_process_lld.rs`. The linker is selected by **target** (not host), so cross-compiling to Windows links a PE image even from a Linux runner.

The two platforms reach LLD differently, and the asymmetry is the point.

A **Windows** image is linked **in this process**, through `axle_codegen_llvm_kernel::machine::lld_link` (`axle_codegen_llvm_kernel/src/machine/lld.rs`): LLD is a library as well as an executable, and the argv this stage builds is already the complete `lld-link` command line, so a subprocess would add nothing.

Linking it in is what lets a user compile with no `lld-link.exe` on their `PATH` — the linker ships inside the compiler and cannot be a version other than the one it was built against.

A **Unix** link still spawns `cc / gcc / clang`. That driver is not the linker:
it is what supplies `crt1.o`, the dynamic loader and the sysroot search paths,
none of which Axle synthesises. LLD remains the linker underneath, through
`-fuse-ld=lld`. On Linux the dependency is owned by the distribution anyway
(`apt install lld`), so nothing is bought by removing it.

The command line itself is built by `linker/argv.rs`, as a `Vec<OsString>`, for
both platforms and by neither consumer — which is what lets the ordering
invariants be asserted by a test that reads a vector rather than a process.

| | Windows | Unix |
|---|---|---|
| Linker reached | `axle_codegen_llvm_kernel::machine::lld_link` (`lld-link` argv), in-process | `cc`/`gcc`/`clang` driver, `-fuse-ld=lld` (`ld.lld`), subprocess |
| Entry point | CRT's `mainCRTStartup` (no `/ENTRY`) | `_start` from `crt1.o` (`-e main` would skip CRT init) |
| Dead-code drop | `/OPT:REF,ICF` | `-Wl,--gc-sections` (+ `-Wl,--icf=safe -Wl,-O2` on ELF; `-Wl,-dead_strip` on macOS) |
| Debug info | `/DEBUG` (sidecar `.pdb`), gated on `AXLE_DEBUG_INFO` | `-Wl,--strip-debug` instead of `-Wl,--strip-all`, same gate |
| Static/PIE control | no `-no-pie` equivalent; both COFF shapes stay PIC | `-no-pie` only under `Reloc::Static` on ELF; macOS never |
| Reproducibility flag | — | `-Wl,--build-id=none` (ELF only) |
| Re-entrant link | `lld::lldMain` refused once LLD reports its state spent (process-wide flag) | a fresh `cc` subprocess every call — no shared state to spend |
| Subprocess timeout | none — an in-process call cannot be interrupted from its own thread | none — `cmd.output()` blocks until the driver exits |

Both share `LinkInputs { objects, output, symbols, axle_stdlib,
axle_runtime, axle_reactor, axle_tls }` and the same archive tail order (see the Inputs section below).

## Inputs

Both platform paths share `LinkInputs { objects, output, symbols, axle_stdlib, axle_runtime, axle_reactor, axle_tls }`.

The two trailing archives are passed on every link and pulled by none but the programs naming an `axle_reactor_*` or `__axle_tls_*` symbol, and both come **after** `axle_runtime`: each archive is a Rust `staticlib` carrying its own `__rust_alloc` shim, the linker takes the first definition it meets, and only the runtime's routes to the libc allocator the stdlib allocates against.

`objects` is a slice: one user object normally, and one per codegen unit when the program was split ([`codegen-units.md`](codegen-units.md)). The staticlib paths come from [`lib-lookup.md`](lib-lookup.md).

User libraries arrive as `LinkConfig { libs, paths }`, populated from `Compiler::with_link_lib` / `with_lib_path` (which the CLI fills from `--link-lib` / `--lib-path` and the project manifest's `[link]` table); empty by default.

## Windows (`lld-link.exe`, MSVC `link.exe` shape)

Command anatomy, in order:

1. `<obj…> <axle_stdlib.lib> <axle_runtime.lib> <axle_reactor.lib> <axle_tls.lib>` —
   every user object, in unit order, ahead of the four archives. Windows
   archive names carry no `lib` prefix (see [`lib-lookup.md`](lib-lookup.md)).
2. `/out:<exe>` `/SUBSYSTEM:console`. **No `/ENTRY`**, so the
   program is entered through the CRT's own `mainCRTStartup`, which
   initialises the C runtime, calls `main`, and turns its return into the
   exit code. `/ENTRY:main` makes the Axle `main` the program's entry and
   skips both halves of that: `axle profile`'s dump is written from an
   `atexit` hook and buffered `stdout` is flushed on the same path, neither
   of which runs. Axle's `main` takes no arguments and the startup passes
   three — the C convention leaves them to the caller, so they are ignored.
3. `/NODEFAULTLIB:` for `libcmt`, `libucrt` and `libvcruntime` — the static
   CRT, **refused** rather than merely not asked for. The Axle archives are
   compiled `+crt-static` (`.cargo/config.toml` forces it so the compiler's
   heap matches the `/MT` LLVM libraries it links), so each of their objects
   carries its own `/DEFAULTLIB` directive naming that CRT. Two CRTs in one
   image is two heaps, and a block allocated through one and freed through
   the other is a corruption no diagnostic reports. Refusing them by name
   makes the choice above binding and fails the *link* when the two
   disagree.
4. `/OPT:REF,ICF` (drop dead sections + fold identical COFF sections — the
   lld-link analogue of Unix `--gc-sections` + `--icf`).
5. `/DEBUG` — only when the `AXLE_DEBUG_INFO` env var is set (sidecar
   `.pdb` from the COFF public-symbol table; consumed by `axle
   profile` / blondie)
6. Ten system `/DEFAULTLIB:` entries pulled in by Rust std +
   transitive deps: `kernel32`, `ntdll`, `user32`, `ws2_32`,
   `advapi32`, `userenv`, `ucrt`, `msvcrt`, `vcruntime`, `bcrypt`
   (the last for `BCryptGenRandom`, pulled in by `getrandom`). The
   `ucrt`, `msvcrt` and `vcruntime` entries are the dynamic CRT import
   libraries; item 3 refuses their static counterparts by name. The list
   is one table, `WINDOWS_SYSTEM_LIBS` ([`system-libs.md`](system-libs.md)).
7. User `/LIBPATH:<dir>` + `/DEFAULTLIB:<lib>.lib` (a name already
   ending in `.lib` passes verbatim)
8. `/LIBPATH:` for the three directories of a sysroot, when one serves the
   link ([`system-libs.md`](system-libs.md)). After the user's, so a library
   a project ships beside itself is found first.

The Windows image needs no `lld-link.exe` on any host: the link runs
in-process through `axle_codegen_llvm_kernel::machine::lld_link`, so no separate linker binary
is looked up on `PATH`. It still needs the ten libraries of item 6, which no
installer of Axle carries: a link LLD refuses for want of one is reported as a
missing toolchain, not as a linker failure ([`system-libs.md`](system-libs.md)).

## Unix (cc driver → `ld.lld`)

The link is driven through a C compiler (`cc` → `gcc` → `clang`,
first found on PATH) so the driver injects `crt1.o` / `crti.o` /
`crtn.o`, the dynamic linker, and system search paths. Entry point is
`_start` from crt1.o — forcing `-e main` would skip CRT init and
segfault. Command anatomy, in order:

1. `-B<scratch>` — only when the `ld.lld` alias was needed (below)
2. `-fuse-ld=lld` (short name — gcc rejects absolute paths there)
3. macOS (ld64 rejects GNU spellings) gets `-Wl,-dead_strip -Wl,-S`.
   Other Unix (ELF) gets, in order and **before** any `-l` entry:
   - `-no-pie` — **only** for a final executable built under `Reloc::Static`
     (see *Relocation / PIE policy* below); omitted for a PIC/PIE build
   - `-Wl,--build-id=none` — drop the `.note.gnu.build-id` section (whose
     image hash varies run-to-run) for byte-reproducible output, the
     linker-stage complement of the generic target CPU
   - `-Wl,--as-needed` — drop `DT_NEEDED` for unreferenced shared libs;
     order-sensitive, only affects libraries that follow it
   - `-Wl,-z,noexecstack` — non-executable stack (hardening)
   - `-Wl,--exclude-libs,ALL` — keep archive-member symbols out of the
     dynamic symbol table
   - `-Wl,--gc-sections`
   - strip: `-Wl,--strip-all` by default, or `-Wl,--strip-debug` (keeps
     `.symtab` for profilable names) when `AXLE_DEBUG_INFO` is set
   - `-Wl,--icf=safe -Wl,-O2`

The strip choice is a `SymbolRetention` (`crates/3-codegen/axle_link/src/linker/flags.rs`): `Strip` is the
release default, `Keep` is read from `AXLE_DEBUG_INFO` and selects
`--strip-debug` on ELF so the profiler can resolve names. A macOS link passes `-Wl,-S` whatever the choice.

   RELR relative relocations (`-z pack-relative-relocs`) are
   deliberately not emitted — they need a glibc ≥ 2.36 loader on the
   target, below Axle's supported floor.
4. `<obj…> <libaxle_stdlib.a> <libaxle_runtime.a> <libaxle_reactor.a> <libaxle_tls.a>`
   then `-o <exe>`
5. `-lpthread -ldl -lm -lrt -lutil` — referenced directly by Rust std,
   kept explicit
6. User `-L<dir>` + `-l<lib>`

**Platform assumption**: glibc-style runtime. musl folds `rt` / `util`
into libc and may not ship them as separate libs; no per-target crt
selection ships, so musl users need a wrapper.

### Relocation / PIE policy

`Reloc` is a two-variant type of `axle_common::target`, not LLVM's four-variant `RelocMode`,
and the narrowing is what this page rests on: the ELF branch asks only whether
the build is static and treats every other answer as position-independent, so a
third value would mean PIC flags over non-PIC code with nothing between LLVM and
the linker to report it.

`axle_link::linker::argv::unix` receives the effective `Reloc` (threaded
from `Compiler::reloc_mode()` through `link_to_executable`, since a built
`Machine` exposes no reloc getter) and emits `-no-pie` **only** in
the ELF branch when it is `Reloc::Static`. The decision chain:

- **Final ELF/Linux executable** — the driver stamps
  `Compiler::with_final_exe(FinalArtifact::Executable)` (CLI `axle build --emit=binary` /
  project `axle run`; the MCP `binary` build / run), so `reloc_mode()`
  resolves to `Static` and the link adds `-no-pie` (position-dependent,
  smaller/faster relocations, no ASLR).
- **macOS / Windows** — never `-no-pie`: ld64 rejects the GNU spelling
  and COFF has no equivalent; both stay PIC.
- **Relocatable artefacts** — `--emit=object|asm`, the stdlib/runtime
  bitcode blobs, and any object the user links themselves stay PIC, so
  they remain position-independent for whatever final link consumes
  them.
- **`--pie` escape hatch** — forces `Compiler::with_reloc_mode(PIC)`,
  which wins over the final-exe intent, so a hardened-distro user gets a
  PIE binary back (ASLR re-enabled) and no `-no-pie`.

`axle_codegen_llvm_kernel::machine::pin_reloc_flags` (called from
`prepare_user_module`) stamps the `PIC Level` / `PIE Level` module flags
**only** under `Reloc::Pic`, so a static build carries neither —
coherent with the absolute relocations and the `-no-pie` link.

### `ld.lld` naming fallback

`-fuse-ld=lld` makes the driver look for a binary literally named `ld.lld`. Distros often ship only a versioned `ld.lld-NN`; `LD_LLD_CANDIDATES` probes `ld.lld`, then `ld.lld-25` down to `ld.lld-14` (LLD is version-independent at the ELF link level).

When only a versioned binary exists, an unversioned `ld.lld` symlink is dropped into the scratch dir and `-B<scratch>` is passed so the driver finds it first.

## After the link

On success, the CLI runs `deploy_link_dlls`
(`crates/6-tools/axle_cli/src/pipeline/emit.rs`): for each `LinkConfig` lib, the
first `<lib>.dll` found in the `--lib-path` dirs is copied next to the
output executable (skipped when source and destination canonicalise to
the same file; a failed copy warns without failing the build). A
missing DLL is fine — static and system libs have none.

## Timeout

The Unix path spawns, and has no subprocess timeout (`cmd.output()` blocks until
the driver exits). lld hangs are vanishingly rare; adding a watchdog needs a
`wait-timeout` dep or a thread+pipe pattern. See Limits / Uncabled.

The Windows path has no timeout to give: an in-process call cannot be
interrupted from the thread that made it.

## Re-entrance, on the in-process path

`lld::lldMain` reports whether it can be called again, and one compiler process links more than once — a workspace with several binaries, and the MCP server, which compiles in a loop.

When LLD says its state is spent, the LLVM kernel's door raises a process-wide flag and every later link is refused with a diagnostic naming the remedy (run the command again) rather than run on state LLD has disowned.

The direction is deliberate: a refused build is recoverable, an image
linked from corrupt state is not, and nothing about it looks wrong.

## A fatal linker error

LLD has two kinds of failure. An ordinary error (an undefined symbol, an unknown
option) is counted, reported, and the driver returns its code. A **fatal** one
(a malformed archive, an output it cannot open) leaves the driver at once,
through LLVM's `Process::Exit`.

Inside `lldMain` that exit is turned into a
return only when a crash-recovery context is current, and LLVM's contexts are
inert until `CrashRecoveryContext::Enable()` has been called for the process:
the `lld` executable does it in its `main`, a host linking the library must do
it itself.

`lld_shim.cpp` holds the switch on for the span of the call and off
again afterwards, so the compiler's own faults keep their default handling.

Without it the compiler ends with LLD's exit code and prints nothing: the report was written to the stream the shim owns, and the process is gone before the caller reads it. With it the fatal error is `LldError::Unusable`, carrying LLD's text, and the process-wide flag is raised as for any spent state.

The guard is `axle_codegen_llvm_kernel/tests/lld_fatal_error.rs`, a test binary of its own because the link it runs spends the linker for its process.

## See also

- [`object-emit.md`](object-emit.md) — produces the object file we link
- [`lib-lookup.md`](lib-lookup.md) — Axle lib resolution
- [`target.md`](target.md) — the target dictates which linker

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A timeout on the Unix link subprocess | not built; `cmd.output()` blocks until the driver exits | a `wait-timeout` dependency or a thread-and-pipe wait in `crates/3-codegen/axle_link/src/linker/` around the driver spawn |
| A timeout on the in-process Windows link | not possible: an in-process call cannot be interrupted from its own thread | none without moving the link out of process |
