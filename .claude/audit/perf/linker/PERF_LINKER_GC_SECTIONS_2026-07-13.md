# Perf linker — `--gc-sections`: live vs dead code/data

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** `--gc-sections` + `-ffunction-sections`/`-fdata-sections` — which dead item survives collection

> Sprint-12 consolidation, NEW lens (live/dead GC). Read-only. Partly overlaps
> `sprint-11/.../PERF_LINKER_SECTIONS_STRIP` (which noted that object emission was "half wired") but from a
> distinct angle: **what the section GC can and cannot collect**. Target:
> `binary/linker/argv.rs`, `post_link.rs:91-111`, `compiler/pipeline.rs:103-133`,
> `crates/4-runtime/axle_runtime/build.rs`. Real `file:line`; `(to be confirmed)` marked.

---

## Summary

`apply_section_partitioning` (`post_link.rs:104`) manually emits the equivalent of
`-ffunction-sections` (`.text.<name>` per function via `FunctionValue::set_section` +
`labels::ll_text_section`), which the kernel's `build_machine` does not expose, and `-Wl,--gc-sections` is
passed on the ELF side (`binary/linker/argv.rs:123`). The GC
**therefore works for code**: an Axle/stdlib function that is never reached sees its `.text.<name>` section
removed.

But the collection stays **blind to data**: `-fdata-sections` is **deliberately not done** (TLS flag
conflict hazard, `post_link.rs:91-111`) — each dead global (an unreferenced `.rodata` constant of a migrated
stdlib module, an unreferenced table) stays buried in a shared `.data`/`.rodata` that `--gc-sections` cannot
split. The dead code at IR level is already trimmed upstream (`prune_dead_externals` `compiler/pipeline.rs:103`
ungated, `internalize_post_link` `:109` and `globaldce` `:115`, both inside `if stdlib_merged` `:108`), so
`--gc-sections` is a **second safety net**; its main leak is the read-only data unreachable from the native
`.a` files.

Count: **1 S2 · 2 S3 · 1 S4**.

---

## Findings

### [S2] No data section → dead globals not collected by `--gc-sections`
- **Problem**: `apply_section_partitioning` touches **only the functions** (`post_link.rs:91-111`; a
  test asserts the globals stay intact, `post_link.rs:261-307`); the globals remain in the aggregated
  `.rodata`/`.data`/`.bss` sections. `--gc-sections` collects at section granularity: a dead global in a
  `.rodata` shared with live globals **survives entirely**. The stdlib modules migrated to `.axle` and merged
  bring constants (lookup tables, literals) that the user program never reaches.
- **Why**: naming a global `.data.<name>` breaks the link when that global is thread-local (`axle_arena_cursor`
  carries `SHF_TLS`) — the linker merges into `.data` with incompatible flags (`0x403` vs `0x3`) and the link
  fails (`post_link.rs:91-111`). The hazard is real; the non-TLS datum pays the price of the TLS datum.
- **Fix**: partition selectively — `.rodata.<name>` **only** for globals that are `is_constant()` and
  **non-thread-local** (read-only constants never carry `SHF_TLS`), leaving `.data`/`.bss` and all TLS intact.
  The read-only subset is the bulk of the dead stdlib data and is safe. `(to be confirmed: inkwell 0.9 exposes
  `GlobalValue::set_section` + `is_constant` — `set_section` is used at `post_link.rs:104`, so the API exists.)`
- **Ref**: `post_link.rs:91-111`, `binary/linker/argv.rs:123`.

### [S3] Gate misalignment: `--gc-sections` on every ELF, sections on `is_linux` only
- **Problem**: `-Wl,--gc-sections` goes in the non-macOS branch (`elf_flags`, `binary/linker/argv.rs:89,106-131`), so also on
  non-Linux ELF, but the `.text` partitioning is gated `is_linux()` (`compiler/pipeline.rs:131`). On FreeBSD or
  another ELF, the GC receives a single-`.text` object → it can collect only what the native `.a` files (rustc,
  function-sections by default) bring, never the dead user code.
- **Why**: same root cause as the twin ICF finding — two divergent gates for a mechanism that must be atomic
  (the flag and the sections go together).
- **Fix**: widen `apply_section_partitioning` to `is_unix() && !is_macos()`, or restrict the flag to
  `is_linux()`. Function partitioning is ELF-generic and safe.
