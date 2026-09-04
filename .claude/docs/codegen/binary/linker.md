# Linker — `lld-link` / `ld.lld` subprocess

`crates/3-codegen/axle_codegen/src/binary/linker.rs` — invokes the linker as a
subprocess to turn the object files into an executable. The linker is
selected by **target** (not host), so cross-compiling to Windows uses
`lld-link.exe` even from a Linux runner.

## Inputs

Both platform paths share `LinkInputs { objects, output, axle_stdlib,
axle_runtime, axle_reactor, axle_tls }`. The two trailing archives are passed on
every link and pulled by none but the programs naming an `axle_reactor_*` or
`__axle_tls_*` symbol, and both come **after** `axle_runtime`: each archive is a
Rust `staticlib` carrying its own `__rust_alloc` shim, the linker takes the
first definition it meets, and only the runtime's routes to the libc allocator
the stdlib allocates against. `objects` is a slice: one user object normally, and
one per codegen unit when the program was split
([`codegen-units.md`](codegen-units.md)). The staticlib paths come from
[`lib-lookup.md`](lib-lookup.md). User libraries arrive as `LinkConfig
{ libs, paths }`, populated from `Compiler::with_link_lib` /
`with_lib_path` (which the CLI fills from `--link-lib` / `--lib-path`
and the project manifest's `[link]` table); empty by default.

## Windows (`lld-link.exe`, MSVC `link.exe` shape)

Command anatomy, in order:

1. `<obj…> <libaxle_stdlib.lib> <libaxle_runtime.lib>` — every user object, in
   unit order, ahead of the archives
2. `/out:<exe>` `/SUBSYSTEM:console` `/OPT:REF,ICF`
   (drop dead sections + fold identical COFF sections — the lld-link
   analogue of Unix `--gc-sections` + `--icf`). **No `/ENTRY`**, so the
   program is entered through the CRT's own `mainCRTStartup`, which
   initialises the C runtime, calls `main`, and turns its return into the
   exit code. `/ENTRY:main` makes the Axle `main` the program's entry and
   skips both halves of that: `axle profile`'s dump is written from an
   `atexit` hook and buffered `stdout` is flushed on the same path, neither
   of which runs. Axle's `main` takes no arguments and the startup passes
   three — the C convention leaves them to the caller, so they are ignored.
3. `/DEBUG` — only when the `AXLE_DEBUG_INFO` env var is set (sidecar
   `.pdb` from the COFF public-symbol table; consumed by `axle
   profile` / blondie)
4. Ten system `/DEFAULTLIB:` entries pulled in by Rust std +
   transitive deps: `kernel32`, `ntdll`, `user32`, `ws2_32`,
   `advapi32`, `userenv`, `ucrt`, `msvcrt`, `vcruntime`, `bcrypt`
   (the last for `BCryptGenRandom`, pulled in by `getrandom`)
5. `/NODEFAULTLIB:` for `libcmt`, `libucrt` and `libvcruntime` — the static
   CRT, **refused** rather than merely not asked for. The Axle archives are
   compiled `+crt-static` (`.cargo/config.toml` forces it so the compiler's
   heap matches the `/MT` LLVM libraries it links), so each of their objects
   carries its own `/DEFAULTLIB` directive naming that CRT. Two CRTs in one
   image is two heaps, and a block allocated through one and freed through
   the other is a corruption no diagnostic reports. Refusing them by name
   makes the choice above binding and fails the *link* when the two
   disagree.
6. User `/LIBPATH:<dir>` + `/DEFAULTLIB:<lib>.lib` (a name already
   ending in `.lib` passes verbatim)

On a Linux host, `lld-link.exe` is usually absent (distro `lld`
packages ship the ELF flavour only); the error message points at
installing clang's bundle or wrapping with
`clang -target x86_64-pc-windows-msvc -fuse-ld=lld-link`.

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
   - `-no-pie` — **only** for a final executable built under
     `RelocMode::Static` (see *Relocation / PIE policy* below); omitted
     for a PIC/PIE build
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

   RELR relative relocations (`-z pack-relative-relocs`) are
   deliberately not emitted — they need a glibc ≥ 2.36 loader on the
   target, below Axle's supported floor.
4. `<obj> <libaxle_stdlib.a> <libaxle_runtime.a>` then `-o <exe>`
5. `-lpthread -ldl -lm -lrt -lutil` — referenced directly by Rust std,
   kept explicit
6. User `-L<dir>` + `-l<lib>`

**Platform assumption**: glibc-style runtime. musl folds `rt` / `util`
into libc and may not ship them as separate libs; no per-target crt
selection ships, so musl users need a wrapper.

### Relocation / PIE policy

`configure_unix_linker` receives the effective `RelocMode` (threaded
from `Compiler::reloc_mode()` through `link_to_executable`, since a built
`TargetMachine` exposes no reloc getter) and emits `-no-pie` **only** in
the ELF branch when it is `RelocMode::Static`. The decision chain:

- **Final ELF/Linux executable** — the driver stamps
  `Compiler::with_final_exe(true)` (CLI `axle build --emit=binary` /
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

`lib::pin_reloc_flags` stamps the `PIC Level` / `PIE Level` module flags
**only** under `RelocMode::PIC`, so a static build carries neither —
coherent with the absolute relocations and the `-no-pie` link.

### `ld.lld` naming fallback

`-fuse-ld=lld` makes the driver look for a binary literally named
`ld.lld`. Distros often ship only a versioned `ld.lld-NN`;
`LD_LLD_CANDIDATES` probes `ld.lld`, then `ld.lld-25` down to
`ld.lld-14` (LLD is version-independent at the ELF link level). When
only a versioned binary exists, an unversioned `ld.lld` symlink is
dropped into the scratch dir and `-B<scratch>` is passed so the driver
finds it first.

## After the link

On success, the CLI runs `deploy_link_dlls`
(`crates/6-tools/axle_cli/src/pipeline/emit.rs`): for each `LinkConfig` lib, the
first `<lib>.dll` found in the `--lib-path` dirs is copied next to the
output executable (skipped when source and destination canonicalise to
the same file; a failed copy warns without failing the build). A
missing DLL is fine — static and system libs have none.

## Timeout

No subprocess timeout (`cmd.output()` blocks until the linker exits).
lld hangs are vanishingly rare; adding a watchdog needs a
`wait-timeout` dep or a thread+pipe pattern. Tracked in
[`../../../roadmap/README.md`](../../../roadmap/README.md).

## See also

- [`object-emit.md`](object-emit.md) — produces the object file we link
- [`lib-lookup.md`](lib-lookup.md) — Axle lib resolution
- [`target-spec.md`](target-spec.md) — TargetSpec dictates which linker
