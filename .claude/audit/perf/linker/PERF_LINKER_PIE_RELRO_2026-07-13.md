# Perf linker — PIE / RELRO / `-z now`

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** PIE / RELRO / eager-lazy linking — the performance cost of GOT/PLT indirections
versus hardening

> Lens: **the cycle cost of indirections in a hot loop**. Read-only.
> Targets: `crates/3-codegen/axle_codegen_kernel/src/target.rs:94` (`DEFAULT_RELOC`),
> `:396-405` (`pin_reloc_flags`), `crates/3-codegen/axle_codegen/src/compiler/mod.rs:371-379`
> (`reloc_mode`), `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs:106-131` (`elf_flags`).
> Real `file:line`; `(to be confirmed)` = depends on the distribution's driver default.

---

## Summary

The *kernel* default is **PIC** (`axle_codegen_kernel/src/target.rs:94 :
`DEFAULT_RELOC = Reloc::Pic``), but a **final ELF executable under Linux** switches to
`Reloc::Static` (`Compiler::reloc_mode`, `compiler/mod.rs:371-379`, on
`FinalArtifact::Executable` and `is_linux()`) and receives `LINKER_NO_PIE` (`-no-pie`,
`binary/linker/flags.rs:90`, pushed at `binary/linker/argv.rs:111`). The CLI flag `--pie`
(`cli_args.rs:209`, `:260`; forced to PIC at `pipeline/mod.rs:266`) sets a `reloc_override` that brings the build back to `PIC` and
removes the `-no-pie`. Any **non-final** artefact (objects, bitcode blobs) and any macOS/Windows
target stay `PIC`. `Compiler` stamps the PIC/PIE module flags through `pin_reloc_flags`
(`axle_codegen_kernel/src/target.rs:396`, called from `compiler/pipeline.rs:89`) — **only for PIC**,
a `Static` build being position-dependent and skipping this stamp (`target.rs:397-399`).

The residual cost is therefore no longer the PIE but the **dynamic link**: libm / libc /
pthread are dynamic (`binary/linker/argv.rs:95-98`), so external calls still go through GOT/PLT,
with **lazy binding** (no `-z now` passed → driver default = partial RELRO + lazy PLT). In a hot
loop calling `sin`/`cos`/`pow`, each first call traverses the PLT stub + the resolver; afterwards
a permanent GOT indirection. `-z now` + full RELRO resolves at start-up (no lazy check per call);
`-fno-plt` replaces the stub by a direct indirect GOT call.

Count: **2 S3 · 1 S4**.

---

## Findings

### [S3] Lazy binding by default — no `-z now` / `-fno-plt` for hot calls
- **Problem**: the Unix invocation (`binary/linker/argv.rs:106-131`) passes **neither**
  `-Wl,-z,now` **nor** `-fno-plt` — the only `-z` emitted is
  `-Wl,-z,noexecstack` (`argv.rs:120`). The driver default is lazy binding: the first call to
  each dynamic symbol (libm `pow`, `exp`, …) traverses the PLT stub → `_dl_runtime_resolve` →
  rewrites the GOT slot. In a loop, only the first iteration pays, but the PLT stub remains an
  extra indirect jump compared with `-fno-plt` (direct `call *GOT`).
- **Why**: lazy binding optimises the start-up of a program that touches few symbols; for a
  compute binary that hammers libm, eager binding (`-z now`) + full RELRO removes the lazy check
  and hardens the GOT as read-only. `-fno-plt` removes the PLT round-trip independently.
- **Fix**: in an opt-in performance mode, add `-Wl,-z,relro,-z,now` + `-fno-plt`. Measure on a
  libm-heavy load (`axle bench`); the gain is nil on pure computation without external calls, and
  non-nil as soon as there are transcendental functions in a loop.
- **Ref**: `binary/linker/argv.rs:68-69, 95-98` (the dynamic `-lpthread -ldl -lm -lrt -lutil`).

### [S3] RELRO left to the driver default — non-deterministic across distributions
- **Problem**: no explicit RELRO directive. The level (full / partial / none) depends on the
  default of the local `cc` `(to be confirmed for the distribution)`. Two build machines may produce GOTs
  with different hardening → perf/security reproducibility is unclear.
- **Why**: partial RELRO (Debian/Ubuntu default) leaves `.got.plt` writable for lazy binding; full
  RELRO (`-z now,relro`) seals it. The choice has a performance cost (eager) and a security effect,
  and it should not be implicit.
- **Fix**: make RELRO explicit and consistent with the mode (PIE → partial `-z relro` by default;
  performance mode → `-z now,relro`). The default mode is `Static`/-no-pie, but libc stays dynamic
  so the GOT remains. Document in `.claude/docs/codegen/binary/linker.md`.
- **Ref**: `binary/linker/argv.rs:106-131`, `.claude/docs/codegen/binary/linker.md`.

### [S4] `pin_reloc_flags` stamps PIC only — consistent, to preserve
- **Problem/observation**: `pin_reloc_flags` (`target.rs:396`) sets the module flags `PIC Level` /
  `PIE Level` **only** for `Reloc::Pic`, and skips `Static` (`target.rs:397-399`). This is
  **correct**: stamping a PIE level on an object with absolute relocations would make the linker
  fail.
- **Why**: consistency between the module flags and the `RelocMode` of the emitting
  `TargetMachine` is required; the code already guarantees it.
- **Fix**: **none** — a strong point. This guard is what makes the `Static` default of the final
  executable safe. To be preserved as it is.
- **Ref**: `axle_codegen_kernel/src/target.rs:384-405`, `compiler/mod.rs:371-379`.

---

## Synthesis

| Severity | Finding | Expected gain |
|---|---|---|
| S3 | Lazy binding, no `-z now`/`-fno-plt` | hot libm calls more direct |
| S3 | RELRO implicit (distribution default) | perf/security reproducibility |
| S4 | `pin_reloc_flags` PIC-only, consistent | — (preserve) |

**Verdict**: the major lever is taken — a final ELF executable under Linux is **non-PIE** by
default (`Reloc::Static` → `-no-pie`), with `--pie` as the opt-in return to PIE for hardened
distributions, and `pin_reloc_flags` guarantees that the module flags follow the `RelocMode`. What
remains is the **dynamic binding**: libc/libm remain `.so` files, so GOT/PLT and lazy binding persist
for external calls. An opt-in performance mode (`-z now` + `-fno-plt`) is the remaining net gain, to
be measured on a libm-heavy load. Do not change the `pin_reloc_flags` guard.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Eager binding (`-z now`) and `-fno-plt` as an opt-in for hot external calls (no `-z now` is emitted today) | Not started | the link argv of `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs` | §883 |
| An explicit RELRO level instead of the distribution default | Not started | the same link argv; documented in `.claude/docs/codegen/binary/linker.md` | §883 |
