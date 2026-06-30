# Codegen — Optimization Metadata, Binary Emission & SSOT Audit

**Date:** 2026-06-29

**Scope:** consolidation audit (NO features, NO edits) of:
- `crates/axle_codegen/src/hir_codegen/optimization/` — `attrs/{runtime_attrs, fn_attrs, inline_hint, param_attrs/{annotated,nullness}}`, `metadata/{tbaa, range_md, nonnull_md, noundef_md, align_md, branch_weights, invariant_md, distinct_md, mod}`, `intrinsics/{assume, lifetime, memcpy_inline, fast_math, mod}`, `mod.rs`
- `crates/axle_codegen/src/binary/{linker, object, lib_lookup}.rs`
- `crates/axle_codegen/src/compiler/{pipeline, emit, mod}.rs`
- `crates/axle_codegen/src/{target, post_link, bitcode_link}.rs`
- `crates/axle_codegen/src/labels.rs` (label SSOT)
- `crates/axle_codegen/src/error/msg/{mod, linker, invariants, …}.rs` (message SSOT)

Reference docs read: `.claude/docs/codegen/optimization/metadata.md`, `.claude/rules/CONVENTIONS.md`.

---

## Résumé

| Severity | Count |
|---|---|
| **S1 — UB / miscompile / memory** | **0** |
| **S2 — logic / architecture** | **0** |
| **S3 — convention / debt / oversized / SSOT** | **6** |
| **S4 — naming / idiom / doc-drift / micro-dup** | **7** |

**Verdict: APPROVED.** This is the strongest-written area audited so far. Every
UB-introducing metadata vector (`!range`, `!nonnull`, `!noundef`, `!align`,
`!invariant.load`, `@llvm.assume`, `@llvm.lifetime.*`, `@llvm.memcpy.inline`,
`distinct !{}`) is correctly guarded against the exact failure mode that would
corrupt code under `-O`. No crash/panic/unwrap/dummy-span in production. The
findings below are SSOT-coherence and debt items, not correctness defects.

---

## Findings

### Correctness — the UB surface is SOUND (verified, no defect)

This section documents *why* each metadata/intrinsic emitter is safe, because
the audit's central question was "is any emitted attribute UB-introducing?".
The answer is no, and each guard is load-bearing:

- **`range_md.rs`** — the degenerate-range miscompile (an exclusive endpoint
  that wraps to `0` in the load's `iN` width, which LLVM reads as poison →
  folds the `match` to `unreachable`) is guarded **twice**: `attach_int_range`
  (lines 60-65) and `attach_tag_range` (lines 186-191) both skip when
  `hi_exclusive > 2^bit_width`. The `NonZeroU32` guard (line 51) handles
  zero-width. Char's surrogate-gap superset is correctly the tightest single
  contiguous range (`0x110000`). **Sound.**
- **`noundef_md.rs`** — correctly scalar-only; the doc (lines 1-8) and the
  caller-gate (`is_scalar_load`) keep `!noundef` off aggregates that carry
  genuinely-`undef` padding. **Sound.**
- **`nonnull_md.rs` / `param_attrs/nullness.rs`** — read the sema stamp
  (`LoadAbiAttrs.nonnull` / `abi_attrs.nonnull`), never re-derive (CONV-001);
  `nonnull` is pointer-gated, `noundef` param-side documents the init-at-decl
  invariant it relies on. **Sound.**
- **`align_md.rs`** — power-of-two + non-zero guard (line 29) before the node;
  a bad alignment would make LLVM reject the module. **Sound.**
- **`assume.rs`** — `assume(true)` skipped (lines 59-61); only emits real
  dynamic facts. Never emits `assume(false)` (the classic UB vector). **Sound.**
- **`lifetime.rs`** — only marks non-escaping allocas (sema escape analysis
  upstream, documented lines 19-27); uses the `-1` whole-allocation sentinel
  correctly (avoids the `ptrtoint(GEP)` immarg rejection). **Sound.**
