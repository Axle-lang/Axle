# Codegen — Memory Indexing, GEP & Field Access Audit

**Date:** 2026-06-29

**Scope (read fully):**
- `crates/axle_codegen/src/hir_codegen/mem/index/mod.rs`
- `crates/axle_codegen/src/hir_codegen/mem/index/gep.rs`
- `crates/axle_codegen/src/hir_codegen/mem/index/receiver.rs`
- `crates/axle_codegen/src/hir_codegen/mem/index/read.rs`
- `crates/axle_codegen/src/hir_codegen/mem/index/field_gep.rs`
- `crates/axle_codegen/src/hir_codegen/mem/field.rs`
- `crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs`
- `crates/axle_codegen/src/hir_codegen/array_storage.rs`
- `crates/axle_codegen/src/hir_codegen/nullable.rs`

**Context read:** `.claude/docs/codegen/lowering/memory.md`, `CONVENTIONS.md`
(CONV-001/002 stamp+whitelist, CONV-006 labels SSOT, CONV-016, CONV-017,
CONV-020..024), `axle_common::limits` array-header constants, `axle_hir::ty`
peel/classify predicates.

This is the hottest memory surface in the back-end: every indexed load/store
computes a pointer here. The audit's first concern was *level of indirection*
(alloca-vs-buffer), *signedness extension read from the stamp* (never
re-derived), and *OOB-prone arithmetic*.

---

## Résumé

| Severity | Count | Meaning |
|---|---|---|
| **S1** (memory / GEP / OOB / miscompile) | **0** | No wrong-indirection, no unguarded wrapping arithmetic, no surviving panic on a hot path |
| **S2** (logic / architecture) | **2** | Silent tier-collapse in `emit_buffer_alloc`; `Checked` stamp dropped for const-count Param buffers |
| **S3** (convention / debt) | **2** | Duplicated array-shape predicates (missing `HirType::is_static_array`); inline runtime panic strings |
| **S4** (naming / idiom) | **2** | Index/receiver evaluation order (à confirmer); minor doc/idiom |

**Overall verdict: the indexing/GEP core is sound.** The level of indirection
is correct in every `receiver_base_ptr` arm, the i32→i64 widening reads
`idx_signedness` off the stamp (no re-derivation, CONV-001 honoured), the
bounds trap dominates every GEP-CSE reuse, and the dynamic-array size
arithmetic uses `@llvm.umul/uadd.with.overflow` so a wrapping product aborts
instead of under-allocating. Header arithmetic is SSOT'd in `axle_common::limits`
with compile-time consistency asserts. The two S2 items are *latent* drift
channels / coverage gaps, not live corruption.

---

## Findings

### S1 — none

I specifically tried to break the following and each held:

- **Indirection (alloca holds pointer vs buffer).** `receiver_base_ptr`
  (`receiver.rs:26`) loads the heap-buffer pointer for pointer-like / dynamic
  receivers (`cached_heap_pointer_payload` → `load_cached_heap_pointer`,
  `receiver.rs:168/234`) and returns the alloca *directly* for inline arrays /
  scalars (short-circuit at `receiver.rs:188`). A static-array **Param** crosses
  the ABI as an opaque pointer and is explicitly loaded
  (`is_static_array` branch, `receiver.rs:62`), while a static-array **Local**
  keeps its alloca. Both are the correct base for the subsequent GEP. No
  arm GEPs into a pointer-storage slot.
- **Signedness from the stamp.** `gep.rs:73` reads
  `idx_signedness == KnownNonNeg` and picks `zext`/`sext` accordingly. It does
  **not** re-inspect the index shape (CONV-001 clean). `gep.rs` and
  `receiver.rs` are on the CONV-002 whitelist and only *unpack* `HirExprKind`
  for addressing, never to choose an emission shape.
- **`two_index` GEP shape.** `[N x T] [0, i]` is emitted only for genuinely
  inline storage — `direct_array` filters `ArraySize::Static` (`gep.rs:130`)
  and the `static_buf_count` heap-buffer case (`gep.rs:139`). Dynamic `T[]`
  correctly falls to the flat `T [i]` GEP; the comment at `gep.rs:123-129`
  explicitly guards against emitting `[0 x T] [0, i]` on a dynamic array.
