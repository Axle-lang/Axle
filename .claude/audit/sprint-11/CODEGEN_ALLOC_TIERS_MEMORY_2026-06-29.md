# Codegen — Allocation Tiers & Memory Emission Audit

**Date:** 2026-06-29

**Scope:** `crates/axle_codegen/src/hir_codegen/alloc/` — every file:
`mod.rs` (31), `heap.rs` (359), `arena_inline.rs` (364), `stack.rs` (155),
`refcount.rs` (124), `array_free.rs` (292), `free.rs` (118),
`transitions.rs` (234), `tests.rs` (130). Read in full.
Context cross-read: `.claude/docs/memory/tiers/{overview,stack,arena,heap,
shared-refcount,huge-alloc,dynamic-arrays}.md`,
`.claude/docs/memory/runtime/allocator-routing.md`, CONVENTIONS.md
(CONV-001/004/005/007/016/017/021/023/024).

Mandate: **memory correctness first** — allocator/deallocator always
paired, free emitted exactly once per allocation, size/alignment correct,
zero drift from the sema tier-stamp. No code was modified; no Bash was
run; no branch was touched. Read-only audit. Line citations are real;
findings whose confirmation needs the runtime (`axle_runtime/src/*`) or a
sema pass outside this folder are marked **(à confirmer)**.

---

## Résumé

| Sévérité | Count | Verdict |
|---|---|---|
| **S1** (double-free / leak / mismatched-free / crash) | **3** | ⛔ BLOQUANT (2 à confirmer) |
| **S2** (logic / architecture) | **2** | ⛔ |
| **S3** (convention / debt / SSOT) | **3** | ⚠ |
| **S4** (naming / idiom) | **2** | ℹ |

**Headline:** tier-correct *buffer* freeing lives in **exactly one** of the
three array-teardown variants (`DropArray`), while the other two
(`Free`, `FreeArray`) hard-code `libc::free`. The huge tier
(`__axle_runtime_huge_free` / `munmap`) and the element-cleanup walk
(refcount-dec / dtor) are **mutually exclusive** code paths — no single
teardown emitter does *both* a tier-correct buffer free *and* per-element
cleanup. A huge-allocated (`≥ 2 MiB`) array of `Shared<U>` / dtor-bearing
elements therefore has **no correct teardown path** (S1-001 / S2-001).
Independently, the `FreeArray` per-element walk emits its loop counter
with a non-entry-block `alloca` (S1-002), violating the absolute invariant
documented in `stack.rs`.

The three single-tier paths in isolation (single-object heap/stack/arena/
shared, refcount inc/dec, the `own↔Shared` transitions, the OOM poll) are
sound, exactly-once, and read their facts off the stamped HIR (CONV-001
respected for `needs_zero_init`, `class_id`, `free_size`, `idx_signedness`).
No `.unwrap()` / panic-family / `Span::dummy()` in production. No file
exceeds the 450-line cap.

---

## Findings

### 🔴 S1-001 — `FreeArray` (and user `Free`) free the buffer with `libc::free` regardless of allocation tier → mismatched-free on huge arrays (à confirmer)

`crates/axle_codegen/src/hir_codegen/alloc/array_free.rs:62-69`

```rust
// FreeArray: after the per-element walk…
let base = crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arr_ptr)?;
let sym = cg.abi().resolve_runtime(fn_name::FREE)?;   // ← always libc free
RuntimeCall::new(cg, &sym, RuntimeReturn::Void).arg_ptr(base).build(...)?;
```

`lower_free_array` always releases the backing buffer through
`fn_name::FREE` (libc `free`). It never consults the allocation strategy /
huge tier. The same tier-blindness is in the user-facing
`free.rs:33-37` (`lower_free`, `HirStmtKind::Free`).

Contrast with the **only** tier-aware emitter, `free.rs:101-116`
(`lower_drop_array`, `HirStmtKind::DropArray`), which correctly routes
`Some(n)` → `__axle_runtime_huge_free(base, n)` and `None` → `libc::free`.