- **`memcpy_inline.rs`** — `align` attr only for `align > 1`; non-overlap is a
  documented caller contract (memcpy, not memmove). **Sound.**
- **`distinct_md.rs`** — the only `unsafe` in `optimization/`; the slot-0 guard
  (lines 60-62) makes the documented precondition mechanically sound, and the
  SAFETY note correctly justifies the in-place operand write on an
  unpublished node. **Sound.**
- **`runtime_attrs.rs`** — the alloc-family / allocsize / nofree / noalias
  catalogue is internally consistent and test-locked (free omits `nofree`,
  `refcount_decrement` omits `nofree` because it sits on the free chain,
  blocking lock omits `willreturn`, exception pollers are `readonly`). The
  `readonly` CSE concern is non-issue: throw paths are not `readonly`, so LLVM
  won't CSE `axle_has_exception` across a potential write. **Sound.**

No S1/S2 raised.

---

### [S3-001] Intrinsic-name SSOT is split — half in `labels.rs`, half in local `const`s
**Files:** `intrinsics/assume.rs:27` (`INTR_ASSUME = "llvm.assume"`),
`intrinsics/lifetime.rs:43-44` (`INTR_LIFETIME_START/END`),
`intrinsics/memcpy_inline.rs:25` (`INTR_MEMCPY_INLINE`), vs.
`labels.rs:48-49` (`LL_UMUL_OVF_I64`, `LL_UADD_OVF_I64`) and
`labels.rs:454-588` (the `ll_*_intrinsic(…)` factory family: fma, cttz, ctlz,
ctpop, abs, bitreverse, bswap, fshl/fshr, float-unary, fptosi.sat, the
vector.reduce.* set).