- **Header arithmetic.** `ARRAY_CAP_OFFSET = -16`, `ARRAY_LEN_OFFSET = -8`,
  `ARRAY_HEADER_SIZE = 16` (`axle_common/src/limits.rs:73/93/98`) with
  `const _: () = assert!(...)` consistency checks (`limits.rs:185-186`).
  `header_slot` (`malloc_array.rs:310`) and `load_dynamic_array_len`
  (`gep.rs:247`) both address off these named offsets — one coordinate system,
  no raw byte literals.
- **Size overflow.** `emit_checked_total_bytes` (`malloc_array.rs:193`) routes
  `count * sizeof` through `@llvm.umul.with.overflow.i64` + `@llvm.uadd…` and
  `OR`s both overflow bits into one abort (`malloc_array.rs:255-269`); the
  const path uses `checked_mul`/`checked_add` (`malloc_array.rs:161-166`). A
  negative count is caught at *source width* (`SLE 0`) before widening
  (`emit_array_size_guard`, `malloc_array.rs:347`), and the `array_type` count
  is `u32::try_from`-guarded against a truncating `as u32` that would synthesise
  `[0 x T]` and mark every index `inbounds` (`gep.rs:196-198`). This is
  textbook-correct.
- **No surviving panic.** Every fallible step returns `internal_err(msg::…)`
  or `unsupported(msg::…)`. `direct_slot_ptr` (`receiver.rs:207`) deliberately
  returns a typed error instead of `into_pointer_value()` (which would panic
  and could unwind across FFI) — exactly the CONV-021/023 discipline. The two
  `unsafe { build_(in_bounds_)gep }` blocks (`gep.rs:223`, `malloc_array.rs:291`,
  `malloc_array.rs:323`) each carry a concrete `// SAFETY:` tying the no-UB
  precondition to the bounds trap / header invariant (CONV-030 clean).

---

### S2-001 — `emit_buffer_alloc` silently collapses non-malloc tiers to libc `malloc`
**File:** `crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs:89-122`

`emit_buffer_alloc` matches the sema-stamped `HirAllocStrategy` exhaustively
(good — CONV-003 spirit, a new variant breaks compilation). But it maps
**six** non-huge tiers to `use_huge = false` → libc `malloc`:

```rust
HirAllocStrategy::LibcMalloc
| HirAllocStrategy::LibcCalloc
| HirAllocStrategy::HugeCalloc
| HirAllocStrategy::StackAlloca
| HirAllocStrategy::SharedAlloc
| HirAllocStrategy::ArenaBump
| HirAllocStrategy::StdlibFfiHandle => false,
```

The module doc argues these "never back a dynamic heap array". That is a
*sema-side invariant*, and the bug-hunter mantra applies: trust nothing the
caller promises. If sema ever mis-stamps a `malloc<T>(n)` site as
`SharedAlloc` / `ArenaBump` / `StackAlloca` / `StdlibFfiHandle`, codegen
silently emits a libc-`malloc` buffer whose paired scope-exit free expects a
*different* deallocator (`axle_shared_free` reads a refcount header at
`ptr-16`; an arena slot is never freed; a stack alloca must not be heap-freed).
That is a **deallocator mismatch → silent heap corruption**, the exact failure
mode the `HugeAlloc` branch was written to prevent — yet the impossible tiers
are coerced rather than rejected.

`LibcCalloc` / `HugeCalloc` are also dangerous-by-collapse: if one ever reaches
here, codegen produces uninitialised memory where zeroed was promised
(currently safe only because `malloc<T>(n)` data is uninitialised by contract).

**FIX:** keep the exhaustive match, but split the false-arm: `LibcMalloc`
→ libc malloc (the one legitimate non-huge tier), and
`SharedAlloc | ArenaBump | StackAlloca | StdlibFfiHandle | LibcCalloc |
HugeCalloc` → `Err(internal_err(msg::malloc_array_unexpected_tier(strategy)))`.
A wrong stamp then surfaces as a typed codegen error at the offending site
instead of a corruption primitive that detonates at free time. This converts a
silent assumption into an enforced one at zero runtime cost.