- **Ref**: `compiler/pipeline.rs:131`, `binary/linker/argv.rs:89,123`.

### [S3] Native Rust runtime/stdlib: depends on the rustc default, not checked in the toolchain
- **Problem**: the dead code of the `.axle` runtime is already trimmed at IR level (merged bitcode → internalize
  → globaldce, `compiler/pipeline.rs:108-128`), but the **native Rust kernels** (`#[axle_native]`,
  refcount/arena/string) are linked as opaque `.a` files. Their collection by `--gc-sections` depends on rustc
  emitting function-sections/data-sections for these crates.
- **Why**: rustc enables function-sections by default on most targets `(to be confirmed for the exact target +
  the staticlib build profile)`; if a `-C` flag ever disabled it, the dead native code would become
  uncollectable without any signal.
- **Fix**: pin `-C function-sections=yes` (and `data-sections`) explicitly in `.cargo/config.toml` or in the
  `RUSTFLAGS` of the `axle_runtime`/`axle_stdlib` builds, so as not to depend on an implicit default.
  Otherwise, document the dependency in the codegen doc. Neither is set today: `.cargo/config.toml` holds only
  the alias and the `x86_64-pc-windows-msvc` rustflags, and the root `Cargo.toml` profiles set only
  `lto` / `codegen-units` / `opt-level`.
- **Ref**: `.cargo/config.toml`, `Cargo.toml` (profiles), `crates/4-runtime/axle_runtime/build.rs` (emits the
  bitcode, not the natives), `crates/4-runtime/axle_runtime/Cargo.toml:8-9` (`crate-type = ["staticlib","rlib"]`).

### [S4] No `--print-gc-sections` diagnostic to audit what is really collected
- **Problem**: no observability option. One cannot, by reading, quantify how many sections `--gc-sections`
  really removes versus how many survive (the S2 data).
- **Why**: the GC is silent; without `-Wl,--print-gc-sections` the measure of its efficacy relies on blind
  binary-size diffs.
- **Fix**: expose an environment sentinel (like `AXLE_DEBUG_INFO`, read by `SymbolRetention::from_environment`,
  `binary/linker/flags.rs:120-128`) that adds `-Wl,--print-gc-sections` for the perf audit, without changing the
  default build. The binary stage also reads `PATH` (`binary/linker.rs:256`), the archive-override and library
  directory variables (`binary/lib_lookup.rs:38,54`) and the system-library locator variables
  (`binary/system_libs/locate.rs:55-67`).
- **Ref**: `binary/linker/flags.rs:120-128` (precedent of an environment sentinel), `build_cache.rs:171-176`.

---

## Synthesis

| Severity | Finding | Expected gain |
|---|---|---|
| S2 | No data section → dead stdlib globals survive | binary size (dead rodata) |
| S3 | `--gc-sections`/sections gate misaligned outside Linux | effective GC on every ELF |
| S3 | Native Rust function-sections not explicitly pinned | robustness (no silent regression) |
| S4 | No `--print-gc-sections` to measure | performance observability |

**Verdict**: code GC works — the `.text` partitioning gives `--gc-sections` the granularity it needs. The
real residual leak is the **dead read-only data**, not collected for lack of data-sections — blocked by a TLS
hazard that a selective `.rodata.<name>` partitioning of non-TLS constant globals would lift without risk.
It is the only finding with a body (S2); the rest is gate alignment and observability.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Dead read-only data is not partitioned (no data-sections; TLS hazard) | Not started | `apply_section_partitioning` in `crates/3-codegen/axle_codegen/src/post_link.rs` | §885 |
| Gate misalignment: `--gc-sections` passed on every non-macOS ELF, sections on Linux only | Not finished | the partitioning gate in `compiler/pipeline.rs` and the flag in `binary/linker/argv.rs` | §884 |
| Native Rust staticlibs rely on the rustc default for function/data sections | Not started | `.cargo/config.toml`, `Cargo.toml` (profiles) | §887 |
| No switch to print what `--gc-sections` collects | Not started | `crates/3-codegen/axle_codegen/src/binary/linker/flags.rs`, `binary/linker.rs` (env sentinel, like `AXLE_DEBUG_INFO`) | §888 |