The codebase has **two homes** for LLVM intrinsic symbol names: `labels.rs`
(where `llvm.umul.with.overflow.*` and every vector/bit intrinsic live) and
per-module private `const`s (where `llvm.assume`, `llvm.lifetime.*`,
`llvm.memcpy.inline.*` live). CONV-006 ("every label / global / intrinsic name
handed to inkwell goes through `labels.rs`") is the rule; the intrinsic-emitter
modules are the exception. The check-watchdog (`check_no_inline_ll_label.sh`)
doesn't fire because these are named `const`s, not inline `format!`, but the
*SSOT coherence* the audit asks about is genuinely broken: a reader looking for
"all LLVM intrinsics codegen declares" must look in two places.
**FIX:** move `INTR_ASSUME` / `INTR_LIFETIME_*` / `INTR_MEMCPY_INLINE` into
`labels.rs` (or a dedicated `labels::intrinsics` sub-module that also hosts the
existing `ll_*_intrinsic` factories), so one file answers "what intrinsics
exist".

### [S3-002] `memcpy_inline.rs` hardcodes the `"align"` attribute name instead of `attr::names`
**File:** `intrinsics/memcpy_inline.rs:68` —
`Attribute::get_named_enum_kind_id("align")`.

Every other attribute name in scope flows through the `attr::names` SSOT
(`FN_NOUNWIND`, `PARAM_NONNULL`, `RET_NOALIAS`, `ALLOCKIND_*`, … used in
`runtime_attrs.rs` and `param_attrs/*`). This single site spells `"align"`
inline. The metadata-kind sibling already has a const (`llvm_md::KIND_ALIGN`),
so the param-attribute name is the lone hand-typed literal in the attribute
surface.
**FIX:** add `attr::names::PARAM_ALIGN` (or reuse the existing attr-names
table) and reference it here, matching the rest of the attribute emission.

### [S3-003] `fast_math.rs` — inkwell `FastMathFlags` bit-layout assumption is load-bearing and unverified
**File:** `intrinsics/fast_math.rs:30-44, 71-73, 86`.

The `FMF_*` constants are hand-mirrored from LLVM's `FMF.h` and fed to
`inkwell::values::FastMathFlags::from_bits_truncate(flags)` on the assumption
that inkwell's newtype is `#[repr(transparent)] u32` with **the same bit
order**. If inkwell ever reorders or remaps those bits, `from_bits_truncate`
would silently set the wrong flags (e.g. `nnan` where `contract` was intended)
— a wrong-but-not-UB miscompile relative to user intent, only on `@fast_math`
scopes. There is no test asserting the inkwell↔LLVM bit correspondence; the
unit tests only check the local `flags_for` table. **(à confirmer:** that
inkwell 0.9's `FastMathFlags` bit positions equal `FMF.h`.**)**
**FIX:** add one IR-level test (`@fast_math` fn → emit → grep the printed
`fadd fast`/`fadd contract` flags) that pins the inkwell mapping, so an inkwell
bump that reorders bits fails loudly.

### [S3-004] `labels.rs` (792 lines) — split by label family
**File:** `labels.rs` (792 lines).

`labels.rs` is on the CONV-017 organic allowlist (it is a flat data table, no
cohesion split), so this is **not a hard cap violation**. But the audit
explicitly asks to assess a split: the file mixes ~15 distinct families
(allocation/arena, array-size guards, div/rem guards, control-flow, match,
trait-dispatch, aggregates, range, refcount, concurrency/spawn, RTTI, SIMD,
arithmetic, casts, …) plus ~25 factory `fn`s. A family split
(`labels/{alloc, loops, ops, concurrency, aggregates, …}.rs` re-exported from
`labels/mod.rs`) would let a reader land on the relevant family directly and
keep each file reviewable.
**FIX (optional, debt):** split by the same language-construct taxonomy the
`hir_codegen/` folders already use (CONV-018), or leave allowlisted with a
one-line justification (current state).

### [S3-005] `target.rs` module doc claims "pure — no I/O" but `host()` calls `eprintln!`
**File:** `target.rs:3` ("This module is pure — no I/O, no side effects …") vs
`target.rs:66-69` (`eprintln!` warning on unrecognised host arch).

The contradiction is minor (codegen is L3, I/O is allowed), but the module
banner is now false, and a `//!` invariant that lies is exactly what CONV-030
warns against. Either the doc should drop the "no I/O" claim or the warning
should be surfaced as data to the caller rather than written to stderr from a
"pure" target-spec module.
**FIX:** reword the `//!` to "side-effect free except a host-detection warning",
or route the warning through the diagnostics channel.

### [S3-006] `error/msg/invariants.rs` (458 lines) is at/over the CONV-017 production cap
**File:** `error/msg/invariants.rs` — 458 lines.

The file is pure `pub fn` / `pub const` message factories with **no inline
`#[cfg(test)] mod tests`** (verified through line 457), so all ~458 lines are
*production* — over the 450-line CONV-017 cap. CI is green on HEAD, so the path
is almost certainly on the `check_file_lengths.sh` organic allowlist (message
tables are exactly the "data table with no natural cohesion split" CONV-017
sanctions). It nonetheless keeps growing one factory at a time and has crossed
the raw threshold. **(à confirmer:** whether the path is in the watchdog's
allowlist; if not, this is a hard CONV-017 violation, not debt.**)**
**FIX:** confirm the allowlist entry carries a one-line justification, or split
`invariants.rs` along the two flavours its own doc names — "Invariants"
(sema↔codegen contract breaks) vs "Unsupported"/"gate" features — which is a
genuine cohesion boundary, not an arbitrary cut.

---

### S4 — naming / idiom / doc-drift / micro-duplication

- **[S4-001]** `labels.rs:32` — `LL_ARENA_BASE_ASSUME: &str = ""` is a second
  empty-string const duplicating `LL_NOOP` (`labels.rs:40`). Two named consts
  with identical empty values; the arena site should reuse `LL_NOOP`.
- **[S4-002]** `error/msg/mod.rs:11` — doc says "Grouped by topic across
  **seven** sub-files" but the module declares **eight** (`builtin`, `cast`,
  `exception`, `gate_violations`, `invariants`, `layout`, `linker`, `runtime`).
  Doc drift (CONV-035/036).
- **[S4-003]** `binary/linker.rs:147-150` (`ld_lld_not_found` message) couples
  the prose "down to ld.lld-14" to the `LD_LLD_CANDIDATES` array
  (`linker.rs:66-80`). Adding `ld.lld-26` to the array without editing the
  message produces a stale diagnostic — a soft SSOT drift between a list and
  the string that describes it.
- **[S4-004]** `error/msg/invariants.rs:18,25` —
  `index_lvalue_non_indexable` / `index_receiver_not_indexable` render an
  `impl Debug` (an LLVM type) via `format!("{:?}", other)`. CONV-009 bans
  `{:?}` on a *type* in a diagnostic; the watchdog doesn't catch it (the
  binding is `other`, not `*_ty`), and these are internal-invariant errors not
  shown on the normal path, so it is low-severity — but it is the same smell.
  **(à confirmer:** whether `other` is ever a user-visible HIR type.**)**
