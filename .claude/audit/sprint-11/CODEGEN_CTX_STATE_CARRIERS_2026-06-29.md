# Codegen — Context State Carriers Audit

**Date:** 2026-06-29

**Scope:** `crates/axle_codegen/src/hir_codegen/ctx/` — the codegen state
carriers and their helper surfaces:
`program_codegen.rs`, `emit_state.rs`, `cleanup_chain.rs`, `cache_api.rs`,
`cache_keys.rs`, `block_caches.rs`, `resolve.rs`, `local_index.rs`,
`llvm_helpers.rs`, `emit_fn_ctx.rs`, `runtime_attrs.rs`, `mod.rs`,
`attr/{api,mod,names}.rs`, `cleanup/{dispatch,mod,unwind_chain}.rs`.

Focus areas mandated: no HIR-fact mirrors (CONV-004), function-table
freeze discipline (CONV-027), cache-invalidation soundness, carrier
cohesion (CONV-010/011), file sizing (CONV-017), defensive programming
(CONV-020..024). No code was edited; this is a read-only consolidation
audit.

---

## Résumé

| Severity | Count | One-line |
|---|---|---|
| **S1** (corruption / memory / miscompile) | **0** | No live crash/UB/miscompile found in these files. |
| **S2** (logic / architecture) | **1** | `clear_local_load_cache` re-rolls the per-block cache enumeration by hand → silent invalidation-drift hazard (no test guard). |
| **S3** (convention / debt / oversize) | **5** | Three divergent hand-maintained cache-clear lists; zero unit tests on the cache-invalidation surface; unchecked dominance contract; broad `compile` driver inside the carrier; defensive-arithmetic inconsistency. |
| **S4** (naming / idiom) | **4** | Scalar HIR-fact snapshots on `BindingState`; magic `CAP = 64`; dead forward-compat attr API; prompt's "720 → must split" premise corrected. |

**Headline:** the carriers are in good defensive shape — freeze
discipline is enforced with a release-mode `assert!`, no `.unwrap()` /
`panic!` / `Span::dummy()` leaks into production, and the CONV-004
"mirror map" channel has genuinely been closed for per-local facts
(`current_local` reads straight off `HirLocal`). The one finding with
real teeth is a **cache-invalidation duplication** that re-opens exactly
the drift the `BlockCacheRegistry` was built to prevent. Crucially, **no
file in scope actually violates the CONV-017 450-production-line cap** —
the line counts cited in the task brief include the inline `#[cfg(test)]`
modules, which CONV-017 explicitly excludes.

---

## Findings

### S2-001 — `clear_local_load_cache` re-rolls the per-block cache enumeration by hand (invalidation-drift hazard)

`cache_api.rs:85-99` (`clear_local_load_cache`) clears, by hand:
`local_load_cache`, `heap_ptr_cache`, `heap_ptr_cache_fn`, `gep_cache`,
`gep_value_cache`, `arith_cache`, `cast_cache`, `pending_local_stores`.

`block_caches.rs:43-52` (`BlockCacheRegistry::rotate_for_new_block`)
clears the *same* set minus `heap_ptr_cache_fn` (deliberately kept,
dominator-stable). I.e.:

```
clear_local_load_cache  ==  rotate_for_new_block()  +  heap_ptr_cache_fn.clear()
```

The `block_caches.rs` module doc (lines 7-12) explicitly sells the
registry as the single enumeration point — *"centralising the enumeration
here means a new cache only has to be wired in one place"* — and backs it
with the `rotate_clears_all_per_block_caches` test (block_caches.rs:65-86)
that fails if a per-block cache is added and not wired in.