`huge-alloc.md:30-37` states the huge allocator backs **array**
allocations (`malloc<T>(N)` and `T[N](v)`) on constant size `≥ 2 MiB`,
with **no restriction that `T` be POD**. `dynamic-arrays.md:36-37` shows a
`Shared<U>[]` / dtor-bearing `User<U>[]` reaches teardown as
`HirStmtKind::FreeArray` (element walk). A `Shared<U>` slot is one pointer
(8 B); `N ≥ 262 144` elements crosses 2 MiB — plausible for a large
collection. If sema stamps `HugeAlloc` on such an array and routes its
teardown through `FreeArray`, the buffer is an `mmap` region freed with
`libc::free` → **deallocator mismatch / heap corruption** (the exact UB
that `huge-alloc.md:44` claims is "impossible by construction" — true only
for the `DropArray` path).

**Why à confirmer:** depends on `hir_passes::drop_insertion` /
`hir_analyses::alloc_routing` (outside this folder). Verify: *can an
element-cleanup array (`RefcountDec` / `DtorThenFree`) ever receive a
`HugeAlloc` / `HugeCalloc` strategy?* If yes → live S1. If sema guarantees
element-bearing arrays are always libc-tier, this is latent but should be
asserted, not assumed.

**FIX:** give `FreeArray` (and the array case of `Free`) the same
`free_size: Option<u64>` tier discriminator `DropArray` already carries,
and route the trailing buffer free through one shared
`emit_buffer_free(cg, base, free_size)` helper. Then a single emitter does
*element cleanup + tier-correct buffer free*.

---

### 🔴 S1-002 — `emit_element_walk` allocates its loop counter outside the entry block → unbounded stack growth if a `FreeArray` lands inside a loop

`crates/axle_codegen/src/hir_codegen/alloc/array_free.rs:229-233`

```rust
let i_slot = cg
    .mcg
    .builder
    .build_alloca(i64_ty, labels::LL_ARR_FREE_I_SLOT)?;   // ← NOT build_entry_alloca
cg.mcg.builder.build_store(i_slot, i64_ty.const_zero())?;
```

`stack.rs:1-19` and `:27-37` state the invariant in absolute terms:

> "Every `alloca` in an Axle function **MUST** live in the function's entry
> basic block. … Dropping an alloca inside a loop body would re-allocate a
> fresh stack slot per iteration — after ~60 000 iterations the process
> overflows. Every site **must** use this helper [`build_entry_alloca`]
> rather than `self.mcg.builder.build_alloca` directly."

`emit_element_walk` is the lone site in the folder that calls
`build_alloca` directly. `FreeArray` is a scope-exit teardown inserted by
`drop_insertion`; when a `Shared<U>[]` / dtor-array local is declared and
released inside a loop body, the cleanup — and this counter `alloca` —
lands in the loop body block. mem2reg promotes only entry-block allocas,
so the slot is re-allocated every iteration and reclaimed only at function
return → **stack overflow / SIGSEGV of the generated binary** under a
hot loop. The diamond/branch basic blocks emitted by the walk are static
(emitted once), so they are *not* the problem — only the counter slot is.

**FIX:** `let i_slot = cg.build_entry_alloca(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;`
then store 0 at the current position. Better: lower the counter as a `phi`
(no alloca at all), matching the arena fast-path style in
`arena_inline.rs`. Reachability **(à confirmer)** — but the invariant
violation is unconditional and the failure mode is a crash.

---

### 🔴 S1-003 — Huge-array `DropArray`: base is header-adjusted but `free_size` excludes the header → `munmap` may run short by the header / a trailing page (à confirmer)

`crates/axle_codegen/src/hir_codegen/alloc/free.rs:88-109`

```rust
let base = if has_header {
    crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arr_ptr)?  // base = ptr - 16
} else { arr_ptr };
match free_size {
    Some(n) => {                                  // huge tier
        let size = cg.context.i64_type().const_int(n, false);
        RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
            .arg_ptr(base).arg_int(size)          // huge_free(base, n)
            .build(...)?;
    }
    ...
}
```

For a `malloc<T>(N)` array the mapping is `[ i64 capacity | i64 length ]`
(16 B, `ARRAY_HEADER_SIZE`) **followed by** `capacity × sizeof(T)` payload
(`dynamic-arrays.md:60`, `:64`). With `has_header == true`, `base = ptr −
16` (the real mmap base — correct). But `huge-alloc.md:44` defines the
stamped size as **`byte_size = count × elem_size`** — i.e. the **payload
only, header excluded**. So `huge_free(base, n)` asks the runtime to
release `n = count·elem_size` bytes starting at a base that owns
`16 + count·elem_size` mapped bytes.