- **[S4-005]** `intrinsics/lifetime.rs:56-78` — `intr_start` and `intr_end` are
  byte-for-byte identical except the symbol name (same `void(i64, ptr)`
  signature). Could share one `declare_lifetime_intrinsic(name)` helper.
- **[S4-006]** `binary/object.rs:88-100` (`module_to_binary_with_cpu`) and
  `:114-125` (`module_to_binary_with_machine`) repeat the
  scratch-dir + obj-file-extension + `link_to_executable` boilerplate. A small
  shared `emit_and_link(scratch, obj_writer, …)` would remove the duplication.
- **[S4-007]** `runtime_attrs.rs` is 630 lines total but only ~432 are
  production (the inline `#[cfg(test)] mod tests` starts at line 433). It is
  **under** the CONV-017 450-line production cap — *not* a violation, contrary
  to the audit brief's premise. The `CATALOG` data table is cohesive and
  test-locked; no split warranted.

---

## Doublons

| Where | What | Verdict |
|---|---|---|
| `labels.rs:32` vs `:40` | `LL_ARENA_BASE_ASSUME = ""` and `LL_NOOP = ""` | real micro-dup → reuse `LL_NOOP` (S4-001) |
| `lifetime.rs:56-65` vs `:69-78` | `intr_start` / `intr_end` identical body | extractable helper (S4-005) |
| `object.rs:88-100` vs `:114-125` | scratch+obj+link boilerplate | extractable helper (S4-006) |
| intrinsic names: `labels.rs` vs `intrinsics/*.rs` | two SSOT homes for `llvm.*` names | the meaningful one — see S3-001 |
| `object.rs:123` & `:224` both call `emit_object_failed` | — | **NOT a doublon**: correct reuse of the msg factory (CONV-008) |

No metadata-builder duplication and no attr-set duplication found: the
`metadata/mod.rs::underlying_load` helper is correctly shared by every
load-metadata attacher, and `runtime_attrs::apply_set` is the single
attribute-stamping point keyed off one `CATALOG`.

---

## Fichiers trop longs / découpage

| File | Lines (total) | Prod (excl. tests) | Cap | Status |
|---|---|---|---|---|
| `labels.rs` | 792 | ~792 (no inline tests bar `#[cfg(test)]` consts) | 450 | **allowlisted** (data table); family split recommended (S3-004) |
| `error/msg/invariants.rs` | 458 | ~458 (no inline tests) | 450 | **over raw cap** — presumably allowlisted; verify / split (S3-006) |
| `runtime_attrs.rs` | 630 | ~432 | 450 | **OK** — under cap; tests are the bulk (S4-007) |
| `binary/linker.rs` | 464 | ~380 | 450 | OK |
| `binary/object.rs` | 307 | ~272 | 450 | OK |
| every metadata/intrinsic/attr module | ≤252 | well under | 450 | OK |