**That guarantee is false today.** `clear_local_load_cache` is a *second,
independent* hand-maintained enumeration of the per-block caches, and it
has **no test guard whatsoever**. Add a new per-block cache tomorrow, wire
it into `rotate_for_new_block` (test forces you to), and it is entirely
plausible to forget `clear_local_load_cache`. The consequence is precise
and silent: after an alias-leaking call (`clear_local_load_cache`'s only
purpose — a callee may have written through an aliased pointer or
`realloc`'d a buffer), the un-cleared cache keeps a stale SSA value, and
the next read in the same basic block hits it → **miscompile with no
diagnostic** (the exact failure mode the registry doc warns about for
block rotation).

**FIX:** route `clear_local_load_cache` through the registry so the two
share one enumeration:

```rust
pub(in crate::hir_codegen) fn clear_local_load_cache(&mut self) {
    block_caches::BlockCacheRegistry::new(&mut self.state).rotate_for_new_block();
    self.state.caches.heap_ptr_cache_fn.clear(); // the only extra: fn-scoped cache
}
```

This inherits the `rotate_clears_all_per_block_caches` guard, kills the
duplicate list, and makes the module doc's "one place" claim true.
(Behavioural note: the refactor does not touch `load_cache_block`, same as
today — sound, since the sentinel still points at the current block and
the next per-block access re-checks it.)

---

### S3-001 — Three divergent, hand-maintained cache-clear enumerations; no typed cache-category SSOT

Beyond S2-001, a *third* partial enumeration exists:
`invalidate_loads_through_buffer` (`cache_api.rs:113-118`) clears
`local_load_cache`, `gep_value_cache`, `arith_cache`,
`pending_local_stores` — and deliberately keeps the pointer caches and
`cast_cache`. So the codegen carries **three** hand-curated cache lists
that overlap but disagree:

| cache | `rotate_for_new_block` | `clear_local_load_cache` | `invalidate_loads_through_buffer` |
|---|:---:|:---:|:---:|
| local_load_cache | ✓ | ✓ | ✓ |
| heap_ptr_cache | ✓ | ✓ | — |
| heap_ptr_cache_fn | — | ✓ | — |
| gep_cache | ✓ | ✓ | — |
| gep_value_cache | ✓ | ✓ | ✓ |
| arith_cache | ✓ | ✓ | ✓ |
| cast_cache | ✓ | ✓ | — |
| pending_local_stores | ✓ | ✓ | ✓ |

Each column is correct *in intent*, but the membership is encoded three
times in three places with no shared vocabulary. This is the same drift
channel as S2-001, generalised. **FIX:** model the per-block caches as a
small set of named *categories* (e.g. `Value`, `Pointer`, `PendingStore`)
and express each operation as "clear categories {…}", so the enumeration
of *which fields* belong to a category lives once. The `BlockCacheRegistry`
is the natural home. (à confirmer that `invalidate_loads_through_buffer`
intentionally keeps `cast_cache` — the doc at `cache_api.rs:104-112` lists
only the three value caches; casts don't read memory so keeping it is
sound, but the omission is implicit, not stated.)

---

### S3-002 — The cache-invalidation surface (`cache_api.rs`, ~360 LOC) has zero unit tests

`cache_api.rs` is the single most miscompile-prone file in scope: every
method is a soundness contract about *when a cached SSA value is still
valid*. It has **no `#[cfg(test)]` module at all** (the file ends at line
360 on `record_gep`). The only direct cache test in the whole scope is
`block_caches.rs::rotate_clears_all_per_block_caches`, which checks
rotation empties the maps but exercises none of the subtle paths:
`cached_heap_ptr`'s fn-cache-before-rotate ordering, `record_gep_value`'s
`retain(existing == key)` selective invalidation, `seed_gep_value_from_load`
vs `record_gep_value` (non-invalidating vs invalidating), the
`record_pending_local_store` erase-prior path. A regression in any of
these is a silent wrong-value-reused bug caught only by the integration
corpus (if at all). **FIX:** add unit tests over a throwaway `inkwell`
module covering at minimum: store-forward hit, block-rotation miss,
alias-call clear, and the GEP-value selective invalidation.

---

### S3-003 — `record_heap_ptr_dominator_stable` trusts an unchecked dominance contract, despite having `entry_block` on hand

`cache_api.rs:317-325` inserts into **both** the per-block and the
function-scoped `heap_ptr_cache_fn`. The fn-scoped entry is returned in
*every* later basic block (`cached_heap_ptr` checks it first, before any
rotation — `cache_api.rs:279`). The method's doc (lines 302-316) states
the caller *must* guarantee the value's def site dominates every use, but
nothing enforces it. A caller that mistakenly routes a non-entry-block def
(an `if.then` / loop-body `load`) through this method instead of
`record_heap_ptr` plants a fn-scoped entry that is returned in
dominator-disjoint blocks → **use-before-def / miscompile**.

`BindingState` already carries `entry_block: Option<BasicBlock>`
(`emit_state.rs:258`). **FIX:** add a `debug_assert!` that the inserted
value's defining instruction sits in `entry_block` (or that
`entry_block` dominates it), turning the documented footgun into a
CI-caught contract — consistent with how `declare_function` hard-asserts
the freeze contract. Low cost, debug-only, closes a latent S2-class hole.