If `__axle_runtime_huge_free` forwards `n` as the `munmap` length, the
range `[base, base + n)` is 16 bytes short of the mapping. When
`count·elem_size` is page-aligned (common for power-of-two huge arrays),
the final page holding the header-overflow tail is **not** in the munmap
range → a per-free page (≈ 4 KiB) **leak**; in the worst case a partial
unmap. The header-adjusted base combined with a header-excluded size is
internally inconsistent.

**Why à confirmer:** the soundness hinges on (a) what size
`hir_analyses::alloc_routing` actually stamps (does `byte_size` include
`ARRAY_HEADER_SIZE`?), and (b) whether `__axle_runtime_huge_free` uses the
size for `munmap` length or merely to pick `munmap`-vs-`free`. Both live
outside this folder. Verify the alloc-side huge request size and the
free-side `free_size` agree, and both account for the 16-B header, so
`munmap(base, len)` covers the full mapping.

**FIX (codegen-local guard):** if the stamp is payload-only, the emission
must add `ARRAY_HEADER_SIZE` when `has_header`:
`huge_free(base, has_header ? n + ARRAY_HEADER_SIZE : n)` — ideally the
addition is done in sema so codegen keeps transcribing a single number.

---

### 🟠 S2-001 — Three disjoint array-teardown variants; no path does both tier-correct buffer-free *and* element cleanup

`free.rs` (`Free`, `DropOwnedObject`, `DropArray`) + `array_free.rs`
(`FreeArray`).

The teardown surface for heap buffers is split across three HIR variants
with **non-overlapping** capabilities:

| Variant | Per-element cleanup | Tier-correct buffer free |
|---|---|---|
| `Free` (`free.rs:22`) | ❌ libc free only | ❌ libc free only |
| `FreeArray` (`array_free.rs:38`) | ✅ refcount-dec / dtor | ❌ **hard-coded `libc::free`** |
| `DropArray` (`free.rs:88`) | ❌ none | ✅ huge vs libc |

The matrix has a hole on the diagonal: **huge tier × element-bearing
elements** has no correct emitter. Route it through `FreeArray` → S1-001
(mismatched buffer free); route it through `DropArray` → the `Shared`/dtor
elements are never released (leak). This is the structural root of S1-001
and the reason the "impossible by construction" claim in `huge-alloc.md`
only holds for POD huge arrays.

**FIX:** collapse buffer-freeing into one tier-aware helper consumed by all
three variants, and let `FreeArray` carry the `free_size` discriminator so
element cleanup and tier-correct release compose. Responsibility: the
"free the backing storage" decision is a single concern and should not be
re-encoded three times.

---

### 🟠 S2-002 — Refcount-dec-then-conditional-drop diamond duplicated (2× verbatim, 1× partial) → divergence risk on memory-critical free logic

- `refcount.rs:67-124` `emit_dec_with_drop`
- `array_free.rs:80-145` `emit_refcount_dec_slot`
- `transitions.rs:132-172` `emit_try_unwrap` (partial: same dec + `== 1`
  branch skeleton, different drop body)

The first two are structurally identical: `axle_refcount_decrement(ptr)` →
`icmp eq i32 %rc, 1` → `drop_bb { dtor? + axle_shared_free }` / `end_bb`.
`array_free.rs:127` even documents "Mirrors
`alloc::refcount::emit_dec_with_drop`". This is the single most
memory-critical sequence in the module (last-strong drop → destructor →
storage release), copied. If the runtime's last-drop sentinel ever changes
(today `== 1`, confirmed by `shared-refcount.md:42` — `axle_refcount_-
decrement` "returns 1 when strong hit 0"), or the dtor/free order changes,
one copy can be updated and the other not → **double-free or leak with no
diagnostic**. The exact drift the contract forbids.

**FIX:** extract `emit_refcount_dec_with_drop(cg, ptr, class_id) ->
Result<()>` (the body of `refcount.rs::emit_dec_with_drop`) and call it
from the `FreeArray` per-slot closure. The `try_unwrap` skeleton can share
the dec + compare prologue via a small `emit_dec_is_last(cg, ptr) ->
(IntValue is_last)` helper.

---

### 🟡 S3-001 — Mixed SSOT access: `symbol::*` constants vs `cg.abi().resolve_runtime(fn_name::*)` for the same runtime roles

Two ways of naming the same runtime symbol coexist:

- **Resolver path** (role → symbol via `AbiResolver`): `free.rs:33`,
  `:103`, `:111`, `refcount.rs:44`, `:74`, `:75`, `array_free.rs:65`,
  `:86`, `:87`, `:170` — all `cg.abi().resolve_runtime(fn_name::…)?`.
- **Direct-const path** (bypasses the resolver): `heap.rs:179`/`:183`
  (`symbol::SHARED_ALLOC`), `transitions.rs:81` (`SHARED_ALLOC`), `:104`
  (`symbol::FREE`), `:136` (`REFCOUNT_DECREMENT`), `:169`
  (`SHARED_FREE`), and the `arena_inline.rs` arena symbols.

Both pull from `axle_common::abi` so neither is a raw literal (CONV-005 is
not violated). But `transitions.rs::emit_share_owned` frees its consumed
buffer with `symbol::FREE` (`:104`) while `free.rs::lower_free` frees the
same kind of buffer with `resolve_runtime(fn_name::FREE)` (`:33`). If the
resolver ever maps `FREE` to a wrapped/instrumented symbol, the
transitions path diverges → a `free` site that doesn't match the
allocator's `free`. A latent **mismatched-free channel** dressed as a
style inconsistency.

**FIX:** pick one. The resolver is the canonical indirection (CONV-005
"resolve roles via `AbiResolver`"); route the `symbol::*` direct call sites
through `cg.abi().resolve_runtime(fn_name::*)` too, so a single role→symbol
table governs every alloc/free pairing.

---

### 🟡 S3-002 — `invoke_ctor` walks the base-class chain in codegen to resolve the inherited constructor (mild CONV-001)

`heap.rs:233-245`

```rust
let mut cur = Some(ty);
let ctor_fid = loop {
    let Some(t) = cur else { return Ok(()); };
    if let Some(&fid) = cg.indices.constructors.get(&t) { break fid; }
    cur = match cg.type_def(t) {
        Some(axle_hir::HirTypeDef::Class { base, .. }) => *base,
        _ => None,
    };
};
```

Codegen derives "which constructor a subclass-without-its-own-ctor must
call" by walking the class hierarchy at emission time. This is a fact sema
could stamp once (e.g. a resolved `effective_ctor: Option<FunctionId>` per
class on the type def), letting codegen read a field instead of
re-deriving the chain. It is not a `match &expr.kind` (CONV-002 not
triggered) and it reads structured type-table fields, so it is borderline
rather than a hard CONV-001 break — but it is the kind of shape-walking the
contract steers into sema. Low risk today (the chain is deterministic),
flagged for the drift-channel principle.

**FIX:** stamp the resolved ctor `FunctionId` in
`hir_analyses` / `decl_types` and read it here; or leave as-is with an
explicit note that the chain walk is the sanctioned resolution point.

---

### 🟡 S3-003 — User `free(arr)` (`lower_free`) performs no per-element cleanup for dynamic arrays of owned/shared elements (à confirmer sema gate)

`free.rs:22-38` (`lower_free`)

`lower_free` adjusts to the header base for a dynamic array
(`is_dynamic_array()` → `dynamic_array_alloc_base`) then emits a single
`libc::free`. It does **not** run the element walk. For a
`Shared<U>[]` / dtor-bearing `User<U>[]`, an explicit `free(arr)` would
release the buffer while leaking every element's refcount/resources (and,
per S1-001, mismatch the tier for a huge buffer). `dynamic-arrays.md:11`
("Whether a bare `free(arr)` alone is safe therefore depends on `T`")
implies sema must reject / rewrite an explicit `free` of an
ownership-bearing array into a `FreeArray`. **(à confirmer)** that the sema
free-check (E07xx family) blocks this; if it does not, an explicit
`free(arr)` is a silent leak.

**FIX:** confirm the sema gate; if absent, reject `free(arr)` on an array
whose element type carries an ownership header, directing the user to let
drop-insertion handle it (or rewrite to `FreeArray`).

---

### ⚪ S4-001 — `stamp_type_id` re-checks `is_class` already gated by the caller

`heap.rs:137-139` + `:276-278`. `lower_alloc` calls `stamp_type_id` only
under `if is_class(cg, ty)`, then `stamp_type_id` opens with another
`if !is_class(cg, ty) { return Ok(()); }`. The inner guard is documented as
"defensive silent skip", but it is dead by construction and doubles a
type-table lookup. Harmless; drop the inner check or the outer one.

### ⚪ S4-002 — `LL_REFCOUNT_IS_ZERO` SSA name compares against the literal `1`