---

### S2-002 — `Checked` bounds policy silently dropped for a const-count buffer passed as a `Param`
**File:** `crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:119-176`

`static_buf_count` is read **only** for `HirExprKind::Local`:

```rust
let static_buf_count = match &receiver.kind {
    HirExprKind::Local(id) => cg.current_local(*id).and_then(|l| l.static_buf_count),
    _ => None,                 // ← Param never carries it
};
```

Consequence for a `malloc<T>(N)` (const `N`) value flowing through a parameter
`fn f(buf: HeapOwned<T>)` and indexed `buf[i]` with `BoundsCheckPolicy::Checked`:

- `direct_array` = `None` (`HeapOwned<T>` is not an `Array` type),
- `static_buf_count` = `None` (Param, not Local),
- `receiver.ty.is_dynamic_array()` = `false`,

so the `if matches!(check, Checked)` block (`gep.rs:166`) finds `const_len =
None` and the receiver is not a dynamic array → **no guard is emitted at all**.
Sema stamped `Checked`; codegen silently honours it as `Elided`. The GEP itself
is *correct* (flat `[i]`, right indirection — not a memory bug), but a bounds
check the language promised is dropped for an entire receiver class.

The doc-comment at `gep.rs:155-160` frames "any other pointer receiver with no
known count" as deliberately unguarded. That rationale holds when the count is
genuinely unknown — but here the count *was* known at the `malloc` site and is
simply **not propagated across the call boundary**. This is information loss,
not information absence.