---

### S3-004 — The 3-pass `compile` driver lives inside the carrier struct's impl, broadening it

`program_codegen.rs:356-411` hosts the whole `compile` orchestration
(declare types → declare signatures → freeze → emit bodies, with the
error-accumulation policy) as a method on `ProgramCodegen`, alongside
`free_owned`-adjacent helpers, `declare_runtime_fn`, the cache helpers
(via other files), resolution (via `resolve.rs`), and LLVM-shape helpers
(via `llvm_helpers.rs`). The carrier is legitimately broad per CONV-010
(every method touches its own state), but the *driver* is a transformation
*over* the carrier (`compile(cg, hir)`-shaped), which by CONV-011 reads
more naturally as a free function / dedicated `compile.rs` module than as
an instance method. This is the same method-vs-free-function distinction
the constitution draws between `ModuleCg::freeze` (about the carrier) and
`lower(cg, expr)` (about the subject). **FIX (optional):** extract the
driver + `should_skip_body_emission` into `ctx/compile.rs` as
`pub(in …) fn run(cg, hir)`. Keeps `program_codegen.rs` to the struct
definitions + per-carrier helpers and gives the pipeline a routing-table
entry point. Not a hard violation — judgment.

---

### S3-005 — `build_local_index` drops the saturating-add guard that `DenseMap::insert` documents as load-bearing

`local_index.rs:62` sizes the index with `max_id as usize + 1`.
`DenseMap::insert` (`emit_state.rs:184-195`) goes out of its way to use
`idx.saturating_add(1)` and documents *why*: on a 32-bit host an
`id == u32::MAX` (the `LOCAL_INDEX_NONE` sentinel) would overflow `usize`.
`build_local_index` reintroduces the bare `+ 1` on the same `u32`-to-
`usize` widening. In practice `max_id` is bounded far below `u32::MAX` by
`MAX_FUNCTION_PARAMS` / size limits, so this is unreachable today — but it
is an inconsistency in the *defensive* posture between two functions that
size the same kind of vec, and the rationale comment in `DenseMap` applies
verbatim here. **FIX:** use `(max_id as usize).saturating_add(1)` for
symmetry, or add a one-line comment stating why the guard is unnecessary
here when it was necessary there.

---

### S4-001 — `BindingState` keeps scalar snapshots of immutable HIR facts (borderline CONV-004 spirit, can't drift)

`BindingState` (`emit_state.rs:208-259`) caches per-function scalars
sourced once from the HIR at `emit_body` entry:
`current_fn_uses_arena` (line 250, mirrors `HirFunction::uses_arena`),
`current_fn_is_program_entry` (line 255, from `name == fn_name::MAIN`),
`current_fp_mode` (line 222, from `f.fp_mode`), `current_class` /
`current_this`. All are reachable via `current_fn_id` →
`hir.functions[fid.0]`, exactly as `current_local` now reads `HirLocal`
fields off the HIR rather than a mirror.

These are **not** CONV-004 violations: that rule targets per-local/per-
param *maps* (`nonneg_locals`, `heap_buf_sizes`, …) whose indices can
diverge, and the watchdog `check_no_state_mirror_in_emit_state.sh`
enumerates exactly those. Single scalars snapshotted once from an
*immutable* HIR cannot drift during codegen, and at least
`current_fn_is_program_entry` has a documented rationale (avoid string
compare on the hot path; decouple from LLVM mangling). Flagged only for
consistency: now that the per-local mirrors were removed in favour of
`current_local`, `current_fn_uses_arena` (a pure re-read of a field) is
the odd one out — it could be a `cg.current_fn_uses_arena()` method
reading the field, keeping the "read the stamp, don't snapshot it"
discipline uniform. **No action required**; documentation-of-intent
suffices.

### S4-002 — Magic `CAP = 64` in `BlockCaches::default`

`emit_state.rs:405` pre-sizes every per-function cache to `const CAP:
usize = 64`. It is a local perf-tuning constant with a good rationale
comment (avoid the first grow+rehash). Not shared, so not an SSOT
concern — but it is a bare tuning knob. **FIX (optional):** name it for
what it is (e.g. `CACHE_PRESIZE_BUCKETS`) so the intent reads at the use
site; leave it local.

### S4-003 — Three permanently-dead attribute API functions behind `#[allow(dead_code)]`