`refcount.rs:97-103`, `array_free.rs:112-118`, `transitions.rs:152-158`.
The value named `is_zero` / `is_unique` is `icmp eq %rc, 1`. Correct per
the runtime contract (decrement returns `1` on last drop,
`shared-refcount.md:42`), but the `1`-vs-"zero" gap is a readability trap
for the next reader and the `1` reads as a magic constant. A one-line
comment at the compare site (the contract is only in the module header)
or a named `const REFCOUNT_LAST_DROP_SENTINEL` would remove the ambiguity.

---

## Doublons

1. **Refcount-dec-then-drop diamond** — `refcount.rs:67-124` ≡
   `array_free.rs:80-145` (verbatim), partial 3rd copy at
   `transitions.rs:132-172`. **→ S2-002.** Extract
   `emit_refcount_dec_with_drop` + `emit_dec_is_last`.

2. **Buffer-free emission** — `free.rs:33-37`, `free.rs:110-115`,
   `array_free.rs:65-68` each open-code "resolve `FREE`, build a void
   `RuntimeCall` with the base ptr". **→ folds into the S1-001/S2-001 fix**
   as `emit_buffer_free(cg, base, free_size)`.

3. **`get_insert_block().and_then(get_parent)` parent-fn fetch** —
   `arena_inline.rs:222-227`, `refcount.rs:83-88`, `array_free.rs:99-104`,
   `array_free.rs:207-212`. Four copies of the same "current function or
   internal_err" idiom (note `refcount`/`array_free` use
   `current_function()?` elsewhere, e.g. `free.rs:60`, `transitions.rs:141`
   — a fifth, cleaner spelling). Consolidate on the existing
   `cg.current_function()?` helper everywhere.

4. **`struct.size_of().ok_or_else(runtime_alloc_size_unknown)`** —
   `heap.rs:343-345`, `transitions.rs:73-75`, `transitions.rs:124-126`.
   Three copies; `heap.rs::struct_size_i64` already wraps it for the i64
   case — reuse it (or a `cg.struct_size_or_err(st)`).

5. **The `Shared::wrap` / `try_unwrap` memcpy-from-payload + RTTI-comment
   block** — near-identical narration and `resolve_struct_type` + `size_of`
   prologue in `transitions.rs:69-76` and `:120-127`.

---

## Fichiers trop longs / découpage

No file violates the CONV-017 450-line production cap. Largest:

| File | Lines | Note |
|---|---|---|
| `arena_inline.rs` | 364 | Cohesive: one concern (inlined bump fast/slow/merge). Five tightly-coupled per-site emitters. **Keep.** |
| `heap.rs` | 359 | Four public entry points + shared 3-phase pipeline + stdlib-handle bypass. Cohesive but approaching the cap; the `stdlib_handle_new` bypass (`:291-329`) is a distinct concern and could move to a `stdlib_handle.rs` sibling if it grows. **Monitor.** |
| `array_free.rs` | 292 | One concern (per-element walk + dtor-then-free). After the S2-002 extraction it shrinks. **Keep.** |
| `transitions.rs` | 234 | `own↔Shared` + `Weak` ops; six emitters. **Keep.** |

Naming: submodule names are clean (`free` / `refcount` / `transitions` /
`array_free`). One mild mismatch — `array_free.rs::emit_dtor_then_free` is
`pub(super)` and shared with `free.rs::lower_drop_owned_object`
(`free.rs:57`, `:75`); a reader looking for the single-object dtor+free
helper would expect it in `free.rs`, not `array_free.rs`. Consider hoisting
the shared `emit_dtor_then_free` to a neutral spot (`free.rs` or a small
`dtor.rs`) once S2-001/S2-002 reorganise the teardown helpers.

---

## Centralisation / SSOT

- **ABI symbols** — all references resolve through `axle_common::abi`
  (`symbol::*` or `fn_name::*` via the resolver); **no hand-typed runtime
  literals** in the folder. CONV-005 satisfied. *But* the two access
  styles coexist inconsistently — **S3-001**; converge on the resolver.
- **LLVM labels** — every label is a `labels::LL_*` constant; **no inline
  `format!`**. CONV-006 satisfied.
