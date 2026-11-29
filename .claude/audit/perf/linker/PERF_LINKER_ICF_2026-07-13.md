# Perf linker — Identical Code Folding (ICF)

**Date:** 2026-07-13
**Lens:** ICF (`--icf=safe/all`) — folding of function bodies that are identical at the binary level

> Last review: 2026-11-29

> Sprint-12 consolidation, NEW lens: the folding of identical code by the linker. Read-only, no
> edit. Target: the lld invocation, the partitioning into sections and the source of duplication
> (generic monomorphisation). Real `file:line`; `(to be confirmed)` marks everything that depends on
> the host toolchain. Does not duplicate `sprint-11/.../PERF_LINKER_LLD_FLAGS` nor `SECTIONS_STRIP`.
> Target: `binary/linker/argv.rs` (`unix`, `windows`), `binary/linker/flags.rs`, `post_link.rs:110-130`,
> `compiler/pipeline.rs:131`.

---

## Summary

ICF **is wired and effective** on the target that matters: Linux/ELF receives
`-Wl,--icf=safe` + `-Wl,-O2` (`binary/linker/argv.rs:50-51`, consts `binary/linker/flags.rs:99,101`),
and `post_link::apply_section_partitioning` places each function defined in its own section
`.text.<name>` (`post_link.rs:104`, called from `compiler/pipeline.rs:131-132`) — the section
granularity that ICF requires. Axle monomorphises its generics (comment `binary/linker/flags.rs:95-98`):
the same `HashMap<K,V>` instantiated for several concrete types leaves binary-identical bodies that
no IR pass sees together (they live in the already-compiled stdlib/runtime `.a`). ICF is therefore
**the right tool in the right place**. The choice `safe` (not `all`) is correct: closures take the
address of functions through adaptors (`expr/fn_value.rs:52-54,83`), so the identity of the function
pointer must be preserved. Windows receives its equivalent `/OPT:REF,ICF` (`binary/linker/argv.rs:44`, const
`binary/linker/flags.rs:61`, test `binary/linker/argv.rs:444`).

The leaks are at the **edges**: (a) a misalignment of the `is_linux` gate (sections) against the
`else`/`!is_macos` one (flag `--icf`) → on a non-Linux ELF (FreeBSD) the flag goes without the
sections; (b) macOS receives no equivalent of code folding.

Count: **2 S3 · 1 S4** (one of them a strong point to preserve).

---

## Findings

### [S3] ICF passed on non-Linux ELF, but sections not partitioned — near-zero folding
- **Problem**: the flag `--icf=safe` is emitted in the `else` branch (everything that is not macOS,
  `binary/linker/argv.rs:85-89`), so **also for FreeBSD / other ELF**. But the `.text.<name>` partitioning is
  gated `if self.effective_target().is_linux()` (`compiler/pipeline.rs:131`). On a non-Linux ELF, ICF
  receives an object where all Axle functions live in a single merged `.text` section → lld can fold
  only what the stdlib/runtime `.a` already bring in sections (rustc emits them); the monomorphised
  user code stays unfolded.
- **Why**: ICF operates at **section** granularity. Without one section per function in the user
  object, two identical bodies remain buried in the same section and are never candidates for folding.
- **Fix**: align the two gates. Either widen `apply_section_partitioning` to every ELF
  (`is_unix() && !is_macos()`), or restrict `--icf`/`--gc-sections` to `is_linux()`. Partitioning is
  safe on every ELF (it touches only functions, never the TLS globals — cf. `post_link.rs:96-98`), so
  widening it is the clean fix.
- **Ref**: `compiler/pipeline.rs:131`, `binary/linker/argv.rs:85-89`, `post_link.rs:104`.

### [S3] macOS has no code-folding equivalent
- **Problem**: the macOS branch emits only `-Wl,-dead_strip` + `-Wl,-S` (`binary/linker/argv.rs:85-88`, consts
  `binary/linker/flags.rs:106,108`). ld64 folds literals/cstrings but **not identical code** by default `(to be confirmed)`.
  Duplicated generic instances survive in the Mach-O.
- **Why**: `-dead_strip` removes the dead (it overlaps `--gc-sections`), not the duplicated live code.
  ld64 does not expose a code-level ICF equivalent to lld; it is a tool limit, not a trivial omission.
- **Fix**: no direct fix on the ld64 side. The real lever is **upstream** — an IR `mergefunc` pass on
  the merged module (the comments `binary/linker/argv.rs:128` and `binary/linker/flags.rs:95-98` mention it as a complementary
  "pass-level `mergefunc`"; `config.rs` forces it from `-O2`, cf. the `mergefunc` test of the same file).
  macOS therefore benefits from folding at IR level from `-O2`, and the gap with Linux narrows without
  depending on the linker; it remains for everything that comes from the already-compiled `.a`, which no
  IR pass sees.
- **Ref**: `binary/linker/argv.rs:85-88`, comments `binary/linker/argv.rs:128`, `binary/linker/flags.rs:95-98`.

### [S4] `--icf=safe` correct, but no sema proof opens the way to `--icf=all`
- **Problem**: `safe` folds only the functions that lld **proves** are never address-compared; `all`
  folds more but breaks the identity of pointers. Axle chooses `safe` out of caution (comment
  `binary/linker/flags.rs:95-98`). Yet Axle internalises everything (`post_link.rs:31`) and could, in
  principle, know in sema whether a program compares function pointers.
- **Why**: closures materialise adaptors whose address is taken (`expr/fn_value.rs:52-54,83`,
  `concurrency/thunk.rs:65`), so `all` is globally **incorrect** today — the choice `safe` is the right
  default. Moving to `all` would require a sema fact "this program compares no function pointer" stamped
  on the HIR (contract CONV-001), which does not exist and probably is not worth its cost.
- **Fix**: **keep `safe`**. Document that `all` is blocked by the semantics of closures, not by oversight.
  A strong point to preserve.
- **Ref**: `binary/linker/argv.rs:50`, `expr/fn_value.rs:52-54,83`, `concurrency/thunk.rs:65`.

---

## Synthesis

| Severity | Finding | Expected gain |
|---|---|---|
| S3 | ICF flag without sections on non-Linux ELF | folding effective outside Linux (size) |
| S3 | macOS without code folding at link (lever = IR `mergefunc`, active from `-O2`) | size parity across OSes |
| S4 | `safe` locked by closures — keep | — (preserve) |

**Verdict**: ICF is correctly wired and effective **on Linux/ELF and on Windows** (`/OPT:REF,ICF`),
with the right conservative choice (`safe`) dictated by the identity of closures. The two remaining
gaps are **portability edges** (non-Linux ELF, macOS), not a defect of the core. Priority: align the
two gates `is_linux` (sections) / `!is_macos` (flag) — a one-liner that unlocks ICF on every ELF
without risk. Do not touch `safe`.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Gate mismatch: `--icf=safe` is passed on every non-macOS ELF, but section partitioning runs on Linux only (`compiler/pipeline.rs:131`) | Not finished | the partitioning gate in `compiler/pipeline.rs` and the flag in `binary/linker/argv.rs` | §884 |