`attr/api.rs`: `add_param_dereferenceable` (line 150),
`add_call_enum` (line 189), `add_call_return_enum` (line 208) are each
`#[allow(dead_code)]` with a "forward-compat surface" justification. The
justification is per-item (good — a falling-out-of-use sibling still
warns), but three exported functions with no call site is YAGNI surface:
they are unverified against real call patterns and add maintenance weight.
**FIX (optional):** drop them until a caller exists; `git` is the
forward-compat archive. `add_param_dereferenceable` at least carries a
test (`add_param_dereferenceable_carries_the_byte_payload`), so it is the
least objectionable.

### S4-004 — Brief premise correction: none of the scoped files breaches CONV-017

The task brief lists `program_codegen 720 → MUST split`, `emit_state 483`,
`cleanup_chain 376`, `cache_api 360`. CONV-017 counts **production** lines,
excluding inline `#[cfg(test)]` modules. Actual production counts:

| file | total lines | test mod starts | production LOC | over 450? |
|---|---:|---:|---:|:---:|
| `program_codegen.rs` | 721 | 434 | **433** | no |
| `emit_state.rs` | 484 | 436 | **435** | no |
| `cleanup_chain.rs` | 377 | 273 | **272** | no |
| `cache_api.rs` | 360 | (none) | **360** | no |

`program_codegen.rs` (433) and `emit_state.rs` (435) sit just under the
cap, so they warrant *attention* (S3-004 proposes extracting the `compile`
driver to create headroom), but **there is no hard CONV-017 violation to
fix** in this scope. Reporting this honestly so the split is not done on a
false premise.

---

## Doublons

1. **(S2-001 / S3-001) Cache-clear enumerations** — the single most
   important duplication. `clear_local_load_cache` (cache_api.rs:85-99)
   ≡ `rotate_for_new_block` (block_caches.rs:43-52) + one extra line;
   `invalidate_loads_through_buffer` (cache_api.rs:113-118) is a third
   partial copy. Collapse onto the `BlockCacheRegistry`. See S2-001.

2. **Stack-depth summation helpers** — `current_cleanup_depth`
   (cleanup_chain.rs:28-35) and `current_defer_depth`
   (cleanup_chain.rs:162-164) are byte-identical in shape:
   `self.state.scopes.<stack>.iter().map(|f| f.len()).sum()`.
   `current_finally_depth` (line 229-231) is the trivial `.len()` cousin.
   Minor — a generic `fn frame_total(stack: &[Vec<_>]) -> usize` free
   helper would dedup the two `Vec<Vec<_>>` summations, but the win is
   small and the current form is readable. **S4 / informational.**

3. **`flush_pending_defers` vs `flush_pending_defers_above_depth`**
   (cleanup_chain.rs:123-156 / 169-200) share the pop-lower-restore-on-
   error body almost verbatim; the only delta is the `floor` guard. The
   unbounded variant could delegate to `_above_depth(0)` exactly as
   `emit_owned_ffi_string_frees` already delegates to
   `_above_depth(0)` (line 116) and `emit_pending_cleanups` delegates to
   `emit_cleanups_above_depth(0)` (line 21). **S4:** make
   `flush_pending_defers` a one-liner over `flush_pending_defers_above_depth(0)`
   for symmetry with its two sibling chains. (à confirmer the
   `current_block_is_terminated`-before-`floor`-check ordering is
   preserved — the `_above_depth` variant checks termination first then
   floor, identical to the unbounded one, so delegation is behaviour-
   preserving.)

4. **Attribute-attach boilerplate** — already correctly centralised in
   `attr/api.rs` (the `kind_id` lookup + `debug_assert` + create +
   attach dance lives once per attribute *position*). No duplication;
   noted as the *good* pattern other call sites should reuse.

---

## Fichiers trop longs / découpage

No hard CONV-017 breach in scope (see S4-004 for the production-LOC
table). Discretionary observations:

- **`program_codegen.rs` (433 prod LOC)** — under cap but the broadest
  file: it defines `ArenaGlobals`, `ModuleCg` (+ its freeze/declare
  methods), `ProgramCodegen` (+ ~10 helper methods), the 3-pass `compile`
  driver, and `should_skip_body_emission`. The cohesion is acceptable
  (all about program-wide carrier state), but extracting the `compile`
  driver (lines 356-432) into `ctx/compile.rs` would (a) give the
  pipeline a clear `compile::run(cg, hir)` entry point, (b) move the
  transformation-over-carrier logic out of the carrier's own impl per
  CONV-011, and (c) create comfortable headroom under the cap. See
  S3-004. **Recommended, not required.**

