# Axle — open-work ledger

Single source of truth for work still open across the compiler.
Closed items live in `git log`. Consolidates the seven
previously-scattered audit / roadmap docs.

---

## 0. ACTIVE WORKLIST — UAF / leak teardown blockers (in progress)

Decomposition of the remaining audit reliquat (L-2 / L-3 / L-4 / L-5)
into atomic, individually-validated blockers. Attack order = safest
first. Every step's merge gate is the anti-double-free tripwires
(`cargo test -p axle_cli --test integration` compiles+runs the whole
corpus; a double-free shows as exit `None`/SIGSEGV).

**B1 — ABI `HUGE_FREE` const — ✅ LANDED.** Add
`symbol::HUGE_FREE = "__axle_runtime_huge_free"` (`axle_common/src/abi/symbol.rs`),
`fn_name::HUGE_FREE = "huge_free"` (`fn_name.rs`), register in
`axle_codegen/src/abi_resolver.rs` (mirror `HUGE_ALLOC`). Runtime fn
already exists (`axle_runtime/src/memory.rs:263`, self-routes munmap vs
free on `size >= HUGE_THRESHOLD`). No behaviour change alone.

**B2 — Heap array-local teardown — ✅ LANDED (closes L-4 real scope: ALL
heap array locals were leaking).** `HirStmtKind::DropArray { ptr,
has_header, free_size }` + `strategy::classify_array_buffer_init` (reuses
the pure tier classifiers) + the explicit-free collector. Registered in
`handle_stmt` with every anti-double-free skip (origin-collapse /
moved_out / explicit-free / return-referenced); codegen
`free::lower_drop_array` frees `ptr` or `ptr-16` (header) via
`libc::free` (libc tier) or `__axle_runtime_huge_free(base, size)` (huge
mmap, exact size = `count*storage [+16]`). Tripwires:
`array_local_{freed_loop,huge_munmap,aliased_one_free}.axle`. Full corpus
(incl. stdlib `malloc` buffers) compiles+runs clean. Reference data:
- *Two layouts* (free base differs): `ArrayRepeat` (`T[N](v)`) → alloc
  `count*elem`, NO header, base = `ptr`. `MallocArray` (`malloc<T>(n)`)
  → alloc `ARRAY_HEADER_SIZE(16) + count*elem`, base = `ptr - 16`
  (`ARRAY_CAP_OFFSET`, `axle_common::limits`).
- *Tier MUST be computed in phase 3* (drop_insertion) to exclude
  `StackAlloca` (freeing an alloca crashes). Reuse the pure classifiers
  `strategy::decide_array_repeat(value,count,uninit_ok)` /
  `decide_malloc_array(m)` (`hir_analyses/alloc_routing/strategy.rs`,
  currently `pub(super)` → widen to `pub(crate)`). An `ArrayRepeat` HIR
  node can still be routed `StackAlloca` in phase 5 → if so, do NOT
  register.
- *Huge byte_size* = `count * HirType::storage_size_bytes(elem)` (+16
  for `MallocArray`). `count` from `const_count(init)`/`static_buf_count`
  (huge only fires on constant N, so always present). `storage_size_bytes`
  is the shared SSOT (`axle_hir/src/ty/classify.rs`, Bool→1/Char→4).
- *Anti-double-free skips to reuse*: `owned_origins`/`is_alias` (origin
  collapse for `let b = a`), `moved_out` (arg/field-store/spawn),
  return-referenced filter, `transition_consumed`, AND a NEW collector
  for **explicit `free(local)`** — `handle_stmt` does NOT handle
  `HirStmtKind::Free`, so registering an explicitly-freed local would
  double-free. Collect `HirStmtKind::Free(Local(id))` and skip.
- *Plan*: new `HirStmtKind::DropArray { ptr, has_header: bool,
  free_size: Option<u64> }` (Some(n) → `huge_free(base,n)`; None →
  `libc_free(base)`). Register HeapOwned locals whose init is
  ArrayRepeat/MallocArray with a heap tier, with all skips. Emit in
  `emit_dec`. Codegen `lower_drop_array`: base = `has_header ? ptr-16 :
  ptr`; dispatch huge/libc. Needs B1.

**B3 — `Weak<T>` (L-5) — ✅ FULLY LANDED (closes L-5).** Frontend done:
`HirType::HeapWeak` (pointer like `HeapShared`), `HirExprKind::{Downgrade,
UpgradeWeak, WeakDec}`, dispatch `Shared.downgrade` / `Weak.upgrade`
(`method.rs` + `weak_call.rs`), `Weak<T>` annotation resolution
(`WEAK_TYPE_NAME`), codegen (`transitions::emit_{downgrade,upgrade,
weak_dec}`), and the scope-exit drops (a `HeapWeak` local → `WeakDec`; a
`Nullable<HeapShared>` upgrade result → null-safe `RefcountDec`). Tripwires
`weak_upgrade_{live,after_drop_null}.axle` (downgrade→upgrade→42;
upgrade-after-last-strong-drop → null, no use-after-free). Full corpus
green. *Original notes (now done):*
*Done:* `axle_runtime/src/refcount.rs` now carries the weak half (Arc
model — implicit weak, payload dropped at strong==0, block freed at
weak==0) with `axle_shared_downgrade` / `axle_weak_decrement` /
`axle_weak_upgrade`. Zero ABI cost: `strong`/`weak` are `AtomicU32` so
the header stays 16 bytes / 16-aligned (codegen sees only `sizeof(T)`).
7 unit tests; full corpus (Shared) unchanged. ABI consts + resolver
mappings landed. *Frontend remaining (mechanical but ~39 sites):*
(1) `HirType::HeapWeak(Box<HirType>)` — a pointer like `HeapShared`, so
most of the ~39 `HeapShared` match sites just gain a `| HeapWeak(_)` arm
(type-mapper → ptr, `peel_class_id`, `storage_*`, assignability, pretty);
the ones that DIFFER are the drop. (2) `HirExprKind::{Downgrade,
UpgradeWeak, WeakDec}` + visitors + codegen (downgrade →
`axle_shared_downgrade`, upgrade → `axle_weak_upgrade` returning
`Nullable<HeapShared<T>>`, weak-dec → `axle_weak_decrement`).
(3) Sema dispatch in `method.rs::shared_transition_call` (add a
`"downgrade"` arm) + a `Weak.upgrade` entry (`name == "Weak"`), mirroring
the `wrap`/`try_unwrap` pattern exactly. (4) drop_insertion: a `HeapWeak`
local → `WeakDec`; an upgrade's `Nullable<HeapShared<T>>` local →
`RefcountDec` (null-safe: `axle_refcount_decrement(null)` is a no-op).
(5) samples: cycle-break (one Weak edge → no leak), upgrade-live → usable
Shared, upgrade-after-last-strong-drop → null. The OLD spec text:

**B3 — `Weak<T>` (L-5) [original notes].** Header `[strong|weak|size]` 16→24
(`axle_runtime/src/refcount.rs`, `HEADER_SIZE` is the sole knob —
codegen passes only `sizeof(T)`, never hardcodes 16, so the bump is
codegen-transparent). Add `axle_weak_increment/decrement`,
`axle_downgrade`, `axle_upgrade`; the strong→0 path (`emit_dec_with_drop`,
`alloc/refcount.rs`) keeps running the dtor at strong==0 but frees the
BLOCK only when weak==0. New `HirType::HeapWeak`, `HirExprKind::Downgrade
/Upgrade`; sema dispatch mirrors `shared_transition_call`
(`method.rs:187`); codegen mirrors `transitions.rs`. Isolated from the
array/free paths.

**B4 — Handle-class drop (L-2, e.g. HashMap) — RISKIEST, do last.** A
handle is an `i64` (`HirType::User(id)`, `id ∈ stdlib_handle_classes`);
`let m2 = m` copies the i64 → aliasing, naive per-local delete
double-frees. AND no `__dtor`/`_delete` is synthesised for handle
classes today. Needs a single-owner analysis for `i64` handle locals
(move semantics or an origin map) + a registered teardown shim. Defer
until B2's alias machinery is proven.

### 0.1 — Sprint-02 reconciliation (2026-06-08): surviving soundness findings

The sprint-02 audits were reconciled against current code (obsolete ones
deleted/trimmed). Three soundness findings survive and are the priority work
(see the master plan `/home/matteo/.claude/plans/scalable-floating-fox.md`,
Phase B):

- **B-S1 — double-free on heap-array reassignment (soundness FINDING-004) —
  ✅ LANDED (70cea0d8).** `drop_insertion` now tracks registered heap-array
  buffer locals in `owned_array_locals`; an aliasing reassignment `a = c` (RHS
  peels to another owned array local) deregisters the target's scope-exit free so
  the shared buffer is released once. Tripwire
  `memory/array_realias_no_double_free.axle`.