**FIX:** thread the const count onto the parameter (a `HirParameter`
`static_buf_count`, mirroring `HirLocal`) so the Param arm can read it, or — if
that is out of scope for the sprint — have sema *not* stamp `Checked` on an
index whose count codegen provably cannot recover, so the stamp and the emitted
code agree (today they silently disagree, which is the CONV-001 drift smell in
reverse: codegen quietly diverges from sema's verified decision). At minimum,
document the gap in `memory.md` alongside the existing "deliberately unguarded"
note, since the current text implies *all* const-count buffers are checked.

---

### S3-001 — Duplicated array-shape predicates; missing `HirType::is_static_array`
**Files:** `receiver.rs:181-187`, `receiver.rs:219-228`, `gep.rs:130-138`

The "is this a static / dynamic array?" decision is open-coded three times with
two different styles:

- `gep.rs:130` filters `direct_array` with an inline
  `matches!(t, HirType::Array { size: ArraySize::Static(_), .. })`.
- `receiver.rs:219` defines a local `fn is_static_array(ty)` with the **same**
  match.
- `receiver.rs:181` hand-rolls the *dynamic* match
  `matches!(receiver_ty, HirType::Array { size: ArraySize::Dynamic, .. })`
  **even though `HirType::is_dynamic_array()` already exists**
  (`crates/axle_hir/src/ty/classify.rs:352`) and is used by `gep.rs:172`.

So one predicate (`is_dynamic_array`) is sometimes the method, sometimes hand-
rolled, and its static twin has no canonical home at all. This is a low-grade
SSOT drift: a future change to how static/dynamic arrays are represented must
be chased across three sites instead of one.

**FIX:** add `HirType::is_static_array(&self) -> bool` next to
`is_dynamic_array` in `axle_hir::ty::classify`, replace the inline match in
`gep.rs:130-138` and the local helper in `receiver.rs:219` with it, and replace
the hand-rolled dynamic match at `receiver.rs:181` with
`receiver_ty.is_dynamic_array()`. Shape classification then lives in one L1
predicate that codegen reads.

---

### S3-002 — Inline runtime-abort message strings (SSOT)
**File:** `crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs:268, 366`

Two runtime panic strings are baked inline at the call to `emit_runtime_guard`:

```rust
"array allocation: size overflow"          // line 268
"array allocation: count must be > 0"      // line 366
```

Every *compiler* diagnostic is centralised (`error::msg::*`), and every LLVM
label goes through `labels::*` (CONV-006/008). These two strings are
runtime-abort messages embedded in the produced binary, and they currently
escape any SSOT — a hand-typed literal at the emission site, exactly the
category §2 of CONVENTIONS bans for the messages it does cover. They are the
only two such literals in scope (the bounds-OOB path routes through
`axle_panic_oob` with no inline string, `gep.rs:286`).

**FIX:** promote both to `pub const`s — either in `error::msg` (if treated as
diagnostic copy) or alongside the runtime-symbol table in `axle_common::abi`
(if treated as runtime contract strings, which is the better fit since the
runtime owns the abort surface). Then the wording lives once.

---

### S4-001 — Index expression lowered before the receiver base pointer (à confirmer)
**File:** `crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:49 vs 99`

`compute_index_gep` lowers the index operand (`idx_raw = cg.lower_expr(idx)?`,
line 49) **before** resolving the receiver base pointer
(`receiver::receiver_base_ptr`, line 99). For `arr[i]` where both `arr` and `i`
carry observable side effects, this evaluates `i` first. If Axle's surface
semantics specify left-to-right (`arr` then `i`) evaluation, this is an
observable-order divergence. Likely benign because sema normalises index
operands (and side-effectful indices are rare), hence S4 — **à confirmer**
against the language spec's evaluation-order rule. If order matters, resolve
the receiver pointer first, then lower the index.

### S4-002 — Minor idiom / doc
- `array_storage.rs:30` (`is_array_element_target`) sits between two `use`
  blocks (`use … HirLValue` at line 17, then code, then `use … llvm_helpers`
  at line 33). Cosmetic; grouping the `use`s at the top reads cleaner.
- `field.rs:31-32` reads `obj.field` via `as_ptr_or_spill` (spilling a by-value
  receiver to a throwaway alloca). Correct for a *read* and clearly contrasted
  with the write path in `receiver.rs:107` (`field_receiver_base_ptr`). Worth a
  one-line cross-reference in `field.rs`'s `//!` so the read/write asymmetry is
  discoverable from the read side too (the write side already documents it).

---

## Doublons

| Duplication | Sites | Recommendation | Sev |
|---|---|---|---|
| static-array `matches!` | `gep.rs:130`, `receiver.rs:219` (local `is_static_array`) | extract `HirType::is_static_array()` | S3-001 |
| dynamic-array shape test | `receiver.rs:181` (hand-rolled) vs `gep.rs:172` (`is_dynamic_array()`) | use the existing method at both | S3-001 |
| "GEP into a heap-pointer slot is wrong, load first" rationale | `receiver.rs:33-38`, `receiver.rs:152-167`, `receiver.rs:175-180`, `gep.rs:108-118` | acceptable — these are *contextual* `//!`/inline notes, not code dup; no action | — |
| i64 index/count widening | `gep.rs:57-98` (zext/sext per stamp) vs `malloc_array.rs:127-139` (`widen_count_to_i64`, always sext) | **not** duplication — different invariants (index follows stamp; count is post-`>0`-guard), keep separate | — |
| call-site value extraction | `malloc_array.rs:117/214/240` all `llvm_helpers::call_site_basic(…).ok_or_else(MALLOC_RETURNED_NO_VALUE)` | already funnelled through one helper + one msg const; fine | — |

No harmful code duplication; the only actionable item is S3-001 (predicate
centralisation).

---

## Fichiers trop longs / découpage

All in-scope files are within the CONV-017 450-line production cap:

| File | Lines | Verdict |
|---|---|---|
| `mem/malloc_array.rs` | 368 | OK — single responsibility (heap array alloc + header); 7 focused helpers |
| `mem/index/gep.rs` | 295 | OK — the shared dispatcher + 2 trap/len helpers; cohesive |
| `mem/index/receiver.rs` | 250 | OK — base-pointer resolution read+write; cohesive |
| `mem/field.rs` | 137 | OK |
| `array_storage.rs` | 114 | OK |
| `nullable.rs` | 121 | OK |
| `mem/index/read.rs` | 58 | OK |
| `mem/index/field_gep.rs` | 55 | OK |
| `mem/index/mod.rs` | 25 | OK — pure wiring/re-exports (CONV-019 clean) |

No split needed. The `mem/index/` taxonomy split (read / gep / receiver /
field_gep) is exemplary CONV-018: one responsibility per file, read and write
sharing `compute_index_gep` so the two paths cannot diverge on GEP shape.

**Naming:** all clear and verb/role-first. `compute_index_gep`,
`receiver_base_ptr`, `field_receiver_base_ptr`, `cached_struct_field_gep`,
`emit_checked_total_bytes`, `dynamic_array_alloc_base` each say exactly what
they do. No rename warranted.

---

## Centralisation / SSOT

| Concern | Status |
|---|---|
| LLVM labels (CONV-006) | **Clean** — every label is `labels::LL_*` / `labels::ll_field_gep(idx)`; no inline `format!("…{}", …)` found in scope |
| ABI symbols (CONV-005) | **Clean** — `axle_common::abi::symbol::HUGE_ALLOC` used; no inline `"__axle_*"` literal |
| Array-header geometry (CONV-007) | **Clean & exemplary** — `ARRAY_HEADER_SIZE`/`ARRAY_LEN_OFFSET`/`ARRAY_CAP_OFFSET` in `axle_common::limits` with compile-time consistency asserts; `header_slot` is the single arithmetic site |
| Overflow intrinsic names | `labels::LL_UMUL_OVF_I64` / `LL_UADD_OVF_I64` — centralised |
| Compiler diagnostics (CONV-008) | **Clean** — `msg::index_receiver_not_indexable`, `msg::array_count_exceeds_llvm_limit`, `msg::MALLOC_ARRAY_SIZE_OVERFLOW`, `msg::safe_field_non_pointer`, … all factory-routed |
| Runtime-abort strings | **Gap** — two inline literals (S3-002) |
| Array-shape predicates | **Gap** — `is_static_array` not in `HirType` (S3-001) |

---

## Synthèse priorisée

1. **[S2-001] `emit_buffer_alloc` tier-collapse** (`malloc_array.rs:99-108`) —
   reject the impossible `HirAllocStrategy` tiers with `internal_err` instead of
   silently routing them to libc `malloc`; the current collapse is a latent
   deallocator-mismatch / heap-corruption channel that only sema's good
   behaviour keeps closed. *Highest priority: it is the one finding whose
   failure mode is memory corruption.*
2. **[S2-002] `Checked` dropped for const-count Param buffers** (`gep.rs:119`) —
   propagate `static_buf_count` onto `HirParameter` (or stop sema stamping
   `Checked` where codegen can't recover the length), so the emitted code
   matches the stamp. Not corruption, but a silently unenforced safety check.
3. **[S3-001] Centralise array-shape predicates** — add
   `HirType::is_static_array`, use `is_dynamic_array()` at `receiver.rs:181`;
   removes a 3-way open-coded shape test.
4. **[S3-002] Hoist the two runtime-abort strings** into `axle_common::abi` (or
   `error::msg`).
5. **[S4-001] Confirm index/receiver evaluation order** against the language
   spec (`gep.rs:49` vs `:99`); reorder only if surface semantics demand
   left-to-right.
6. **[S4-002] Cosmetic** — `use` grouping in `array_storage.rs`; a read/write
   asymmetry cross-reference in `field.rs`'s module doc.

**Bottom line:** the indexing and GEP machinery is correct and carefully
defended — right indirection in every receiver arm, signedness read from the
stamp (CONV-001 clean), overflow-checked allocation arithmetic, bounds traps
that dominate their GEP reuses, and SSOT'd header geometry with compile-time
asserts. No live memory bug. The work to do is hardening two *latent* drift
channels (S2-001 corruption-if-mis-stamped, S2-002 silently-unenforced check)
and two small SSOT tidies.