- **`emit_state.rs` (435 prod LOC)** — under cap but dense: it holds the
  `DenseMap<T>` generic container, four side-table types (`LoopContext`,
  `Cleanup`, `HeapPtrSlot`, `TryScope` + its `store_and_branch` impl), and
  the three thematic sub-structs (`BindingState`, `ScopeStacks`,
  `BlockCaches`) + `EmitState`. If it ever needs to grow, the natural
  fault line is to move `DenseMap<T>` (lines 155-203, a reusable container
  with its own tests) into `ctx/dense_map.rs`. **Watch, not act.**

- **`cache_api.rs` (360 prod LOC)** — under cap and genuinely cohesive
  (one responsibility: the cache read/record/invalidate surface). Do not
  split; **do** add tests (S3-002).

- **`cleanup_chain.rs` (272 prod LOC)**, **`resolve.rs` (154)**,
  **`llvm_helpers.rs` (221)**, **`local_index.rs` (70)**, the `attr/` and
  `cleanup/` trees — all comfortably sized and single-responsibility.
  No action.

---

## Centralisation / SSOT

The carriers are exemplary on SSOT and largely set the standard the rest
of codegen is measured against:

- **ABI symbols** routed through `axle_common::abi::symbol::*`
  (`STRING_FREE` at cleanup_chain.rs:95, `MUTEX_UNLOCK` at
  cleanup/dispatch.rs:29) — CONV-005 clean. No inline `__axle_*` literals.
- **LLVM labels** through `crate::labels::*` (`LL_FFI_STR_PTR`,
  `LL_FFI_STR_FREE_CALL` at cleanup_chain.rs:91/99; `LL_SYNC_CALL` at
  cleanup/dispatch.rs:31) — CONV-006 clean.
- **Attribute names** centralised in `attr/names.rs` — every
  `get_named_enum_kind_id` argument is a named constant, so a typo fails
  to compile rather than silently producing `kind == 0`. Exemplary.
- **`PTR_ALIGN_BYTES`** read from `axle_common::abi`
  (llvm_helpers.rs:185) rather than a local `8`. Good.
- **Resolution patterns** (`mcg.functions[id.0]`, `hir.types.get(id.0)`,
  locals/params lookup) deliberately funnelled through `resolve.rs`
  (`resolve_function`, `type_def`, `class_def`, `resolve_local`,
  `resolve_param`) with the `ctx_hint` string constants centralised — so
  the bounds-checked pattern + the diagnostic-hint spelling each live once
  (resolve.rs:21-28). Good CONV-008/SSOT hygiene.
- **`abi()`** helper (program_codegen.rs:285-287) is the documented single
  source for `AbiResolver::new(&cg.stdlib_meta)` — callers stop
  hand-typing it. Good.

Minor SSOT gaps (covered above): the **cache membership** is the one fact
that is *not* single-sourced (S2-001 / S3-001) — it is enumerated three
times. That is the SSOT defect to fix in this scope.

---

## Soundness spot-checks (verified OK — recorded for diligence)

These were examined closely for the corruption/miscompile class and found
sound; no action needed:

- **Freeze discipline (CONV-027)** — `ModuleCg::freeze` (program_codegen.rs
  :150-152) flips `frozen`; `declare_function` (138-144) guards with a
  **release-mode `assert!`** (not `debug_assert!`), so a pass-3 push
  panics in production rather than silently shifting `FunctionId.0`. The
  freeze is sequenced correctly in `compile` (after pass 2, before pass 3,
  line 394). Runtime externs and spawn thunks bypass the table by *symbol
  name* (documented at 56-83), so they cannot perturb the index. Tested by
  `test_freeze_then_declare_function_panics` and
  `test_compile_skips_native_body_preserves_following_index`. Solid.

- **`declare_runtime_fn` drift guard** (program_codegen.rs:321-338) — by
  dedup-by-name, a second site requesting a divergent signature is
  rejected with `internal_err` instead of silently handed the first
  signature. Tested (`…divergent_signature_is_rejected`). This is the
  CONV-005 name-SSOT extended to the *shape*. Good.

- **`cached_heap_ptr` ordering** (cache_api.rs:275-286) — checks the
  fn-scoped (dominator-stable) cache *before* rotating; if it misses, it
  rotates *before* reading the per-block cache. No stale per-block entry
  can be returned, and every other per-block read/record rotates first.
  Verified sound.