Only `labels.rs` is a candidate for splitting, and it is already sanctioned by
the CONV-017 organic allowlist. No file silently exceeds the production cap.

---

## Centralisation / SSOT

The SSOT discipline in this area is, with the two exceptions above, exemplary:

- **`labels.rs`** is the LLVM-label SSOT and is *used* — codegen sites reference
  `labels::LL_*` / `labels::ll_*(…)`; the `LL_NOOP` empty-label const is the
  single source for void-call labels. **Coherent**, with the caveat that
  intrinsic *declare* names are only partially centralised here (S3-001) and
  one empty-string const is duplicated (S4-001).
- **`axle_common::abi::llvm_md`** is the metadata-kind/TBAA-name SSOT and every
  `metadata/*` attacher reads from it (`KIND_TBAA`, `KIND_RANGE`, `KIND_PROF`,
  `BRANCH_WEIGHTS`, `TBAA_ROOT`, `TBAA_LEAF_*`) before
  `inst.set_metadata(node, kind)`. No inline metadata-kind literal found.
  **Coherent.**
- **`attr::names`** is the function/param/return attribute-name SSOT, used by
  `runtime_attrs`, `fn_attrs`, `inline_hint`, `param_attrs/*` — except the lone
  `"align"` literal in `memcpy_inline.rs` (S3-002).
- **`axle_common::abi::{symbol, fn_name, libraries}`** is the runtime/ABI/lib
  symbol SSOT — `runtime_attrs` keys its catalogue off `sym::*`, `post_link`
  uses `fn_name::MAIN`, `lib_lookup`/`object` use `libraries::*`. No inline ABI
  symbol found (CONV-005 honoured).
- **`error/msg/*`** is the diagnostic-message SSOT: factories grouped by topic
  (`linker`, `invariants`, `layout`, …), flat-re-exported from `mod.rs`. Every
  binary/compiler diagnostic site routes through a factory; no inline
  multi-line `format!` at a diagnostic site (CONV-008 honoured). The only debt
  is the `{:?}`-on-type smell in two internal-invariant factories (S4-004) and
  the "seven sub-files" doc drift (S4-002).
- **Target triples** (`target.rs:26-36`) and **linker library names**
  (`linker.rs:38-81`) are local `const`s, which is correct — they are not
  shared across crates, so they belong to their consumer.

**Recommendation:** consolidate the intrinsic-name SSOT (S3-001) and the
`"align"` attr name (S3-002); these are the only two places where the otherwise
single-source discipline is broken.

---

## Synthèse priorisée

1. **[S3-001] Unify intrinsic-name SSOT** — move `llvm.assume` /
   `llvm.lifetime.*` / `llvm.memcpy.inline.*` into `labels.rs` (or a
   `labels::intrinsics` module) alongside the existing `ll_*_intrinsic`
   factories. One home for "what LLVM intrinsics does codegen declare".
2. **[S3-002] Route the `"align"` param-attribute name through `attr::names`** —
   remove the last hand-typed attribute literal in the attribute surface.
3. **[S3-003] Pin the inkwell `FastMathFlags` bit-layout with an IR test** — the
   only place a future dep bump could introduce a silent (non-UB) miscompile.
4. **[S3-005] Fix the `target.rs` "pure — no I/O" banner** — it now lies
   (`eprintln!` in `host()`); reword or reroute the warning.
5. **[S3-004] (debt, optional) split `labels.rs` by family**, or keep it
   allowlisted with a one-line note.
6. **S4 batch** — reuse `LL_NOOP` for `LL_ARENA_BASE_ASSUME`; fix the
   "seven sub-files" / `LD_LLD_CANDIDATES`-coupled-string doc drifts; extract
   the `intr_start`/`intr_end` and `module_to_binary_with_*` micro-duplications.

No production `unwrap`/`panic`/`unreachable`/`Span::dummy()`, no UB-introducing
metadata or intrinsic, no memory/pointer mishandling, and no sema↔codegen drift
found in this scope. The test contract is fully preserved (no test touched).