- **Thresholds** — `arena_inline.rs:246-247` reads `symbol::ARENA_ALIGN`;
  `array_free.rs:29` reads `axle_common::limits::ARRAY_LEN_OFFSET`;
  `free.rs` huge/libc split reads the sema-stamped `free_size`. No local
  copies of `STACK_ALLOC_BYTES_MAX` / `HUGE_PAGE_MIN_BYTES` /
  `ARRAY_HEADER_SIZE` — the tier thresholds correctly stay in sema
  (`alloc_routing`), codegen reads the stamped variant/field. CONV-007
  satisfied. **Caveat:** the **header-size accounting** for huge `munmap`
  is the one place where a constant (`ARRAY_HEADER_SIZE`) is implicitly
  *omitted* rather than referenced — **S1-003**.
- **Diagnostics** — all errors go through `error::msg::*` factories
  (`internal_err`, `unsupported`); no inline `format!` at a diagnostic
  site. CONV-008/009 satisfied.
- **HIR-stamped facts read, not re-derived** — `needs_zero_init` reads
  `hir.requires_zero_init` (`heap.rs:206-208`), `class_id` read off the
  variant (`refcount.rs:56`), `free_size`/`has_header` off `DropArray`
  (`free.rs:88`), `element_cleanup` off `FreeArray` (`array_free.rs:41`).
  CONV-001 respected — with the one borderline base-chain walk (**S3-002**).
- **Runtime calls** — all via `RuntimeCall` builder + idempotent
  `declare_runtime_fn` (arena globals lazily created once, `arena_inline.rs:81-105`).
  Matches `allocator-routing.md:135-140`.

---

## Synthèse priorisée

| # | Sév | Fichier:ligne | Une ligne | Action |
|---|---|---|---|---|
| S1-001 | 🔴 | `array_free.rs:62-69` (+`free.rs:33`) | `FreeArray`/`Free` buffer-free is libc-only → mismatched-free on a huge element-bearing array | Tier-aware `emit_buffer_free(base, free_size)`; **(à confirmer)** sema can stamp Huge on element arrays |
| S1-002 | 🔴 | `array_free.rs:229-233` | loop counter `build_alloca` not in entry block → stack overflow if `FreeArray` is in a loop | use `build_entry_alloca` (or phi counter) |
| S1-003 | 🔴 | `free.rs:88-109` | huge `munmap` size excludes the 16-B header while base is header-adjusted → partial unmap / page leak | reconcile alloc size vs `free_size`; add `ARRAY_HEADER_SIZE` when `has_header`; **(à confirmer)** runtime+sema |
| S2-001 | 🟠 | `free.rs` + `array_free.rs` | 3 teardown variants, none does tier-correct free *and* element cleanup | unify buffer-free; give `FreeArray` the `free_size` discriminator |
| S2-002 | 🟠 | `refcount.rs:67` / `array_free.rs:80` / `transitions.rs:132` | refcount-dec-drop diamond duplicated 2×+1 → double-free/leak drift risk | extract `emit_refcount_dec_with_drop` |
| S3-001 | 🟡 | `transitions.rs:104`, `heap.rs:179` … | `symbol::*` direct vs `resolve_runtime(fn_name::*)` mixed → latent free-mismatch channel | converge on the resolver |
| S3-002 | 🟡 | `heap.rs:233-245` | codegen walks base-class chain to resolve inherited ctor | stamp `effective_ctor` in sema, read the field |
| S3-003 | 🟡 | `free.rs:22-38` | user `free(arr)` skips element cleanup for owned/shared arrays | **(à confirmer)** sema gate; reject if absent |
| S4-001 | ⚪ | `heap.rs:137`/`:276` | redundant double `is_class` check | drop one |
| S4-002 | ⚪ | `refcount.rs:97` … | `is_zero` compares to literal `1` (last-drop sentinel) | name the constant / comment at site |

**Preserved test contract:** `tests.rs` (the anti-double-free / OOM-poll
IR-structural guards) is untouched by every proposed fix — the OOM poll
ordering (`heap.rs:130-132`, `transitions.rs:94`) and the
`axle_shared_alloc`-then-`axle_has_exception` sequence remain. The
single-tier exactly-once paths (single-object heap/stack/arena/shared,
`RefcountInc/Dec`, `own↔Shared`, `Weak`) are sound as-is. The blocking
work is the **array teardown matrix** (S1-001/002/003, S2-001) — the one
region where allocator and deallocator can desynchronise by tier.

**VERDICT: BLOCKED** — 3 S1 (2 à confirmer against runtime/sema) + 2 S2 on
the array-teardown surface.