- **`free_owned_ffi_slot` double-free guard** (cleanup_chain.rs:82-104) —
  nulls the slot after freeing, so a second sweep of the same slot
  (multi-return body, enclosing loop break) re-reads null and no-ops; the
  guarantee does not rest on the runtime free being null-idempotent.
  Tested (`…nulls_slot_after_free`). Solid.

- **`gep_value_cache` ABA safety** (emit_state.rs:368-379, cache_keys.rs
  :37-43) — raw `LLVMValueRef as u64` keys are sound because the cache is
  block-scoped and flushed on every rotation, and the only
  `erase_from_basic_block` on this path touches pending *stores*, never
  the GEP pointers keyed here. Documented; verified.

- **`emit_finallies_above_depth` detach/reattach** (cleanup_chain.rs
  :250-270) — `split_off(floor)` detaches frames during emission so a
  `return`/`throw` *inside* a finally body cannot re-enter the same frame
  (prevents unbounded recursion on `try { return } finally { return }`);
  re-attached after. The `current_block_is_terminated` guard gives the
  documented "abrupt finally supersedes the in-flight transfer" semantics.
  Sound.

- **`local_index` / `current_local` (CONV-004)** — `local_index` stores
  *offsets* into `f.locals`, never a copy of a stamped field;
  `current_local` returns a borrow straight off
  `hir.functions[..].locals` (local_index.rs:35-46). This is the genuine
  closure of the per-local mirror-map drift channel. Compliant.

- **No panic-family / unwrap / dummy-span in production** — the only
  `assert!` is the sanctioned freeze guard (CONV-027); `debug_assert!`
  appears only in invariant harnesses (`ScopeStacks::assert_clean`,
  `attr/api.rs` kind-id checks). `.expect()` / `Span::dummy()` appear
  exclusively inside `#[cfg(test)]`. CONV-021/023/024 clean.

- **`EmitFnCtx` Drop safety** (emit_fn_ctx.rs:50-67) — Drop performs only
  the panic-free `EmitState::default()` reset; the leak `debug_assert`s
  are deliberately kept out of Drop (panic-in-unwind would abort and mask
  the original error) and run only from the non-unwinding `new` pre-check
  and the `emit_body` success tail. Correct reasoning, well-documented.

---

## Synthèse priorisée

**Fix now (soundness):**
1. **S2-001** — collapse `clear_local_load_cache` onto
   `BlockCacheRegistry::rotate_for_new_block()` + the single
   `heap_ptr_cache_fn.clear()`. Removes the untested duplicate cache
   enumeration and makes the registry's "one place" guarantee real. This
   is the one finding that can become a silent miscompile.

**Fix soon (debt / hardening):**
2. **S3-001** — give the per-block caches named *categories* so the three
   clear-operations (`rotate`, `clear_local_load`, `invalidate_through_buffer`)
   reference one membership table instead of three hand-curated lists.
3. **S3-002** — add unit tests to `cache_api.rs` (store-forward hit,
   block-rotation miss, alias-call clear, GEP-value selective
   invalidation). It is the highest-miscompile-risk file with zero direct
   coverage.
4. **S3-003** — add a debug-only dominance `assert!` to
   `record_heap_ptr_dominator_stable` using the already-present
   `entry_block`, turning an unchecked caller contract into a CI-caught
   one.

**Discretionary (cohesion / consistency):**
5. **S3-004** — extract the 3-pass `compile` driver into `ctx/compile.rs`
   (CONV-011 alignment + headroom under the 450 cap).
6. **S3-005 / Doublons #2,#3** — minor symmetry cleanups
   (`saturating_add` in `build_local_index`; `flush_pending_defers`
   delegating to `_above_depth(0)`; shared `frame_total` summation).

**No action / corrections:**
7. **S4-004** — no file in scope violates CONV-017 once test modules are
   excluded; do not split on the raw-line-count premise.
8. **S4-001** — the `BindingState` scalar snapshots are not CONV-004
   violations (immutable HIR, single source via `current_fn_id`); leave as
   documented perf caches.
9. **S4-002/003** — name `CAP`, and optionally retire the three dead
   forward-compat attr API fns.

**Overall verdict:** these carriers are among the healthiest code in the
codegen — freeze/Drop/double-free invariants are enforced and tested, SSOT
is exemplary, and the CONV-004 mirror channel is genuinely closed. The
single actionable soundness item is the cache-clear duplication (S2-001);
everything else is debt-reduction and consistency.