- **B-S2 — owned locals leaked on exception propagation (soundness FINDING-003) —
  ✅ LANDED (option (a), "sema decides, codegen reads").** Sema's `drop_insertion`
  now stamps, per `Call` expression, the owned-local scope-exit cleanups active at
  that point (LIFO drop order, the exact statements `emit_exit_decs` would emit:
  `RefcountDec` / `FreeArray` / `DropArray` / `DropOwnedObject` / `StackDtor` /
  `WeakDec`) into `HirProgram::call_site_unwind_cleanups`
  (`Walker::stamp_throwing_calls`, keyed by the call's `HirNodeId`). No `may_throw`
  dependency in sema: it stamps every call, and codegen's existing `skip_check`
  means a non-throwing call's entry is simply never read. Codegen's synthesized
  post-call unwind edge (`exceptions/post_call_check.rs`) re-emits the stamped list
  on the **no-enclosing-try** path before `emit_unwind_propagation`. Sound against
  double-free: that edge propagates OUT of the frame, so the normal-path HIR decs
  for those locals are never also reached, and the existing unwind drains
  (defers / synchronized / ffi-strings / arena) cover a disjoint set. Tripwire
  `memory/owned_locals_freed_on_propagated_throw.axle` (Shared + heap `i32[]`
  owned locals, throwing callee, no try in the frame, looped 200× so a doubled
  cleanup crashes; exit 0 proves one release each). **Remaining increments**
  (smaller, separately leak-only): (i) a *constructor* invoke that throws — not a
  `HirExprKind::Call`, so unstamped (`alloc/heap.rs::invoke_ctor` passes `None`);
  (ii) propagation to an enclosing `try` in the *same* frame (codegen's case-A
  path still drains only synchronized cleanups); (iii) a throwing call buried in a
  block-expression (stamped with the outer scope, missing inner-block locals).
  None double-free; each is a narrower leak to close next.
- **B-S3 — borrow escape residual (soundness FINDING-001) — ✅ LANDED (8387a3ed).**
  `borrow_escape.rs` now flags stores into field / array element / through a
  pointer (`escape_via` over Field/Index/Deref), not just fields. Spawn-arg
  capture is E0509's domain (`check_spawn_borrow_capture`); throwing a borrow is
  unreachable in surface syntax (exceptions are not first-class values a borrowed
  param can hold). Index/Deref store positions are likewise not expressible in
  safe surface syntax yet (class-ref dynamic arrays / raw-ptr deref), so the arms
  share the validated field path rather than a dedicated sample.

Already resolved (removed from audits): noalias-on-aliased-own gate (FINDING-002),
`.ok_or_else(internal_err)`/`let _ =` cleanup (coherence I-06/I-09), BUG-008
(by-value field write rejected in sema), BUG-015 (`fptosi.sat`). The architecture
convergence (3 pass mechanisms → one `HirPass` registry; CONV-037..045 into
CONVENTIONS.md), bounded perf wins (struct/tuple `insertvalue`; `runtime_attrs`
for refcount/mutex/now/exit; O-level differentiation; hierarchical TBAA — overlaps
§6.3/§6.4), the doc truth pass, and the async/IO greenfield are the
later phases of the same plan.

---

## Table of contents

1. [Context & ground rules](#1-context--ground-rules)
2. [Open runtime bugs](#2-open-runtime-bugs)
3. [Native → Axle migration (strategic)](#3-native--axle-migration-strategic)
4. [Stdlib & runtime hardening](#4-stdlib--runtime-hardening)
5. [Sema work](#5-sema-work)
6. [Codegen work](#6-codegen-work)
7. [LSP Phase 5](#7-lsp-phase-5)
8. [SIMD Phase 3 + follow-up](#8-simd-phase-3--follow-up)
9. [CLI / tooling](#9-cli--tooling)
10. [Maintenance refactors](#10-maintenance-refactors)
11. [Stdlib redesign — open decisions](#11-stdlib-redesign--open-decisions)
12. [Resumption checklist](#12-resumption-checklist)
13. [Invariants to preserve](#13-invariants-to-preserve)
14. [Tripwires](#14-tripwires)
15. [Audit-driven strategic chantiers](#15-audit-driven-strategic-chantiers)
16. [Testing infrastructure](#16-testing-infrastructure)
17. [Documentation debt](#17-documentation-debt)
18. [Multi-language benchmark infrastructure](#18-multi-language-benchmark-infrastructure)

---

## 1. Context & ground rules

The pipeline is HIR-first: `AST → HIR (axle_sema) → LLVM IR
(axle_codegen) → binary`. Architecture and layering rules (R-01…R-08)
live in `.claude/docs/overview/pipeline.md` +
`.claude/docs/overview/crate-layout.md`.

Hard contracts that must not regress:

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **Errors sorted deterministically.** `analyze_with_opts` returns
  errors sorted by `(span.start, code)`.
- **9 cross-pass invariants pass** —
  `crates/axle_sema/tests/invariants.rs`.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation; the `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.

API surface lives in the source: `crates/axle_stdlib/axle/*.axle`
+ `crates/axle_runtime/axle/*.axle` are the user-visible
declarations. Rust-side bindings sit next door under
`native/*.rs` / `src/`. No external inventory doc — read the
code.

---

## 2. Open runtime bugs

Surface bugs surfaced by the stdlib compile_pass coverage sweep
that still need investigation or are dependent on bigger fixes:

- **`process::argAt` — possible SIGSEGV.** A defensive null-check
  on the `out: *mut AxleString` parameter landed in `8c713994`.
  If the segfault persists, root cause is deeper — codegen-side
  stack-slot alignment for the out-param, or interaction with
  `_err`. Re-test under the new null-check; escalate as a codegen
  bug if still firing.

- **`ThreadPoolExecutor` — sema wiring landed, dispatch still
  missing.** `stdlib_meta.bin` carries `interface` declarations
  (`1829d0a0`) and sema synthesises them on demand via
  `stdlib_class::synthesize_interface` (`6180bd74`,
  `lower_type_ref` falls back to `find_interface_any_module`
  when `User(name)` isn't a class). The conservative skip in
  `synthesize_module_namespace` was relaxed to allow interface
  refs through. Remaining work: validate
  `class X implements Y` conformance against the synthesised
  interface methods, and wire the actual `Runnable` callback
  ABI for `execute(task: Runnable)` — both gated on lambdas
  (§3.5).

- **`axle_mutex_destroy` codegen cabling missing.** Runtime FFI
  + `HirStmtKind::MutexDestroy` variant + codegen lowering all
  exist ; the cleanup-pass producer side (recognising a binding
  whose lifetime owns a mutex slot) is the open hook. No user
  surface today produces such bindings — `synchronized (lock)`
  operates on stable globals or struct fields, so the runtime
  registry doesn't grow under current programs. Will require
  wiring once a stdlib `Mutex<T>` user API lands.

- **Exception payload heap cleanup for subclass layouts > base
  size (sprint-01 MEMORY G-01).** Today every native throw shares
  one thread-local 24-byte placeholder ; once user-subclass
  exceptions carry their own fields (gated on field-inheritance,
  §11.4), each throw allocates a layout-matched instance via
  `libc::malloc` that must be freed at `axle_take_exception` /
  unhandled-handoff time. Track lifetime through the same
  ownership infra above.

- **Compound assignment `x OP= <call>` on a freshly-initialised
  local drops the init store (miscompile).** For
  `let mut x : f64 = 9.0; x /= three();` (any compound op whose RHS
  is a non-foldable call later inlined to a constant), codegen emits
  the `x` alloca and the compound `load x → op → store x` but **omits
  the `store 9.0` initialiser**, so the load reads uninitialised
  memory and the result is garbage. Verified pre-existing (reproduces
  with the float-div guard reverted, and on the inline `build_float_*`
  path) — independent of the Phase-1 float-div work. The explicit form
  `x = x / three()` folds correctly; only the compound (`/=`, `+=`, …)
  path is affected, pointing at the store-forwarding / DSE bookkeeping
  in `assignment::{compound, track_pending_store_for_dse,
  record_gep_store_forwarding}` wrongly killing the init store across
  the `let`→compound boundary when the RHS is a call. Minimal repro:
  `fn three():f64{return 3.0;} fn main():i32{ let mut x:f64=9.0; x/=three(); if (x!=3.0){return 2;} return 0; }` → exits 2.
- **Vector `Div` / `Mod` has no divisor-zero guard.**
  `ops::arith::arith_vector` lowers a `Vec`-typed `ArithBinary(Div|Mod)`
  to a bare `fdiv` / `sdiv` over `<N x T>` with no per-lane guard, while
  the scalar paths now trap on a zero divisor (`arith_float` /
  `arith_int`). An explicit user `v1 / v2` with a zero lane produces
  `±Inf` (float) or **poison/UB** (integer), unlike the scalar
  equivalent. `auto_vectorize` never reaches this (it excludes `Div`),
  so the gap is confined to hand-written SIMD operator expressions.
  Pre-existing — the Phase-1 div-by-zero work only surfaced the
  inconsistency. Resolution needs a design call: a per-lane
  `icmp`-reduce guard, a sema E-error rejecting unguarded vector `/`/`%`,
  or a documented "SIMD division is IEEE / unchecked" decision.

- **`axle_lsp` hover on inlined identifiers** — mitigation in
  place : LSP disables `inline_trivial` via
  `AnalyzeOptions::with_inline_trivial(false)`. Tripwire if the
  toggle is removed.
- **`axle_stdlib::handles::with_or_default` race window** —
  closure read while another thread frees the handle. Investigate
  during §16.1 concurrency-fixture sprint.
- **`#[axle_native]` proc-macro panic-cross-FFI = UB** — if a
  native fn panics, unwinding crosses the C ABI. Covered as a
  by-product of the syscall layer chantier (§3.4) which routes
  every native fn through a `Result`-returning shim.
- **Cross-platform codegen (Windows MSVC vs Linux ELF vs macOS
  Mach-O)** — tests thin ; gated on CI matrix expansion.

---

## 3. Native → Axle migration (strategic)

The runtime-stability review framed the right line of partition:
**native = OS boundary, Axle = data structures and logic**. Today
native has overshot — collections, StringBuilder, even some
pure-algo modules (checksum, version) live in Rust. The strategic
chantier is bringing those back inside Axle's memory model
(escape analysis, arena, refcount, deterministic free). It is
gated on language extensions that don't exist yet.

### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works;
  dynamic-size buffers + grow + memcpy need `axle_arena_allocate`
  / `axle_heap_alloc` callable from `.axle` source, with pointer
  arithmetic primitives.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
- **Heap array-local teardown — the real scope of audit L-4 (OPEN,
  soundness-critical).** Exploration corrected the audit: the leak is
  **not** huge-only. `promote_array_size` (`hir_builder/stmt/var_decl`)
  rewrites every heap-backed array local — `let a : T[N] = T[N](v)`
  (`ArrayRepeat`) AND `let a : T[] = malloc<T>(n)` (`MallocArray`),
  every tier — to type `HeapOwned<T>`. So `drop_insertion` never matches
  `is_heap_array` (`Array{Dynamic}`) on them and **all heap array locals
  leak** (libc *and* huge). Two complications make a correct fix the
  unified tier+alias-aware teardown the audit describes, not a small
  patch:
  - **Two layouts.** `ArrayRepeat` allocates `count*elem` with **no**
    header (free base = `ptr`); `MallocArray` writes a 16-byte
    `[capacity|length]` header (free base = `ptr - 16`,
    `ARRAY_CAP_OFFSET`). The free site must know which.
  - **Tier ordering.** The libc-vs-huge tier (`HirAllocStrategy`) is
    stamped by `alloc_routing` in phase 5, *after* `drop_insertion`
    (phase 3). The exact huge byte-size is `static_buf_count * elem_size`
    (+16 for `MallocArray`); `static_buf_count` is on `HirLocal` (Some
    only for constant N — and huge only fires on constant N, so it is
    always present where needed). Freeing an mmap'd huge buffer with
    `libc::free` is the deallocator-mismatch UB; it needs
    `__axle_runtime_huge_free(base, size)` (which self-routes munmap vs
    free). No `HUGE_FREE` ABI const exists yet.
  - **Alias/escape.** Registering these locals must reuse the existing
    `owned_origins`/`is_alias` collapse (for `let b = a`), `moved_out`,
    return-referenced, and `transition_consumed` skips — the same bar
    `is_heap_array` already passes. A naive free double-frees (cf. L-3,
    `match_nested_struct.axle`). This is the genuine L effort; do it on
    a fresh budget with the anti-double-free tripwires as the merge gate.
- **`unsafe` is a real semantic gate (landed).** `unsafe { … }` now
  carries an AST marker and a sema scope (`FunctionCtx::unsafe_depth`):
  raw-pointer dereference and `i64 ↔ ptr<T>` casts are rejected outside
  it with **E0707**, and the whole stdlib surface was migrated so every
  raw cast sits inside `unsafe` or a safe bridge
  (`text::bytesToString` / `bufferAddr`, `io::asStream` / `streamHandle`).
  Enforced by `tools/check_no_raw_ptr_outside_unsafe.sh`. Closes the
  surface audit's U-001/U-002.
- **`own ↔ Shared<T>` transitions emitted (landed — closes U-003).**
  `emit_share_owned` / `emit_try_unwrap` now emit real IR
  (`axle_codegen::…::alloc::transitions`): `wrap` = `axle_shared_alloc`
  + memcpy + `libc::free` of the source; `try_unwrap` = speculative
  `axle_refcount_decrement` diamond (unique → malloc + memcpy +
  `axle_shared_free` → `Some`; contended → `None`, no restore-inc).
  Both transitions consume their operand: the flow lattice marks it
  `Consumed` and `drop_insertion` excludes it from scope-exit cleanup,
  and escape (stack + arena) pins the `wrap` operand to a real libc
  allocation so the `free` is valid. Verified end-to-end by
  `tests/samples/compile_pass/memory/shared_wrap_try_unwrap.axle`.
- *Remaining surface-safety follow-ups:* (a) a named bounds-checked
  `Buffer` resource over `u8[]`; (b) induction-range bounds-check
  elision for dynamic `T[]` (parity with raw `unsafe` on provable
  loops). (c) **The `Shared.try_unwrap` recovery scope-exit cleanup is
  landed (closes audit L-1).** `drop_insertion` registers the recovered
  `Nullable<own T>` (init `TryUnwrapShared`) and emits a null-guarded
  `DropOwnedObject` (dtor-then-`libc::free`), excluding it when it is
  returned / moved out / re-wrapped (return-referenced + `moved_out` +
  `transition_consumed` skips) so the free is the sole release. Verified
  by `tests/samples/compile_pass/memory/try_unwrap_loop_no_double_free.axle`.
  A `HeapAlloc`-inited `own T` reaching scope exit has by definition
  escaped (else stack-promoted), so its consumer frees it — it is not
  registered here.
- **Handle-class teardown (stdlib `HashMap` local) — CLOSED (audit L-2).**
  `hir_builder::synth_dtor` synthesises a field-freeing destructor for
  every class that owns heap fields (`T[]` / `Shared<U>`) with no explicit
  `~Class()`, **including the stdlib `HashMap`** (its `meta` / `keys` /
  `values` are dynamic arrays, so a `HashMap::__dtor` is synthesised and
  registered in `TypeIndices::destructors`). A field-bearing stdlib class
  whose methods are all `native` is still classified handle-only by
  `stdlib_class::synthesize`, **but `new HashMap<K,V>()` no longer lowers
  to an opaque `stdlib_handle_new`** — escape analysis stack-promotes the
  non-escaping local to `StackAlloc(HashMap)`, and `drop_insertion`'s
  `stack_alloc_class_with_dtor` registers it for a scope-exit `StackDtor`.
  Codegen's `lower_stack_dtor` invokes `HashMap::__dtor`, which `FreeArray`s
  the three buffers; the struct itself is stack-reclaimed. Verified by
  `tests/samples/compile_pass/memory/hashmap_scope_exit_dtor_once.axle`
  (40 rounds × 50 inserts with rehash, exit 0 = one release per scope exit
  under the compile-and-run corpus) and the existing
  `stdlib/collections/hashmap_*.axle` corpus. The escape/move side (gate
  #6) holds too: a `HashMap` returned from a function stays a `HeapAlloc`
  with no teardown before the return (its source moved it out), so the
  caller — not the callee — owns it.
  - **`HeapOwned<class>` object received from a function `Call` and then
    *used* — CLOSED.** `let m = make(); m.get(1);` (where `make()` returns
    an owned `HashMap` / object) is now torn down at scope exit. Two pieces
    landed together: (1) `collect_moved_out` is move/borrow-aware — an
    argument counts as moved only when the callee's parameter is `own`
    (`OwnershipKind::retains_argument`, resolved through the escape pass's
    `build_lookup_tables`), so a borrowed method receiver (`m.get(1)`) no
    longer marks `m` moved; (2) `handle_stmt` registers a `Call`-inited
    `HeapOwned<class>` local for a scope-exit `DropOwnedObject`, gated by a
    new `returns_fresh` analysis (`returns_owned_fresh[fid]`) so it fires
    **only** when the callee provably returns a freshly-allocated owned
    object on every path — never a returned alias (`return this` builder
    chaining, a returned parameter), which would double-free (or
    `libc::free` a stack-promoted receiver). Reusing the existing
    `moved_out` / `explicit_freed` / return-referenced skips keeps the free
    the sole release. A latent `drop_insertion` weakness surfaced and was
    fixed in passing: `rewrite_block` only recognised a *bare* `Return`/
    `Throw`/`Break`/`Continue` as a block terminator, so a body ending in a
    returning nested block (`unsafe { return … }`) had an unreachable dec
    appended after it → spurious E0009; `terminates::stmt_exits` now
    recognises a nested `Block`/`if`/`try`/`synchronized` whose every path
    returns. Verified by `tests/samples/compile_pass/memory/owned_call_result_freed_once.axle`
    and the full anti-double-free corpus.
    - **Quantified close (`tests/bench/hashmap_frankenstein`).** The bench's
      `forge()` returns an owned `HashMap`; the caller binds it
      (`let big = forge(...)`) and *uses* it (`probe(big, …)` /
      `big.size()`). Before, `big` landed in `moved_out` and leaked; the
      `-O3` LLVM IR showed **10 allocations (9 `malloc` + 1 `calloc`)
      against only 6 `free`s**, ~94 MiB excess RSS (Axle 138 MiB vs the
      algorithmically-identical Rust 44 MiB). After the fix the same IR is
      **balanced 10 allocations / 10 `free`s** — each escaping `forge` map's
      heap struct and its three buffers now pair with a free through the
      caller's `DropOwnedObject` → `HashMap::__dtor`.
- **L-3 (single-object `HeapOwned<T>` field cleanup) — CLOSED.** A
  `HeapOwned<class>` field is now released by the container's synthesised
  destructor. `synth_dtor::owned_field_cleanup` maps such a field to
  `FieldCleanup::DropObject(Option<TypeId>)`, emitting `DropOwnedObject`
  (with the field class's `__dtor`) when the inner class owns a
  destructor, else a plain `Free`. The aliasing crash a first attempt hit
  (`control_flow/match_nested_struct.axle`: `let inner = new Inner(); …
  outer.inner = inner;` — the field aliases the still-live local) is
  resolved by the **escape pass**, not a separate alias gate: when a
  `HeapOwned<class>` object value is stored into a local's field
  (`escape/arena/escape.rs::handle_assign`, `is_heap_owned_object`), the
  value is force-marked frame-escaping, so the assigned `new Inner()` stays
  a real heap allocation and the local `inner` is moved-out (no scope-exit
  `DropOwnedObject` for it — `drop_insertion`'s `moved_out` skip). Exactly
  one free fires, through the container's dtor. A second bug surfaced and
  was fixed in passing: `drop_insertion::rewrite_block` emitted the
  scope-exit drops *before* `block.result`, freeing a binding the block's
  tail value still read (use-after-free) — now the tail is hoisted into a
  temp, the drops run, then the temp is yielded (mirror of the `Return`
  POD-hoist), benefiting every stack-dtor-class + block-result case, not
  just L-3. Tripwires: `memory/owned_object_field_freed.axle` (loop,
  exit 0, one free) and the previously-crashing
  `control_flow/match_nested_struct.axle` (exit 42) both green under the
  compile-and-run corpus.
  - **Destructor / inheritance — do NOT add base-dtor chaining.** A
    subclass's layout is *flattened*: `class B extends A` stores
    `B.fields = [A's fields …, B's own …]` (with `base` set only for
    RTTI / dispatch). The synthesised dtor already frees every field in
    that flattened layout, so a `B` instance releases its inherited
    owned fields through `B::__dtor` alone. Emitting a `super`-dtor call
    to `A::__dtor` would free those same fields a second time — a
    double-free. `field.index` is likewise the real layout offset
    (it enumerates the flattened `def.fields`), not an own-only index.
    The single-object `HeapOwned<T>` field
    (`class Outer { inner : Inner }`) is now released too: see the
    closed L-3 item above (`owned_field_cleanup` →
    `FieldCleanup::DropObject`, with escape analysis keeping the assigned
    object heap-resident so the tier-aware dtor-then-free is sound).
- **`hashCode(t: T)` generic.** Without trait dispatch or
  reflection, hashing arbitrary `T` is impossible from pure Axle.
  Rust impls cheat via `Hash` impl per mono dim; Axle needs an
  equivalent (`interface Hashable { hashCode() }` with required
  implementation, or compiler-synthesised hash by mono dim).
- **`cfg`-like platform conditionals.** Cross-platform syscall
  bindings need `#[cfg(windows)]` / `#[cfg(unix)]` equivalents on
  the Axle side. Today the only path is doing platform branching
  inside a `axle_runtime::syscall` Rust wrapper.

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

### 3.3 What MIGHT migrate now (no language extension needed)

- **`std/core/ascii`, `std/core/bits`, `std/core/checks`** — pure
  bitwise / boolean algos. Currently native for no reason.
- **`std/text/checksum` (CRC32, Adler-32)** — pure integer
  arithmetic.
- **`std/text/version` (semver parse + compare)** — string +
  integer ops, no FFI need.
- **`std/text/escape` (HTML / shell / SQL escaping)** — string
  scan + replace.

Migration plan per module:
1. Pick one (start with `core/bits` — smallest).
2. Re-implement methods in `.axle` using existing primitives
   (`string.length()`, `&`, `>>`, etc).
3. Drop the `native/*.rs` file and the corresponding `#[axle_native]`
   exports.
4. Verify `build.rs::validate_coherence` reports no missing
   symbols.
5. Run the module's compile_pass sample.

### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::system::process.rs`,
`io/file.rs`, `net/socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

### 3.5 Long-term enabler: lambdas

Per remaining.md v1 estimate: ~2 weeks. Anonymous fn + closure
capture struct, `captures: Vec<LocalId>` on `HirLambda`, dedicated
`EscapeCollector` walker. Unblocks:

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `Thread.start(runnable)` + `ThreadPoolExecutor.execute(task)`
  (today UOE because the Runnable callback ABI is missing)

### 3.6 Cross-module stdlib `use` at build time (RESOLVED)

A stdlib `.axle` module can now `use` another stdlib module's free
function / `@link_name` binding and have it resolve to a real call at
the stdlib's own build pass. Two pieces made this work:

- `build.rs::prediscover_stdlib_classes` exports each module's **free
  functions** (not just classes) into the build-time metadata, and no
  longer skips class-less modules (the `ffi/libc/*` binding modules).
  `ast_type_to_shallow_ref` handles `ptr` (pervasive in libc sigs).
- `free_function::push_native_fn` pins the resolved FFI symbol as the
  synthesised extern's `link_name`, so `rewrite_stdlib_names` emits it
  verbatim instead of re-mangling under the consuming module's stem.

Payoff: `io.axle` and `text.axle::StringBuilder` `use std/ffi/libc/{fs,
mem}` and `std/text` instead of re-declaring inline bindings; the
hardcoded `@link_name("__axle_stdlib_text_*")` cross-module hacks are
gone. Only runtime symbols (`axle_panic_msg`) and `string`-typed
`strlen`/`memmove` (signatures mem doesn't expose) stay inline.

**libm dedup — resolved.** Two independent fixes were needed:

- *Own module, distinct from libc.* Stdlib FFI mangling keys on the
  module **stem** (last path segment), so stems must be globally
  unique. The libm bindings previously shared the stem `math` with
  `numeric/math.axle`. They now live at `axle/ffi/libm.axle` — libm is
  a separate library from libc, so it is a sibling of `std/ffi/libc`,
  not nested under it. The bindings dropped their `libm_` prefix
  (the `libm::` namespace already qualifies), so `numeric/math` reads
  `use std::ffi::libm;` + `libm::sqrt(...)`.
- *FFI symbol no longer pollutes the user namespace.*
  `free_function::synthesize` used to register an imported binding
  under BOTH its import name and its final FFI symbol in
  `functions_by_name`. For a `@link_name` binding that symbol is a
  bare libc name (`libm_sqrt` → `"sqrt"`), which collided with
  `numeric/math`'s own `fn sqrt` (`E0003`). The FFI-symbol dedup now
  lives in a dedicated `IdTable::synth_ffi_symbols` map, separate from
  the user-callable namespace.

`numeric/math.axle` now consumes the `libm_*` bindings through a
cross-module `use` instead of re-declaring inline `__libm_*` externs.
Verified end-to-end: `cargo build -p axle_stdlib` is green and a
program calling `Math.sqrt`/`cbrt`/`tanh` plus a direct
`libm_sqrt` import compiles, links and runs (exit 0).

### 3.7 Pure-Axle (regular/heap) stdlib classes

A field-bearing stdlib class comes in two shapes, decided in
`hir_builder::stdlib_class::synthesize`:

- **Native handle class** — methods are `native fn` (`is_native`). `new C()`
  lowers to the native factory `__axle_stdlib_<stem>_C_new`, methods to
  `__axle_stdlib_<stem>_C_<m>(handle, …)`, the instance is an `i64` handle.
  (Collections, regex, locks, …)
- **Regular heap class** — at least one method has an Axle body
  (`is_native == false`, compiled into `stdlib.bc`). Not added to
  `stdlib_handle_classes`, so the instance is a heap struct pointer; `new C()`
  runs the standard `lower_alloc` + `invoke_ctor` path, and the ctor is an
  **extern Constructor** (`register_external_ctor`) bound to the `__ctor`
  symbol `stdlib.bc` exports. Methods need no special handling —
  `synthesise_native_fn` already emits the matching mangled extern, which the
  linker resolves against the compiled body. `StringBuilder`
  (`axle/text/text.axle`) is the first such class (UTF-8 byte buffer; samples
  `stringbuilder*.axle` cover basic / typed-append / chaining / UTF-8).

Two supporting points: (a) `axle_stdlib/build.rs::rewrite_stdlib_names`
mangles a non-generic `Class::__ctor` (`::` separator) through `mangle_method`
so the extern symbol matches; (b) `stdlib_class::type_ref::lower_type_ref`
collapses a doubled `HeapOwned` — a class name already resolves to
`HeapOwned(User)`, so a metadata `HeapOwned<Class>` return type must not stack
a second wrapper (else chained calls see `Class**`).

Caveat (teardown): a raw `i64`/`ptr` buffer field is not freed by
`synth_dtor` (only `T[]`/`HeapShared`), so such a class needs an explicit
`dispose()`/`close()` — same as the native handle it replaces. Generic
regular-heap stdlib classes (collections) are not yet wired — the ctor/method
mangling would need the generic-instance path; non-generic classes
(`StringBuilder`, the `io/*` classes) are supported.

---

## 4. Stdlib & runtime hardening

### 4.1 Handles cycle of life (P1)

- **Codegen emits automatic `close()`/`release` at scope end**
  for non-escaping bindings to `Closeable` classes and to all
  handle-backed stdlib collections. Today every `new HashMap()`
  in a loop leaks structurally — the registry was killed in the
  raw-pointer migration, but bare `Box::into_raw` returns still
  require an explicit free that codegen does not emit. Extend
  the existing `defer` / cleanup mechanism to the `Closeable`
  interface.

- **Type / generation tagging on handles.** Today a handle is a
  raw `i64` pointer with no in-band tag. Wrong-`T` dispatch is
  prevented only by codegen emitting the receiver-typed FFI
  symbol. A double-`close` is silent UB. Options:
  - `struct Handle { tag: u16, generation: u16, ptr: usize }`
    packed in 64 bits — costs one mask per access, gains UAF
    detection.
  - Or a process-wide `HashSet<i64>` of live handles checked in
    `with` / `with_mut` until codegen scope-end emission lands.
  Pick one before exposing handles in user-defined classes.

### 4.2 Migration `handles::with(...)` → `with_or_*` (~125 sites)

The mechanical follow-up to the ReadWriteLock / CountDownLatch
migration in `8c713994`. Three remaining shapes:

- **~70 sites** : `handles::with(...).unwrap_or(default)` →
  `handles::with_or_default` (gain marginal, mostly cosmetic).
- **~30 sites** : `match handles::with(...) { Some(Ok)/Some(Err)/None }`
  → `with_or_raise`. Concentrated in `concurrent/{atomics,locks}.rs`.
- **~25 sites** : typed `Option<T>` → raise on `None` →
  `with_some_or_raise`.

Tracked as a single mechanical commit; not blocking.

### 4.3 Eager-format of `with_some_or_raise` diagnostic strings

Several call sites pass `&handles::diag::invalid_handle_for("X")`
as the `not_found_msg`. The `format!` runs on every call, even
on the happy path. Either pass `&str` literal where the message
is static, or make `with_some_or_raise` take a closure.

### 4.4 Exception placeholder size — CLOSED

The placeholder is now the typed `#[repr(C)] ExceptionPayload
{ message, type_id }` (16 bytes under LP64), not a magic 24-byte
buffer. Layout is locked by compile-time tripwires
(`offset_of!(message) == 0`, `offset_of!(type_id) == 8`,
`size_of == 16`) in `runtime/exception.rs`, so a reorder/repack
fails to compile instead of corrupting `e.message` reads.

### 4.5 Exception placeholder carries wrong message/code — CLOSED

`axle_native_throw` now resolves the class id by name and writes the
real C-string `message` into the payload's `message` slot, so a
`catch (IOException e)` reads the thrown message rather than the empty
string. Verified end-to-end by
`tests/samples/compile_pass/control_flow/exception_message_preserved.axle`.
Tripwire #14 ("thread-local zeroed placeholders stay sensitive") is
retained.

---

## 5. Sema work

### 5.1 Module-qualified import access (RESOLVED)

`use std::numeric::math; math::sqrt(2.0)` works: a module-form `use`
registers a namespace alias (`IdTable::module_aliases`) and
pre-synthesises every reachable free function under a qualified key
(`synthesize_module_namespace`), which the call site resolves by
flattening the `ScopedPath` chain. Both the leaf alias
(`use std::ffi::libm;` → `libm::sqrt(...)`) and a parent prefix
covering several sub-modules (`use std::ffi::libc;` →
`libc::mem::libc_malloc(...)`) resolve.

The gap that made `use std::ffi::libm;` *look* unsupported was a
module-path bug: `build.rs::walk_axle_dir` derived the path from the
**immediate parent dir only**, dropping every grandparent dir, so a
nested module's written path matched nothing. The path is now the
full relative dir chain under `axle/` (`axle/ffi/libm.axle` →
`std/ffi/libm`), so the written namespace resolves. FFI mangling is
unaffected (it keys on the stem alone).

### 5.2 `string` + `null` diagnostic polish

- `s = s + 55;` (s : string) — **rejected**. Add implicit
  `i32 → string` coercion in binop typing for `String + T`, or
  surface a hint pointing at `i32ToString`.
- `s = s + null;` (s : string) — **accepted** silently, produces
  `"null"` literal à la Java. Either document or reject in
  parallel with the `T + null` case.
- `s = null;` (s : string) — message wrong:
  `Cannot assign void? to a slot of type String` (capital S = the
  boxed class form that doesn't exist in surface syntax).
  Special-case the source-side `null`-literal type; render target
  with its surface spelling.

### 5.3 Multi-day sema features

- `consume::check` is **branch-blind**. False positive E0280 on
  `if/else` branches that each consume an `own<T>` exactly once.
  Make the flow-sensitive tracker default.
- Flow-ownership loop tracker false positives on rebind in scope.
- `spawn fn(&local, ...)` capture-borrow detection. Axle has no
  surface `&` operator today; escape analysis may need extension
  when stack-allocated args reach a thread.
- Double `await` on the same future — sema linear analysis.

### 5.4 Checked vs unchecked exception refinement

Sema accepts any `throw e` deriving from `Exception` without
distinguishing checked / unchecked. Refine E0005 to require the
`throws` clause on checked exceptions
(`IOException` / `ParseException` / `InterruptedException`
families). `RuntimeException` and descendants stay unchecked.

### 5.5 Definite-assignment check (E0502)

Source (folded) : sprint-01 sema checks audit, item C5.

Lattice-based dataflow (`Uninit` / `Init` / `MaybeInit`) over
locals to catch reads of potentially-uninitialised values across
branches. Unlocks E0502 (currently reserved but never emitted)
and is a precondition for sprint-01 F-03 (ctor-throw with uninit
fields). Touches `checks/ownership/flow/` and adds a new
`checks/definite_assignment.rs`.

### 5.6 Type-test narrowing (`is T` pattern)

Source (folded) : sprint-01 sema checks audit, item A6.

Extend the existing `null_scope` narrowing from `x != null` to
`x is T`. Requires the runtime RTTI tag (already emitted by
codegen for heap classes) and a sema-side `type_test_state` keyed
by `LocalId`. Unlocks ergonomic catch handlers and pattern
guards that currently force a cast.

### 5.7 Match exhaustiveness beyond `bool`

Source (folded) : sprint-01 sema checks audit, item C9.

The exhaustiveness checker handles `Bool` only ; extend to enums
(once enums-with-data land — PROP-045) and to sealed class
hierarchies for exhaustive catch arms. Gated on RTTI dispatch +
enum support.

### 5.8 `CallEffect` stamping on `HirCallExpr`

Source : sprint-02 sema/codegen audit (git history). Distinct
sub-item of §6.2 here, called out because it has its own analysis
pass shape.

Add `CallEffect { pure, throws, divergent, touches_arena,
tail_position }` to `HirCallExpr`, computed by a new
`analysis/call_effects.rs` pass. Codegen reads the struct instead
of re-deriving from `HirType` + may_throw + tail-position
analysis spread across 4 sites today.

### 5.9 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design (`assignability/mod.rs:82-91`).
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the native fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

### 5.10 Enum-variant match arms + match-as-expression

Two related gaps in the `match` surface:

- **Match on an enum variant is unsupported.** Axle has enums
  (a payload-less variant is worth its declaration index), but a
  variant pattern (`Kind::Chicken => …`) does not compile on an enum
  scrutinee — only the wildcard `_` arm does. Sema must resolve a
  `Path` pattern (`Enum::Variant`) against the scrutinee's enum type,
  lower each arm to an integer comparison against the variant's index,
  and reject unknown variants. This is the precondition for enum
  exhaustiveness (§5.7).
- **`match` as a value expression.** `let x = match s { … }` must bind
  the result of the match: every arm yields a value of a unified type,
  and the `match` lowers to a value (the existing `HirConditional`-style
  branch-with-result shape used by ternary / `if`-expression). Today a
  `match` is statement-position only. Plumb the arm-result type
  unification + a value-producing lowering so a `match` can appear on a
  `let`/assignment RHS or as a `return` operand.

---

## 6. Codegen work

### 6.0 Stdlib bitcode pipeline fixes — **CLOSED (May 2026)**

Phase 1 A-grade migration unblocked. Two bugs found and fixed :

1. **Bitwise / shift width mismatch.** `axle_codegen::hir_codegen::
   ops::bit` did not reconcile operand widths before emitting
   `shl` / `ashr` / `and` / `or` / `xor`. With `a : i64` and a
   small-literal RHS (typed `i32` by sema's default), codegen
   emitted `shl i64 %0, i32 6` / `and i64 %0, i32 1`. The IR text
   printer accepted it (verifier short-circuits the width
   diagnostic), but the bitcode writer encoded mismatched record
   arities and the reader rejected with `Invalid record (Producer
   / Reader LLVM 18.1.8)`. Fix : `reconcile_bitop_widths`
   (`sext` narrow→wide for `and`/`or`/`xor`) and `match_shift_width`
   (`zext` / `trunc` for shift counts).
2. **`stdlib.bc` was never linked into user binaries.** The CLI
   path `compile_hir_to_binary` called `module_to_binary_with_cpu`
   directly with the user module, never folding in
   `axle_stdlib::STDLIB_BITCODE`. So Axle-defined non-native fns
   (added by Phase 1+ migration) produced an unresolved-symbol
   error at lld time. The `link_with_stdlib` mechanism existed
   but was test-only. Fix : new `Compiler::with_extra_bitcode`
   builder method ; CLI's `make_compiler` calls it with
   `STDLIB_BITCODE` + `RUNTIME_BITCODE`. `compile_hir_to_binary`
   now `link_in_module`s every extra blob before running the
   pass pipeline.

Phase 1 modules migrated under this fix : `core/ascii`,
`text/hashing`, `text/checksum`. End-to-end smoke tests in
`tests/samples/compile_pass/stdlib/{ascii,checksum,hash_*}_axle.axle`
all green; FNV-1a / CRC32 / Adler-32 canonical vectors match
bit-for-bit.

Reproducer kept locally on a scratch branch; do not commit
broken stdlib state.

### 6.1 LLVM-EH stricte (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

Polling follow-up still open:

- `readonly` / `memory(read)` attribute on `axle_has_exception`
  to let LLVM hoist the load out of loops (blocked on inkwell
  0.6 exposing the typed `memory(read)` builder).

### 6.2 Sema → HIR enrichment (move decisions out of codegen)

The "sema decides, codegen reads" contract (CONV-001). Reconciled
2026-06-08 against the actual code — most of the original framing was
stale:

- **auto-vectorize / loop hints — DONE.** `hir_analyses/loop_unroll`
  stamps `unroll_directive` / `vectorize_hint`; codegen reads them. The
  old "`loops/auto_hint.rs` (5 matches)" file never existed.
- **nonnull on field loads / params — DONE.** `hir_analyses/load_abi_attrs`
  stamps `HirFieldExpr.load_attrs`; `param_abi_attrs` stamps
  `HirParameter.abi_attrs`. Codegen reads both.
- **`tail_position` — ✅ LANDED (2026-06-08).** `HirCallExpr.effect:
  CallEffect{tail_position}` (`axle_hir/src/expr/call_effect.rs`), stamped
  by `hir_analyses/call_effects` (projects `tail_call_sites` onto each call
  node), read by codegen at `expr/calls.rs` instead of the `HirNodeId`-keyed
  set. IR-neutral (proven by sorted-IR diff on `optimize/tre_*`); locked by
  invariant `call_effect_mirrors_tail_call_sites`.
- **`CallEffect` `pure` / `divergent` / `touches_arena` — N/A (not
  call-node facts).** These are read **per-function at declaration time**
  (keyed by the callee's `FunctionId`: `purity`→`memory`, `termination`→
  `willreturn`, `arena_usage`→arena reset), never at a `Call` node. Already
  stamped as program maps. Stamping them on the call node would be dead
  fields + a drift channel — deliberately NOT done. `throws` is likewise a
  clean per-callee chokepoint (`callee_may_throw`) whose ctor path isn't a
  `Call` node, so consolidating it buys nothing.
- **branch weights — N/A.** Codegen uses hardcoded `BranchProfile` enums
  (NullCheck / LoopContinuation / ExceptionUnwind), not HIR-derived — not a
  CONV-001 violation. A profile-driven `branch_weights` pass is future
  greenfield, not a re-derivation removal.

- **nonnull on the local-load path — ✅ LANDED (2026-06-09).**
  `HirLocal.load_nonnull` (`program/binding.rs`), stamped by
  `hir_analyses/load_abi_attrs` (extended to also walk `f.locals`), read by
  codegen's `expr/leaves/locals.rs` via `nonnull_md::attach_from_stamp`
  instead of `is_nonnull_pointer(&HirType)`. The dead type-deriving
  helpers (`nonnull_md::{attach,attach_to_load_value}`) were removed.
  IR-neutral (sorted-IR identical + `!nonnull` counts unchanged on the
  ownership/memory samples). **This closes the genuine §6.2 residual** —
  every divergeable nonnull/loop-hint fact is now sema-stamped.

**Moved to §6.3 (prerequisite for A-1):** TBAA leaf
(`optimization/metadata/tbaa.rs`), pointer alignment, and Bool/Char range
are matched on `&HirType` but are **pure total functions of the type** — no
sema decision competes, so no divergence to prevent today. They become a
real "sema decides" win only when §6.3 makes the alias class hierarchical
(per-field offsets + scoped `noalias`); at that point stamp an
`AliasClass`/`AccessMetadata` on the access nodes and thread it to
`typed_load`/`typed_store`.

### 6.3 LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS)

Three high-value annotations missing from codegen's emission path:

- **`allocsize` / `allockind` / `alloc_family` on allocators**
  (A-23). Stamp on `axle_arena_alloc_slow`, `axle_shared_alloc`,
  `huge_alloc`, `huge_calloc`, and libc-backed variants. Unlocks
  malloc-like CSE / DCE / hoist. Expected +1–3% at -O2.
- **TBAA struct hierarchy** (A-1). Today `!tbaa` is emitted as flat
  primitive classes ; promote to a hierarchy with per-field offsets
  + alignments so LLVM can disambiguate struct member load/store
  across types. Expected +4–8% on struct-of-array patterns.
- **`!align` + `!dereferenceable` on every typed load** (A-18). Add
  a centralized helper in `optimization/` that stamps both
  metadata pieces uniformly on field loads, array indexing, and
  parameter dereferences. Expected +1–2% at -O2.
- **`!alias.scope` / `!noalias` scoped metadata** (A-2). Intra-fn
  alias scope on distinct `calloc` / `arena_alloc` results so LLVM
  can vectorise loops over independent buffers without falling
  back to runtime checks. Expected +1–3% on matmul / GEMV.
- **`cold` attribute on user fns ending in an unconditional
  throw** (B-5). The runtime helpers are stamped today via the
  `runtime_attrs` catalog (`axle_unhandled_exception`,
  `__axle_throw`, `axle_native_throw`, `axle_panic_msg`).
  Remaining work : sema populates
  `HirProgram.cold_functions: HashSet<FunctionId>` for user
  fns whose body terminates in `throw`, codegen stamps via the
  same `FN_COLD` attribute name in `functions/declare.rs`.
- **`nofree` on user functions provably non-freeing** (B-7). New
  sema analysis : a function is `nofree` iff its transitive callee
  set contains no `axle_arena_reset`, no `axle_shared_free`, no
  `axle_string_free`, no `axle_mutex_destroy`. Major LICM /
  hoisting unlock once shipped.

Full LLVM-emission catalogue folded into this section (the sprint-01
snapshot it came from is retired — most of its findings had already
landed; the open long tail lives here).

### 6.4 Codegen perf (open)

Medium difficulty, real gains:

- `!alias.scope` / `!noalias` metadata on distinct calloc
  results — extends Opt A. Gain: matmul vectorisable even when
  LLVM-O2 hesitates.
- **Loop strength reduction at sema** — detect
  `(loop_var * const) + invariant`. Gain: **20-40%** on matmul /
  Pascal / GoL at -O0. ~1 day in sema.
- **Stack-promote fixed-size arrays** — extend
  `escape::promote_stack_allocations` to `HirArrayRepeat ≤ 4 KB`
  that does not escape. Gain: **20-30%** on temporary arrays.

Multi-day:

- **True mem2reg sema-side** — phi-node SSA construction at the
  header of each loop. **The** big bottleneck at -O0. Expected
  gain **2-3×** on the O0/O2 ratio.
- **Const propagation HIR-side** — propagate literals through
  locals.
- **Inline expansion non-trivial** — extend `inline_trivial` to
  2-3 statement bodies.

HIR optimisation passes (open long tail; the sprint-01 snapshot this
was folded from is retired) :

- **Dead-store elimination (DSE)** (§A.1). Suppress stores
  immediately overwritten without intervening read while
  preserving side-effecting RHS. Gain : +1–3%.
- **Cross-statement const propagation** (§A.5). Propagate
  `let x = 5; let y = x + 3` so `y` folds to `8` at sema time.
  Gain : +2–5%.
- **CSE intra-block** (§A.8) — **LANDED (pure-arith subset)**
  (`hir_passes/cse`). Within a block, a repeated non-trivial
  pure-arithmetic subexpression (`Unary`/`ArithBinary`/`BitBinary`/
  `CmpBinary` over locals/params/`this`/literals, no `Div`/`Mod`, no
  memory reads) whose operands are never written in the block is
  materialised once into a `_cse` temporary inserted before the first
  use. Sound by restriction (no trap-hoisting, value stable across the
  block); a left-single-use temp is removed by the following `dce`. Open
  follow-up: memory-read CSE behind an invalidation table, cross-block /
  dominator-based CSE (→ GVN, §A.9/A.10).
- **LICM scalar** (§B.1) — **LANDED (conservative subset)**
  (`hir_passes/licm`). A loop body's top-level `let x = <invariant pure
  arithmetic>` is hoisted into the pre-header of a `while` / `for-of`
  loop. Gated to by-value-scalar, never-reassigned bindings whose
  initialiser is a non-trapping pure-arith tree (no `Div`/`Mod`, no
  memory reads) with all operands defined outside the loop. Open
  follow-up: hoist invariant **sub-expressions** spliced out of larger
  terms (needs CSE-style expression surgery), `DoWhile`/`ForIn`, and a
  fixpoint so an invariant-`let` chain settles in one run. Gain so far:
  the common `let area = w*h` pattern.
- **Reduction recognition** (§B.15). Detect `sum`/`max`/`min`
  shaped accumulators so they can vectorise. Gain : +3–8% +
  vectorisation unlock.
- **Refcount inc/dec elision** (§C.1). Drop the pair when a local
  is provably unique-owned (no aliasing read). Gain : +2–5%.
- **Bounds-check elimination** (§D.2). Range-analyse the index ;
  drop the runtime check when proven in-range. Gain : +2–5%.
  - **Landed so far.** Static `T[N]`: provable indices `Elided`,
    else the const-`N` guard (`mem/index/gep.rs`). Dynamic `T[]` /
    `malloc<T>(n)`: a runtime guard reads the `length` from the
    `[ capacity | length ]` header at `ptr - 8` (with
    `!invariant.load` so it hoists out of loops). Const-count
    buffers (`static_buf_count`) guard against the compile-time `N`
    (LLVM-elidable). Constant AND-mask indices (`arr[i & 7]`) prove
    `[0, 8)` via `bounds::infer` regardless of `i`.
  - **Open: auto-elide the SwissTable hot loop.** The pure-Axle
    `HashMap` indexes `keys[h & this.mask]` where `this.mask` is a
    **runtime field** and `len(keys)` is a **runtime header value**;
    eliding the guard needs to prove `this.mask < len(this.keys)`,
    i.e. learn and maintain the cross-method **class invariant**
    `mask == cap - 1 ∧ len(keys) == cap` (established in the ctor /
    `rehashInto`, consumed in `get` / `put`). This requires
    symbolic/relational ranges (bounds carry a symbolic upper bound,
    not just a constant) **plus** class-invariant inference with
    mutation tracking (every reassignment of `cap`/`mask`/`keys`
    must preserve the relation, or elision is unsound → silent UB).
    Staged, soundness-critical, larger than the rest of this series;
    until it lands the SwissTable keeps the correct hoisted guard.
    The SIMD meta loads are already `Elided` (intentionally
    unchecked) and unaffected.
- **Self-tail-recursion → loop** (§F.3) — **LANDED**
  (`hir_passes/self_tail_call`). A direct self-recursive tail return
  (`return f(args)`, at top level or in an `if` branch) is rewritten to
  a `while(true)` with a simultaneous parameter update + `continue`,
  turning O(depth) stack frames into O(1). Gated to `Free`/`StaticMethod`
  with all-scalar params (keeps clear of the refcount drop machinery,
  which has already run), a terminating body, and rewritable sites
  outside loops / `try` / `synchronized` / `defer` (a `continue` there
  would target the wrong construct or skip finalisation — those stay real
  calls). Tripwire: `compile_pass/optimize/tre_deep_no_stack_overflow.axle`
  (2 M-deep recursion exits 0; a regression SIGSEGVs).

### 6.5 Codegen emission shape

Source (folded) : sprint-01 codegen emission audit.
Each refactor changes the IR shape codegen emits, with no surface
behaviour change.

- **Aggregate init via `insertvalue` chains** (A-1). Today
  tuple / struct / fixed-size array inits emit
  `alloca + memset + N stores`. When escape-analysis proves no
  address leak, lower to `insertvalue` chains (or const aggregate
  when fully literal) so LLVM keeps the aggregate in registers.
- **Unified function epilogue** (A-5). Replace the N `ret`
  blocks per function (one per exit path) with a single
  `epilogue` block all paths branch to. Reuses the now-unified
  `ctx/cleanup/unwind_chain` machinery on the clean side.
  Risk : the spawn thunk (`concurrency/thunk.rs:109`)
  **deliberately** bypasses the chain (see its top doc) ; any
  unified-epilogue implementation must preserve that escape
  hatch.
- **Skip `stamp_type_id` on never-downcast classes** (E-3).
  Add `has_dynamic_dispatch: bool` to `HirTypeDef::Class`, set by
  a sema scan ; codegen elides the type-id store at the alloc
  site when false. Saves 8 B per instance for value-only classes.
- **Skip `malloc_array` count<=0 guard when provably positive**
  (E-4). Today `count_is_provably_positive` only short-circuits
  on `IntLiteral(n) if n > 0`. Extend once sema range analysis
  provides a per-binding "≥ 1" set (today's `nonneg_locals` is
  `≥ 0`, not strong enough).

### 6.6 Other open codegen items

- `string_concat` is O(N²). Add runtime variadic
  `__axle_stdlib_io___string_concat_n(parts, count)`.
- `inkwell::types::BasicTypeEnum::ScalableVectorType` match arms
  — silent dependency on ARM SVE LLVM types. Wait for inkwell to
  gate behind a feature, or add an
  `unimplemented_unreachable_branch!` macro.
- 32-bit hosts unsupported. The `u64` cache keys mitigate the
  immediate issue; full 32-bit support needs a target sweep.
- Spawn ctor thunk (`concurrency/thunk.rs::emit_ctor_alloc_call`)
  still hand-rolls the `malloc + zero-init + ctor call` sequence
  that `alloc/heap.rs::lower_alloc` owns for the non-spawn `new T()`
  path. The RTTI-tag stamp is already shared (`cg.stamp_tag`) and the
  `malloc` goes through `cg.emit_struct_malloc`, but the zero-init /
  ctor-call steps are duplicated. Full unification is
  gated on decoupling `lower_alloc`'s pipeline from its HIR-arg
  source (the thunk already holds unpacked LLVM values, not HIR).

### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `malloc_array` (`mem/malloc_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`tables.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.

---

## 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl). See
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

### 7.1 Editor distributions

Source : `.claude/audit/sprint-03/AXLE_LSP_AND_EXTENSIONS_18_05_2026.md`
§6.5. Distinct from §15.7 (server-side refactor) — these are
the client-side packagings.

- **VSCode extension** — `editors/vscode/` with `package.json`,
  TextMate grammar (`syntaxes/axle.tmLanguage.json`), and a thin
  `extension.ts` that spawns the `axle-lsp` binary via
  `vscode-languageclient`. Marketplace publishing once
  syntax-coherence sweep (§15.5) stabilises the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

## 8. SIMD Phase 3 + follow-up

SIMD level status (Phase 0 / 1 / 2 / 4 DONE; the level taxonomy and
the remaining phases are summarised below).

### Phase 3 — Types vectoriels (~1 semaine)

- [ ] `axle_hir/src/ty.rs` — `HirType::Vec { elem: Box<HirType>, lanes: u32 }`.
- [ ] `axle_sema/src/hir_builder/types.rs` — parser `f32x4`, `f32x8`,
      `i32x4`, `i32x8`, `i64x2`, `i64x4`, `f64x2`, `f64x4`, `i16x8`,
      `i16x16`, `i8x16`, `i8x32`, et variantes 512 bits.
- [ ] `axle_sema/src/hir_builder/expr/builtins.rs` — `splat`, `load`,
      `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.
- [ ] `axle_sema/src/error.rs` — codes E0290 (Vec hors contexte
      numérique), E0293 (load/store sur tableau de taille
      insuffisante).
- [ ] `axle_codegen/src/hir_codegen/types.rs` — `HirType::Vec` →
      `BasicTypeEnum::FloatType(_).vec_type(lanes)` ou
      `IntType(_).vec_type(lanes)`.
- [ ] `axle_codegen/src/hir_codegen/builtins.rs` — chaque builtin →
      intrinsic LLVM (`llvm.fma.v8f32`, etc.).
- [ ] Test : dot product `f32x8` manuel → même résultat que scalaire,
      IR contient `fmuladd`/`llvm.fma.v8f32`.

### Phase 2 follow-up

- [ ] Self-référence dans `!llvm.loop` — inkwell 0.9 n'expose pas
      `LLVMMDNodeInContext2` + `replace_all_uses_with` directement.

### Phase 3b — Vector method surface dispatch

SIMD level 3 — vector method-surface dispatch (reste ouvert).

Once `HirType::Vec` lands, expose method-style dispatch on vector
locals : `v.fma(a, b)`, `v.sum()`, `v.max()`, `v.min()`,
`v.select(mask, other)`, `v.shuffle(idx)`, `v.splat(scalar)`,
`v.load(ptr)`, `v.store(ptr)`. Currently these are SPEC'd as free
functions ; method dispatch needs sema's `find_method` to route
to the same intrinsic lowering.

### Phase 4 — Auto-vectorisation hints

SIMD level 4 — auto-vectorisation hints (gap).

Surface directives the user pins on a loop to drive LLVM's
loop-vectorizer : `@vectorize(width=N)`, `@assume_no_alias`,
`@unroll(factor=N)`. Lower to `!llvm.loop.vectorize.*` metadata.
Codegen already emits `auto_hint` metadata for loops sema flags
— this adds user-visible knobs on top.

---

## 9. CLI / tooling

### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`.

### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`).
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

### Tests stress (fixtures missing)

- `binary_emit/` end-to-end (compile + run + exit code check)
- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

### Workflow

- 9 cross-pass invariants in
  `crates/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

### Compiler observability + profiling tooling

Source : `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

- **`tracing` migration.** Replace ad-hoc `eprintln!` in compiler
  internals with `tracing` macros + `RUST_LOG`-filtered subscriber,
  so users can selectively enable per-pass / per-crate diagnostic
  output without recompiling.
- **DWARF emission (real impl).** `-g` / `--debug-info` ships as a
  CLI flag but the underlying `DebugInfoBuilder` calls are stubs —
  source-line tables aren't emitted, types aren't described, no
  variable scope info. Needed for gdb / lldb / `perf` symbolisation
  to be useful at all.
- **Hardware-counter collection wrapper.** §10 of the guide
  documents how to read `perf stat` (cache misses, branch
  mispredicts, TLB faults) but provides no tooling to auto-collect
  and correlate with the existing flamegraph harness. A `cargo
  run -p axle_bench -- profile` wrapper is the natural home.

---

## 10. Maintenance refactors

### 10.1 Oversize files (> 400 LoC) — split needed

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_sema/transforms/uninit_alloc.rs`        | 515 | pattern-match-loop dans `uninit_alloc/loop_overwrite_match.rs` |

(Most >400 files from the V1 audit have shipped their splits.
Track new oversize as they appear.)

### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `simd.rs`, `slot.rs`,
  `spill.rs`, `array_storage.rs`, `termination.rs`, `exit.rs`
  under a `lowering_helpers/` sub-dir, or rattach to natural
  family.
- `axle_codegen/src/hir_codegen/optimization/` →
  `optimization/{annotations/, attrs/, metadata/}`.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (14 pub fields) into `ProgramCtx` +
  `FunctionCtx<'p>` + `ExprCtx<'f>`.
- Split `EmitState` (321 LoC, 6 caches) into `EmitStateLong` +
  `EmitStateScoped` with snapshot/restore.

### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~64 access sites).

### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

### 10.6 DRY helpers (sprint-01 P3 items)

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes. Originally surfaced by
the sprint-01 DRY helpers audit (now folded here).

**Visitor / trait patterns**

- **`bottom_up_rewriter!` declarative macro** (B1). Five sema
  rewriters duplicate the `walk_hir_expr_mut` + `try_rewrite`
  pattern. One macro generates the visitor + recursion glue.
- **`ScopeGuard` RAII** (B2). `push_bounds_scope` /
  `push_null_scope` etc. all need matching pops. RAII guard
  catches the missing-pop class of bugs at compile time.
- **`walk_all_blocks` generic walker** (B3). Four analyses
  re-invent the nested-block walker. Expose one in
  `axle_hir::walker`.
- **`CurrentFnTrackingVisitor`** (B4). Three LSP visitors
  maintain a `current_fn: Option<FunctionId>` ad-hoc. Lift to a
  shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  through a common trait if a third slot kind (e.g. captured /
  phi-backed) is ever added.

**Large factory rollouts**

- **`SemanticError` factory rollout** (R2). ~200 inline
  `SemanticError { code, span, message, hint }` construction
  sites should route through named factories
  (`SemanticError::missing_main(span)`, etc.). Half migrated ;
  the remaining ~100 sites are mechanical.
- **`LowerFnCtx` RAII** (R5). The `enter_fn` / `leave_fn` pair
  is open-coded at 3 sites ; an RAII guard ensuring `leave_fn`
  fires on every path closes the leak class.
- **`impl_arraylist_for!` macro** (R6). Five concrete-dim
  stdlib collections reproduce the `push` / `pop` / `get` /
  `set` / `len` skeleton. A declarative macro replaces ~600
  lines of boilerplate across `stdlib/native/collections/`.

**Resolved-by-doc / shared-constants residual**

- **Numeric promotion consolidation** (4.1.2). Three sites
  (`coerce_numeric`, `promote_pair`,
  `assignability::promote_numeric`) re-implement the same i8→i64
  / f32→f64 widening lattice. Unify into
  `axle_hir::numeric_promotion::promote`.
- **`BasicMetadataValueEnum` builder helper** (4.1.6). Multiple
  codegen sites hand-build the `BasicMetadataValueEnum`
  variant from a `BasicValueEnum`. A helper in
  `optimization/metadata/build.rs` collapses the boilerplate.
- **`loops/idiom.rs` memset threshold** → const in
  `axle_common::limits`. The magic 32-byte cutoff for inline
  memset vs intrinsic call is hard-coded today.
- **`runtime/arena.rs` 64 KiB chunk size** — document + export
  the constant so codegen doesn't carry a redefined magic number.

### 10.7 Naming + visibility opportunistic cleanups

Dispatcher-handler `lower_<HirStmtKind>` sweep landed (`lower_while`,
`lower_do_while`, `lower_for_loop`, `lower_array_fill`,
`lower_array_copy`, `lower_super_call`). Two low-priority
residuals stay open as opportunistic pickup :

- **7 remaining `pub fn` in `hir_builder/` to tighten to
  `pub(crate)`** — 96 % of the surface is already tightened ;
  a caller-audit must confirm no external consumer before each
  flip. S4 priority.
- **Doc-comments cross-crate audit** — spot-check on
  `axle_common::abi` shows ~3 `pub` items without `///`. The
  original "~80 missing" count is stale ; a ligne-à-ligne sweep
  is needed to refresh. S3, sprint séparé.

---

## 11. Stdlib redesign — open decisions

### 11.1 Conventions consolidées (rappel)

- Pas de factory `xxxNew` — `new IntList()` direct via le ctor
  synthétique routé vers `__axle_stdlib_<mod>_<Class>_new`.
- Dispatch static-style : `Class.method(args)` desugared en
  `(new Class()).method(args)` par sema.
- Handle classes : un champ `handle : i64`. Pas de champ d'état
  autre que le handle.
- Exception classes : zero field, zero method (placeholder).
- Throwing ABI : `(args..., err : *mut AxleException) -> T` avec
  return direct. `err` conservé pour compat ABI mais ignoré
  côté callee. `-> bool` sur natif throws-void = inversé
  (`true` = exception raised, `false` = clean).
- Naming : `handle`, `max` (pas `maximum`), `removeAt(i)` sur
  lists, `remove(arg)` sur sets/maps, `from(s)` pour les
  factories string (`of` reserved).
- Sema enforcement : `throw X(...)` requires `X` descendant
  de `Exception`. Checked exceptions
  (`IOException` / `ParseException` / `InterruptedException` /
  `TimeoutException` families) require enclosing `throws` clause
  or `catch`.

### 11.2 Stdlib modules outstanding

- **IO complet** — `interface InputStream` / `OutputStream` /
  `Reader` / `Writer` + concretes (`FileInputStream`,
  `FileOutputStream`, `ByteArrayInputStream`,
  `ByteArrayOutputStream`, `Scanner`). Gated on interface
  dispatch.
- **Net layer** — `class InetAddress` (déjà partiel),
  `class HttpRequest` / `HttpResponse` builders + `HttpClient.send(req)`,
  `enum HttpMethod` (gated on enums).
- **Concurrent** — `class Executors` factory,
  `interface ExecutorService` + `class ThreadPoolExecutor` (bridge
  avec `Future<T>`), `interface Condition`, `AtomicReference<T>`
  (gated on generics), real `Thread.start(Runnable)` (gated on
  closures).
- **Date / time** — `class LocalDateTime` (year/month/day wrappers
  + `plusDays` / `format`), `class ZonedDateTime` (timezone, gros).
- **Process spawn** — `class ProcessBuilder` (command, args, env,
  redirect stdin/stdout/stderr), `class Process`
  (`waitFor`/`exitValue`/`destroy`/streams).
- **Boxing wrappers** — `class String`, `class StringBuilder`,
  `class Integer` / `Long` / `Double` / `Float` / `Boolean` /
  `Char` avec `MIN_VALUE` / `MAX_VALUE` + `parseX` static
  overloads. Gated on overload resolution FFI.
- **Modules à venir** (non démarrés) — `std/crypto`, `std/db`,
  `std/json` (validate seulement aujourd'hui, pas de modèle de
  type).
- **`Result<T, E>`** Rust-like — pas urgent (`T?` couvre 80%).

### 11.3 Open API decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | `Process.argv()` inclut-il `argv[0]` ? | Garder les deux : `args()` (Java, sans binary name) + `argv()` (TS/Node, avec). Formaliser quand les arrays côté stdlib seront wired. |
| 2 | Optional vs `T?` ? | Coexistence. `T?` favori pour signatures ; `Optional<T>` pour pipelines fonctionnels une fois les lambdas dispo. |
| 3 | `Result<T, E>` ? | Pas urgent. `throws` couvre la majorité. |
| 4 | Boxing wrappers ? | Attendre overload resolution FFI. |
| 5 | `BigInteger` / `BigDecimal` ? | Hors scope tant que primitifs 64-bit suffisent. Dépendance `num` côté FFI si demandé. |

### 11.4 Known gaps (cosmetic / dependent)

- `Console.println(boolean)` prints `-1` for `true` — codegen
  bool→i32 sign extension. Use `printlnBool` as workaround.
- Ctor-throw with `extends Exception` skips the user ctor body.
  Gated on heap-alloc + cross-module inheritance lowering.
- `std/collections` exception placeholders shadow `std/lang`
  versions (stdlib build sees its own copies). Cosmetic — drops
  when cross-module sema is available at build time.

---

## 12. Resumption checklist

- [ ] `cargo test --workspace` green. Baseline: ≈1174 tests
      across 64 suites including 9 cross-pass invariants in
      `crates/axle_sema/tests/invariants.rs` and 1 visitor
      post-order regression in `crates/axle_hir/src/visitor.rs`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.

---

## 13. Invariants to preserve

- **HIR is the only codegen path.**
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are no longer reserved keywords.
- **Errors sorted deterministically.**
- **9 cross-pass invariants pass.**

---

## 14. Tripwires

For any pass touching HIR / stdlib / runtime :

1. **HIR sérialisable inchangé pour `stdlib_meta.bin`** — nouveaux
   champs doivent être `#[serde(default)]` quand le type dérive
   Serialize/Deserialize.
2. **`#[axle_native]` proc-macro** ne touche pas aux types/return ;
   les helpers `with_or_*` doivent rester *appelables* depuis du
   code annoté `#[no_mangle] pub extern "C"`.
3. **`MethodId.0` indexe directement `HirTypeDef::Class.methods`**
   — tout split du dispatch table doit préserver l'ordre.
4. **`escape::promote_stack_allocations` rewrite `HirExprKind`** —
   si on enrichit `HirExpr`, le promoter doit copier les champs
   metadata.
5. **`HirVisitMut` est exhaustif** — ajouter un champ à une
   variante casse les walkers ; c'est le bon comportement, mais
   il faut accepter que la phase mette N walkers à jour.
6. **Tests de codegen synthétisent souvent des `HirFunction` sans
   passer par sema** — les helpers d'analyse doivent rester
   *pure-fn-callable*.
7. **`build.rs` du stdlib panique sur la moindre divergence FFI**
   — la migration des shims ne peut pas casser le mangling.
8. **Pas de `panic!` / `unwrap` hors tests** (CLAUDE.md) — tout
   helper introduit retourne `Result` ou `Option`.
9. **Decision log — `spawn` argument shapes.** `spawn fn(args)`
   (free function) et `spawn obj.method(args)` (method receiver
   captured in the thunk) sont les shapes supportées.
   `spawn builtin(args)` contre un builtin Axle comme `println`
   est **intentionally** unsupported — builtins lower as inlined
   LLVM IR or direct printf, no `HirCallTarget::Function` id to
   capture.

**Patterns to keep watching across future audits**

10. **`.expect()` in prod code** — every new `.expect()` outside
    `#[cfg(test)]` is a tripwire #8 violator. Watchdog grep is
    the long-term fix.
11. **Silent `_ => { ... }` fallback in HIR visitors** — escape
    collector, termination walker, ownership walker all used to
    leak this shape. New visitors must be exhaustive ; let the
    compiler flag missing arms.
12. **Return code ignored on `RuntimeCall`** — `refcount_dec`
    was the original offender (closed in G-02). Audit any new
    runtime shim with a non-void return.
13. **Documentation lying about Drop / free** — `AxleString`'s
    doc claimed it freed via `Drop` for years before G-01
    wired the actual scope-exit emission. Cross-check every
    ownership doc against `git grep`.
14. **Thread-local zeroed placeholders** — C-04's exception
    payload was the source. Any new thread-local `UnsafeCell`
    placeholder deserves a payload-class-specific check.

---

## 15. Audit-driven strategic chantiers

Large multi-week initiatives surfaced by `.claude/audit/sprint-0{1,2,3,4}/`
that have detailed plans on disk but no implementation yet. Each
bullet is a *chantier*, not a one-off task — pick the audit doc
when starting one for the full algorithmic plan.

### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source : `.claude/audit/sprint-04/AXLE_CAPTURE_README.md`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `throws` clause
(consumes the clause, so callers don't need their own `throws`).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

### 15.2 Incremental build / function-level cache

Source : `.claude/audit/sprint-03/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week.

Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions.
Architecture target : §2 of the audit (Salsa-style queries,
content-hash inputs, per-FunctionId memoization). Phase 0 design
is done on paper ; phase 1 is `cargo run -p axle_cli -- build` with
a `.axle-cache/` next to the binary. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/sprint-03/FUZZING_18_05_2026.md`. ~2 weeks.

`fuzz/` workspace next to the main one (kept out of `--workspace`
to preserve Rust stable), one `[[bin]]` per harness :
`parser_source`, `sema_program`, `codegen_ir`, `runtime_arena`.
Cargo-fuzz with `--sanitizer={address,thread,memory,leak}` matrix
in CI. Triage scripts (`triage.sh`, `update_regression.sh`)
auto-promote minimised crashes to `tests/regression/`. The §5
catalogue of invariants doubles as oracle list.

### 15.4 Full `async` / multithread / IO plan

Source : sprint-02 async / multithread / IO design doc (git history).
Multi-month.

Beyond the current `spawn` + `Future<T>` polling MVP : full
executor design (work-stealing pool), `async fn` body lowering
(state-machine generation in sema), `await` lowering, tokio-style
reactor for IO. The audit §2 has the target architecture and §5
codifies the sema↔codegen contract for state-machine emission.
This is the long-term enabler for `HttpClient.send(req)`,
real-time `Channel<T>`, `ExecutorService`. Distinct from §3.5
(lambdas) although they share infrastructure for the capture
struct.

### 15.5 Syntax coherence sweep (85 propositions)

Source : `.claude/audit/sprint-03/SYNTAX_COHERENCE_18_06_2026.md`
§9 catalogue. 26 P0 + 33 P1 + 26 P2/P3 propositions. P0 highlights :

- PROP-001 : rename `boolean` → `bool` everywhere (lexer, parser,
  AST, HIR, stdlib `.axle`, samples, docs).
- PROP-002 : adopt `T?` nullable suffix at parser, drop `T | null`
  shape from samples.
- PROP-003 : remove C-style function declaration (type-first, only
  `fn` and `native fn` survive).
- PROP-004 : remove `for-in`, keep only `for-of`.
- PROP-011 : enforce `abstract class` not instantiable (E0022 or
  reuse E0014).
- PROP-019 : remove `unset` keyword (no longer in spec).
- PROP-021 : reject top-level globals (E0706).
- PROP-024 : reject `string + null` strict.
- PROP-040 : visibility for top-level fn/class/method.
- PROP-048 : add missing compound assigns (`<<=`, `>>=`, `&=`,
  `|=`, `^=`, `??=`, `&&=`, `||=`).
- PROP-049 : extend `?.` to call/index (SafeMethodCall,
  SafeIndexAccess).
- PROP-052 : parse `fn(T) -> R` type for first-class functions.
- PROP-057 : module-qualified `use` (= §5.1 here).

Each proposition is independent unless marked otherwise ; the
audit table includes the suggested prompt and tests to touch.

### 15.6 Stdlib Rust→Axle migration — detailed plan

Source : `.claude/audit/sprint-03/STDLIB_MIGRATION_18_05_2026.md`.
Long-term, gated on §3.2 language blockers.

§3.3 here lists the *immediately tractable* modules (bits, ascii,
checksum, version, escape) ; the audit's §2 is the full target
architecture for the migration (per-module split, FFI boundary
slimming, escape-analysis-friendly impl patterns) and §5 is the
per-module ordered plan with effort estimates.

### 15.7 LSP server.rs consolidation

Source : `.claude/audit/sprint-03/AXLE_LSP_CONSOLIDATION_18_05_2026.md`.
~1 week before Phase 5 starts.

Today `axle_lsp/src/server.rs` is a god-file (>350 LoC, R-07
violation) mixing extraction, provider calls, and response
wrapping. Refactor each handler into `handlers/{hover, completion,
goto_def, code_action, …}.rs` with a stable internal contract,
*before* the Salsa incremental layer (§7) lands so the latter can
plug per-handler. §3 of the audit has the per-handler algorithmic
plan including the typo-correction CodeAction missing today.

### 15.8 Sema↔codegen contract P0 violations

Source : sprint-02 hir_builder ↔ codegen audit (git history).
Multiple weeks across several PRs.

Codegen still re-derives decisions sema should own (nonnull,
TBAA alias-class, branch weights, call effects, auto-vectorize
hints). §6.2 here covers the field additions to HIR ; the audit
§2 lists the P0 violations site-by-site and §6 has the corrected
architecture diagram. Tackle alongside §6.2 — they're the same
chantier.

### 15.9 Perf opportunities catalogue (sprint-02 PERF_AUDIT)

Source : sprint-02 perf audit (git history) — opportunities + LLVM
attributes missing + HIR optimisation passes, with a prioritised
plan ordering ~30 opportunities by gain / cost ; the top-line items already
land in §6.3 / §6.4 here, but the long tail (escape→TBAA,
loop-unroll heuristics, partial inlining, branch hinting from
profile data) deserves a dedicated tracking pass when -O0 perf
work resumes.

---

## 16. Testing infrastructure

Surfaced by the sprint-01 test-coverage review (folded here; the
snapshot doc is retired).
Beyond the resumption checklist in §12, three coverage gaps need
dedicated infrastructure :

### 16.1 Concurrency / race fixtures

Zero fixtures today exercising the runtime under multi-thread
load. Need : refcount drop race (1k threads dec'ing the same
ptr), mutex contention (100 threads on one key), spawn-join race
(10k spawn+join cycles), arena re-entrance guard
(`C-01`/`H-04`). Likely under `tests/stress/concurrency/` with
manual `cargo test --release -p axle_runtime`.

### 16.2 Property-based tests (proptest)

Targets : AST↔HIR roundtrip stable, HIR→LLVM-IR emission
deterministic, `const_fold` idempotent, `escape::collector`
monotone in marking, type-inference deterministic across permuted
input order. ~5–7 days of infrastructure + first targets.

### 16.3 Snapshot tests (insta) for LSP / diag / IR

Today no insta tests. Add for : LSP responses (hover / completion
output), diagnostic ariadne output (one snapshot per E-code), IR
dumps for critical samples (`try_catch_basic.axle` and friends).
Tripwire for refactors that silently change user-visible output.

### 16.4 Fuzz harness integration

See §15.3 — fuzz/ is its own workspace but the regression promotion
path lands tests in this main workspace's `tests/regression/`.
Once fuzz lands, this section becomes the home for cross-referencing.

---

## 17. Documentation debt

Source : sprint-02 documentation audit (git history). Snapshot taken
sprint-02 ; reverify before claiming closed.

- **STALE (5 files)** : `language.md` (consume.rs section removed),
  `philosophy.md` (crate count off), `sema/analyses/README.md`
  (analyses list incomplete), `codegen/optimization/README.md`
  (passes listed don't match files), `errors/catalogue.md`
  (codes drifted post-cleanup).
- **OBSOLETE (3 files)** : older sprint plans superseded by this
  ledger ; archive under `.claude/audit/archive/` rather than
  delete.
- **MISSING (7 docs)** : per-pass docs in `sema/analyses/` for
  analyses without a `.md` ; per-folder README in
  `codegen/exceptions/`, `codegen/concurrency/`, `codegen/loops/`.

Smaller follow-ups :

- Sprint-04 syntax-coherence proposals PROP-006 / PROP-008 /
  PROP-015 / PROP-016 / PROP-017 / PROP-018 / PROP-020 / PROP-022
  / PROP-023 / PROP-025 / PROP-026 are pure doc fixes — bundle
  into one doc PR.
- `language.md` Error-handling section to be authored when `!`
  capture lands (§15.1).

---

## 18. Multi-language benchmark infrastructure

Source : `.claude/audit/PLAN_BENCHMARK_MULTILANG.md`. Phased
delivery ; Phase C is in-tree as `crates/axle_bench/`, the rest
is greenfield.

### 18.1 Phase A — `axle-benchmarks` repository init

New sister repo next to `axle-dev`. Directory layout
(`benchmarks/<name>/<lang>/`), `bench.toml` per-benchmark
convention (timeout, iterations, compile flags per language),
shared `tools/run.sh` orchestrator, `docs/adding-a-benchmark.md`
contributor guide, LICENSE.

### 18.2 Phase B — Initial benchmark suite

Ten benchmarks split across the comparable / Axle-only / flame
buckets :

- **Multi-language (5)** : `matmul_128`, `primes_sieve`,
  `string_concat`, `fibonacci_recursive`, `nbody`. Axle / Rust /
  Go / C / Zig / TypeScript-bun implementations.
- **Axle-only (3)** : `ownership_chain` (move semantics
  micro-bench), `exception_polling` (try/catch overhead),
  `arena_alloc` (arena vs heap throughput).
- **Flamegraph targets (2)** : selected from above for
  per-release SVG generation.

### 18.3 Phase D / E — CI pipeline

- `axle-benchmarks/.gitlab-ci.yml` (or GH Actions equivalent) with
  a **quick** mode (10 runs/lang, ≤ 10 min) on every push to
  trigger the multi-project pipeline, and a **deep** mode (50
  runs + perf-event capture + flamegraph SVG) gated to weekly /
  nightly.
- `axle-dev` ships a `publish_binary` job that pushes the
  newly-built `axle` binary to the bench repo before the deep
  run kicks off, so benchmarks track main without manual sync.

### 18.4 Phase F — `/performance` dashboard

axle-website route consuming the latest bench output :

- Grouped bar charts (compile time / exec time / binary size)
  per benchmark × language.
- uPlot or Chart.js for client-side rendering.
- Lazy-load SVG flamegraphs (don't bundle MB of SVG into the
  initial page).
- Methodology section + hardware metadata header so numbers stay
  interpretable across hardware refreshes.

### 18.5 Phase G — Long-tail

- Ratchet : `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses > N% vs the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

---

## Helpers / factories disponibles (référence)

```rust
// crates/axle_stdlib/native/handles.rs
pub mod diag {
    pub fn invalid_handle_for(class: &str) -> String;
}
pub fn register<T: Send + Sync + 'static>(value: T) -> i64;
pub fn with<T: 'static, R>(id: i64, f: impl FnOnce(&T) -> R) -> Option<R>;
pub fn with_or_default<T, R>(id: i64, default: R, f: impl FnOnce(&T) -> R) -> R;
pub fn with_or_raise<T, R, E: Display>(id: i64, raise: HandleRaise, default: R, f: impl FnOnce(&T) -> Result<R, E>) -> R;
pub fn with_some_or_raise<T, R>(id: i64, raise: HandleRaise, not_found_msg: &str, default: R, f: impl FnOnce(&T) -> Option<R>) -> R;
pub fn with_locked<T: Send + Sync + 'static, R>(id: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R;
pub fn with_string<T: 'static>(id: i64, f: impl FnOnce(&T) -> String) -> AxleString;
pub fn release<T: 'static>(id: i64);

// HandleRaise factories
HandleRaise::io("File")               // IOException
HandleRaise::illegal_argument("X")    // IllegalArgumentException
HandleRaise::no_such_element("Map")   // NoSuchElementException
HandleRaise::parse("Pattern")         // ParseException
HandleRaise::index_out_of_bounds("X") // IndexOutOfBoundsException

// crates/axle_runtime/src/marshal.rs
impl AxleString {
    pub fn empty() -> Self;
    pub fn from_rust(s: String) -> Self;
    pub fn as_str(&self) -> &str;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
impl AxleException {
    pub fn raise(kind: &str, message: &str) -> Self;
    pub fn io_exception(msg: &str) -> Self;
    pub fn parse_exception(msg: &str) -> Self;
    pub fn no_such_element(msg: &str) -> Self;
    pub fn index_out_of_bounds(msg: &str) -> Self;
    pub fn file_not_found(path: &str) -> Self;
}
```

---

## Hiérarchie d'exceptions (référence rapide)

```
Throwable                                         [runtime/lang]
├── Error                                         [runtime/lang]
│   ├── OutOfMemoryError                          [pas encore exposé]
│   └── StackOverflowError                        [pas encore exposé]
│
└── Exception                                     [runtime/lang]
    ├── RuntimeException                          (unchecked)
    │   ├── NullPointerException
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    │
    ├── IOException                               (checked)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    │
    ├── InterruptedException
    ├── TimeoutException
    └── ParseException
```
