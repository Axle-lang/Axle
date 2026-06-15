# Axle — open-work ledger

Single source of truth for work still open across the compiler.
Closed items live in `git log`. Consolidates the seven
previously-scattered audit / roadmap docs.

---

## 0. ACTIVE WORKLIST — UAF / leak teardown blockers

What survives of the L-2…L-5 teardown chantier (B1/B2/B3 = L-4/L-5
landed; closed items live in `git log`). Every step's merge gate is
the anti-double-free tripwires (`cargo test -p axle_cli --test
integration` compiles+runs the whole corpus; a double-free shows as
exit `None`/SIGSEGV).

**B4 — Handle-class drop (L-2, e.g. HashMap) — RISKIEST, do last.** A
handle is an `i64` (`HirType::User(id)`, `id ∈ stdlib_handle_classes`);
`let m2 = m` copies the i64 → aliasing, naive per-local delete
double-frees. AND no `__dtor`/`_delete` is synthesised for handle
classes today. Needs a single-owner analysis for `i64` handle locals
(move semantics or an origin map) + a registered teardown shim. The
B2 alias machinery (DropArray skip set) is the model.

**B-S2 open increments** (leak-only, never double-free; the core +
ctor-throw cases are landed — see
[`memory/runtime/destructors.md`](../docs/memory/runtime/destructors.md)
§"Owned-local cleanup on a propagated exception"):
- (ii) propagation to an enclosing `try` in the *same* frame (codegen's
  case-A path drains only synchronized cleanups);
- (iii) a throwing call buried in a block-expression (stamped with the
  outer scope, missing the inner-block locals).

---

## Table of contents

1. [Context & ground rules](#1-context--ground-rules)
2. [Open runtime bugs](#2-open-runtime-bugs)
3. [Native → Axle migration (strategic)](#3-native--axle-migration-strategic)
4. [Stdlib & runtime hardening](#4-stdlib--runtime-hardening)
5. [Sema work](#5-sema-work)
6. [Codegen work](#6-codegen-work)
7. [LSP Phase 5](#7-lsp-phase-5)
8. [SIMD — shipped surface + follow-ups](#8-simd--shipped-surface--follow-ups)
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
- **cross-pass invariants suite (23 tests) passes** —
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

Bugs surfaced by the public-book snippet-compilation sweep (each
reproduced with a minimal program through `axle build` + run):

- **Stale embedded stdlib metadata degrades `throws` contracts
  silently.** Re-diagnosed: native exceptions propagate correctly
  through callees AND coroutines at HEAD (pinned by
  `native_throw_through_callee.axle`). The earlier "swallowing"
  repro ran a CLI whose embedded `stdlib_meta.bin` predated a stdlib
  rebuild — in that state `Socket` resolved without an import but
  its methods lost their `throws` lists, so codegen skipped the
  post-call polls. The stale-artifact window is the real issue: a
  metadata/stdlib-archive version stamp checked at CLI startup (or a
  build.rs dependency tightening) would turn the silent degradation
  into a loud error.
- **Enum owning payloads.** C-style enums (backing type, discriminants,
  variant match patterns, exhaustiveness) and **scalar payload variants**
  (`Circle(i32)`, `Rect(i32, i32)` — construction + destructuring via an
  inline tagged union, no allocation) are implemented. The remaining gap is
  **owning payloads** (`string`, objects, dynamic arrays): they need a
  tag-keyed drop (`DropEnumPayload`) + escape integration, so the enum
  declaration currently rejects a non-scalar payload field with E0001.
- **Call-site arg type ≠ callee param type → invalid stdlib bitcode (meta-bug class).**
  A call whose lowered argument type disagrees with the callee signature is
  tolerated in memory and at user link (object emit), but the bitcode reader
  rejects it on the `merge_bitcodes` re-parse during the stdlib build with an
  opaque `Invalid record`. Two instances fixed: (1) a nullary enum-variant
  literal passed where the param is the `{ i32 }` wrapper struct
  (`aggregates::wrap_enum_tag` in codegen `expr/args`); (2) an interface-method
  call not widening a narrower numeric literal to the contract's param width
  (`check_contract_args` now calls `wrap_implicit_widening`, mirroring regular
  calls). **Still open:** an **instance method returning a heap class** lowers
  its return type to the by-value struct (`%T.Class`) while the body returns a
  `ptr` — the LLVM verifier flags "Function return type does not match operand
  type of return inst" (`File.openRead`/`openWrite`/`openAppend`), but the
  merge tolerates it and it runs (the ptr is in `rax`, the bogus second
  register ignored). Root cause is a sema pass (scalar-opt / escape) demoting
  `HeapOwned(User)`→`User` on an *escaping* instance-method return; static
  methods (`fromFile`) keep `HeapOwned`→`ptr` and verify clean. Fix the
  demotion, then add a fatal `module.verify()` gate to `compile_hir_to_bitcode`
  so the whole class is caught loudly at its source module instead of as a
  cryptic merge `Invalid record`.
- **`std/io` async streams segfault at runtime.** `FileInputStream.readAsync`
  / `FileOutputStream.writeAsync` (instance `native fn` returning `Future<…>`
  via the `Offload` worker, mirroring `Socket.readAsync`) compile + link but
  SIGSEGV when run. The net async path works, so the suspect is marshalling an
  `i8[]` buffer argument to an instance `native fn` on a handle class (net
  passes scalars/strings, not arrays). The architecture is settled — async on
  the concrete file streams, never on `File` — and the native shims live in
  `git log` (removed from `native/io/` until the runtime path is fixed). The
  `.axle` methods are withheld so no segfaulting API ships.
- **`own` / `shared` interface-typed fields are parse-only.** A field like
  `source : own InputStream` parses (commit 98b9f37c) but has no sema/codegen
  lowering, so storing an interface value in an owned field + dispatching
  through it SIGSEGVs codegen. This blocks the polymorphic `BufferedInputStream`
  / `BufferedOutputStream` (wrap any `InputStream` / `OutputStream`); `std/io`
  ships file-only text wrappers (`BufferedReader` / `BufferedWriter` /
  `PrintWriter` over a `FileInputStream` / `FileOutputStream`, handle-steal) as
  the stopgap.
- **`Path.readText` / `writeText` / `appendText` load whole files into RAM** —
  the same anti-pattern `File.readAll` / `writeAll` shed in the `std/io` stream
  refactor. Port them onto `FileInputStream` / `FileOutputStream`.
- **Enum modernization — remaining blockers.** The `enum as <int>` cast +
  facade pattern (shipped for `LogLevel`) modernizes a native-fn module
  cleanly, but three cases are still blocked:
  - **Enum-typed builder method on a native handle class** (e.g.
    `HttpRequest.setMethod(HttpMethod)`). A pure-Axle facade method delegating
    to a `native fn __…Raw` flips the class out of handle-class status: the
    detector in `stdlib_class::synthesize` keys "regular heap vs native i64
    handle" on *"has any non-native method"*, so the facade makes `new` take
    the struct-alloc path with an uninitialised handle → double-free at
    runtime. A field-shape discriminator doesn't work either (regular classes
    like `FileInputStream` also have a single `handle : i64` field + compiled
    methods). Needs a real discriminator (native `_new` presence, or
    facade-over-native vs real-body). `HttpMethod` is parked until then.
  - **Cross-module enum referenced during the stdlib self-build** (e.g.
    `SeekOrigin` in `ffi/libc/fs` used by `io`/`path`): the build's
    pre-discovery (`build.rs::prediscover_stdlib_classes`) captures classes /
    interfaces / functions but NOT enums, and the scoped-path expr resolver
    doesn't synthesise an enum from metadata on demand — so `fs::SeekOrigin::END`
    won't resolve at self-build. The shipped `stdlib_meta.bin` DOES carry enums
    (user side works); only the self-build path is missing it.
  - **DayOfWeek** (datetime) deferred — low value vs the 7-branch int→enum
    facade + native-shim rename boilerplate.
- **`new shared <stdlib handle class>(…)` broken at runtime.** The
  handle written by the native constructor is not the one methods
  read back — `Shared<BoundedChannel>` aborts cross-thread. Either
  fix the handle plumbing through the Shared header or reject the
  combination in sema. (`Shared<UserClass>` works and is what the
  book documents.)
- **`argAt(i)` returns null in compiled binaries.** `argc()` is
  correct but `std::system::process::argAt(index)` (the string-out-param
  + `throws` native ABI: `fn(i32, *mut AxleString, *mut AxleException)
  -> bool`) writes `(null)` for every in-range index at runtime
  (repro: a program printing `argAt(0..argc())` prints `(null)` lines).
  The non-throwing string returns (`getEnv`, `programName`) work, so
  the fault is in the out-param marshalling for string-returning
  *throwing* natives, not argv access itself. The benchmark routes its
  config through `getEnv` to dodge this.
  `let a : f32[100] = f32[100];` is rejected with E0001
  "initializer is f64*" — the array-alloc initializer path seems to
  produce f64 regardless of the element annotation. f64 arrays work.
- **No virtual dispatch (documented behaviour, design pending).** A
  base-typed receiver always calls the base method — including
  `this.method()` inside a base-class method. User `interface`s are
  declaration-only: `implements` conformance is not checked and
  interface-typed values are rejected. The book presents inheritance
  as field/API reuse and avoids claiming polymorphism; revisit both
  together when RTTI-based dispatch lands.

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

- **DSE store-forwarding bookkeeping under watch.** The compound-assign
  init-store miscompile (`let mut x : f64 = 9.0; x /= three();`) no
  longer reproduces, but the implicated bookkeeping
  (`assignment::{compound, track_pending_store_for_dse,
  record_gep_store_forwarding}`) is still live; the exact repro is
  pinned as `tests/samples/compile_pass/optimize/compound_call_keeps_init_store.axle`.
  Nothing to do unless the tripwire reddens.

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
- **A `throw` inside a `spawn`ed function is swallowed on the worker
  thread.** The exception slot is thread-local: the spawned function
  arms the worker thread's slot, but the thunk (`concurrency/thunk.rs`)
  emits no post-call `axle_has_exception` poll, widens the raw return
  and returns; `axle_thread_await` `join()`s an `Ok(v)` and the worker's
  TLS slot dies with the thread, so the awaiter's `catch` never fires.
  Unlike coroutines (which stash the exception in the task entry and
  re-raise on consume), threads have **no channel** to carry the throw
  from worker to joiner — a codegen-only fix is impossible. The fix is
  cross-crate: (1) `axle_runtime::thread` worker captures
  `axle_has_exception()` and stores the `StashedException` in the
  `Thread`/`Done` task entry; (2) `axle_thread_await` re-stashes it in
  the joiner's TLS slot before returning, so the existing
  `await_op.rs` poll routes it to the `catch`; (3) the thunk then needs
  no change. Merge gate: a `compile_pass` sample `spawn f()` where `f`
  throws, `await`ed in a `try/catch`.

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

### 3.3 Migration state — what is pure Axle, what stays native

The "no language extension needed" tranche is fully migrated:
`core/{ascii,bits,bytes,checks,util}`, `text/{checksum,version,escape,
hashing,encoding}`, `io/path` (over the `axle_rt_*` fs shims) are pure
`.axle`; `native/core/` holds only its `mod.rs`. `native/io/` was gone
until async landed — it now holds `io/async_io.rs` for `readFileAsync` /
`writeFileAsync` (offload workers, no readiness fd).
Remaining native surface (~292 exports across 35 files) and why:

- `native/concurrent/` (threads, locks, channels, atomics, latches) —
  OS threads + parking_lot; stays native by design.
- `native/net/` (socket, http, dns, inet, timeout) — syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/system/` (process, env, cli, log, sysinfo) — OS boundary.
- `native/time/` (time, datetime) — clock syscalls + tz database.
- `native/numeric/` (math shims, random) — libm transcendentals ride
  `ffi/libm.axle`; the RNG stream is native state.
- `native/text/` (json, regex, text, uuid) — regex/json engines are
  the next candidates once dynamic raw alloc + generics land (§3.2);
  uuid needs the random stream.
- `handles.rs`, `errors.rs` — the handle registry + exception plumbing
  every handle class shares.

Migration recipe (per module, when unblocked): re-implement in
`.axle` over `std/core/bytes` + `std/ffi/*` primitives, drop the
`native/*.rs` file, verify `build.rs::validate_coherence`, run the
module's compile_pass samples.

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

## 5. Sema work

(Module-qualified import access — `use std::numeric::math; math::sqrt(2.0)`
— is shipped; closed items live in `git log`.)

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

### 5.8 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design (`assignability/mod.rs:82-91`).
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the native fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

### 5.9 Scalar-optimisation transform follow-ups

The post-check scalar optimisers (`self_tail_call`, `licm`, `cse`,
peephole) landed conservatively; each leaves a documented "not wired"
edge worth a future increment. Docs:
[`transforms/tail-call-tre.md`](../docs/sema/transforms/tail-call-tre.md),
[`licm.md`](../docs/sema/transforms/licm.md),
[`cse.md`](../docs/sema/transforms/cse.md).

- **TRE** — handles only *direct* self-recursion with by-value scalar
  params. Open: mutual tail-recursion (needs an SCC over the call graph);
  non-tail self-calls left as recursion; non-scalar params (would need the
  per-iteration drop/refcount machinery to be re-runnable).
- **LICM** — hoists only whole top-level `let x = <invariant>` bindings.
  Open: hoisting an invariant *subexpression* out of a larger term (needs
  a synthesised temp + in-block rewrite); non-scalar invariants (gated on
  drop-order reasoning); invariance through pointer stores (needs alias
  analysis).
- **CSE** — intra-block only, pure non-trapping arithmetic. Open:
  inter-block CSE across a control-flow merge (needs liveness across block
  boundaries); div/mod candidates (gated on a trap-position analysis).
- **Peephole** — the `x % 1` / `c ? x : x` collapses are purity-gated to
  literal/local/param/`this` leaves. Open: extend the purity oracle to
  recognise more provably-pure subtrees (e.g. a call to a `purity`-stamped
  `nofree`/`readnone` function) so the collapse fires on them too.

These are throughput wins, not correctness gaps — each is sound by
omission today.

### 5.10 Async — remaining ergonomic & cooperative work

The single-channel exception model is landed: a bare `try`/`catch`
catches across an `await` (E0722 narrowed), and `Future.timeout(ms)`
throws `TimeoutException` on expiry — the only timeout form (no
value-on-expiry `orElseTimeout`). Docs:
[`transforms/async-exceptions.md`](../docs/sema/transforms/async-exceptions.md).
Open follow-ups:

- **`Future.catch(handler)` combinator** (requested). A NodeJS-style
  `.catch(fn)` that swallows a rejection and yields a default, as an
  alternative to `try`/`catch`. Blocked on first-class lambdas/closures
  (the handler is a function value) — see §3.5 lambdas. Until then,
  `try`/`catch` around the `await` / `.timeout()` is the idiom.
- **`await` of a non-`Future` silently defaults to `Unit`** (a pre-existing
  leniency in `expr/dispatch/concurrency::await_expr`). Now more reachable:
  `await f.timeout(ms)` is a no-op `await` over the already-consumed `T`
  and emits a bogus `coro_await`. Tighten await typing to reject a
  non-`Future` operand (an E07xx), or warn.
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).
- **Cancellation frees owned strings only** — a timed-out / cancelled
  frame frees its `AxleString` fields but not other heap values
  (`coro/consume.rs` teardown). Non-string heap held across a cancellable await
  leaks.

### 5.11 Escape-collector soundness gaps (from the sema-pipeline audit)

Source : `.claude/audit/sprint-03/securite-memoire-promotion-pile-et-pipeline-sema.md`
(kept — full repro lives there). Status against HEAD:

- **BUG-01 — unsound stack promotion through `match` / `??` arms
  (soundness-critical). FIXED.** Both escape collectors
  (`escape/collector.rs` stack pass, `escape/arena/escape.rs` arena pass) now
  route each conditional value-branch through the single exhaustive
  `HirExpr::for_each_conditional_branch` classifier (`axle_hir`), which covers
  `Match` arms and `NullCoalesce` operands alongside `If` / `Ternary`. Being
  exhaustive (no wildcard) it is the compile-time guard that makes a new
  control-flow-by-value variant break the build rather than silently
  reintroduce the hole. Regression tests (TEST-01):
  `returned_heap_alloc_via_match_arm_stays_heap_alloc` +
  `returned_heap_alloc_via_null_coalesce_stays_heap_alloc` (escape unit tests)
  and `escape_match_arm_returns_heap_object.axle` (compile+run).
- **BUG-02 — analyses run after blocking checks pushed errors. FIXED.**
  `hir_builder/.../orchestrate.rs::run()` now carries a second
  `errors.is_empty()` gate after `run_blocking_checks()` /
  `run_ffi_string_ownership()`: `lower_async` / `run_post_check` /
  `run_analyses` / `assert_invariants` + the `Ok` return run only when no
  blocking check errored, so no transform/analysis/debug-assert ever touches a
  rejected HIR. Tests: `pipeline_gating.rs`
  (`test_pipeline_clean_program_runs_all_post_check_analyses` locks every
  post-check `analyses_run` bit on the success path;
  `test_pipeline_blocking_error_skips_post_check_without_panic` locks the
  error path). Doc synced (`sema/pipeline/overview.md`).
- **HARD-02 — `Defer` lost silently on an empty defer frame. FIXED.**
  `hir_codegen/stmt/dispatcher.rs` returns `internal_err(DEFER_WITHOUT_FRAME)`
  on the `None` branch instead of dropping the deferred body (the frame is
  pushed once per function body by `emit_body`, so `None` is a broken
  push/pop discipline, not a user error).
- **HARD-01 — exception coverage name-based (sema) vs id-based (catch,
  codegen). DOCUMENTED + PINNED.** Invariant written into
  `hir_checks/exception_check.rs` `//!`; sample
  `compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`
  (`exception MyIO extends IOException`, caught by `catch e : Exception`)
  fixes that a user subtype of a stdlib exception caught by a parent compiles
  and runs (exit 0).

---

## 6. Codegen work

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

Client-side editor packagings, distinct from the server-side LSP work
(see [`lsp-roadmap.md`](lsp-roadmap.md)).

- **VSCode extension** — `editors/vscode/` with `package.json`,
  TextMate grammar (`syntaxes/axle.tmLanguage.json`), and a thin
  `extension.ts` that spawns the `axle-lsp` binary via
  `vscode-languageclient`. Marketplace publishing once
  syntax-coherence sweep (§15.5) stabilises the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

## 8. SIMD — shipped surface + follow-ups

The SIMD subsystem is landed end-to-end (`.claude/docs/simd/README.md`
status table, all ✅): `HirType::Vec` + the `f32x8`-family type names,
method-surface dispatch in three forms — value receiver
(`v.sum()` / `v.fma(b,c)` / `v.store(buf,i)` / `v.lane(k)` /
`v.withLane(k,x)` via `dispatch_vec_instance`), index sugar `v[k]`, and
the producer/static form (`f32x8.splat` / `load` / literal +
`f32x8.sum(v)` alias) — covering `splat` / `fma` / `sum` / `max` /
`min` / `select` / `shuffle` / `load` / `store` / `eq` / `movemask` /
`lane` (extract) / `withLane` (insert) + the literal constructor;
vector `+ - * /` with the lane-wise div/mod guard, `@vectorize` /
`@unroll` hints + heuristic `loop_unroll` stamping, the sema-side
`auto_vectorize` rewrite, and the `__axle_simd_init` runtime CPU
dispatch (Baseline/V2/V3/V4).

Open follow-ups:

- **Runtime kernels beyond floats** — the dispatch-table kernels
  (FMA + `sum`/`max`/`min`) cover `f32x4/f32x8/f64x2/f64x4`; integer
  reductions lower through LLVM intrinsics directly (fine), but a V4
  (AVX-512) kernel tier is unexercised in CI.
- **`@assume_no_alias` directive** — `@vectorize` / `@unroll` ship; a
  user-pinned no-alias hint (→ `!alias.scope` metadata) is not parsed.
  Ties into §6.3 A-2.
- **`auto_vectorize` coverage growth** — the pass is gated to affine
  same-index element-wise loops; its not-covered list lives in
  [`simd/auto-vectorize.md`](../docs/simd/auto-vectorize.md).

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

### Link-target coverage

- **musl / non-glibc Unix unsupported** — `configure_unix_linker`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

### Workflow

- The cross-pass invariants suite (23 tests) in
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
| `axle_stdlib/axle/io/io.axle`                 | 726 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Not caught by `check_file_lengths.sh` (it scans only `.rs`); soft/judgment item. |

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

- Ctor-throw with `extends Exception` skips the user ctor body.
  Gated on heap-alloc + cross-module inheritance lowering.
- `std/collections` exception placeholders shadow `std/lang`
  versions (stdlib build sees its own copies). Cosmetic — drops
  when cross-module sema is available at build time.

---

## 12. Resumption checklist

- [ ] `cargo test --workspace` green. Baseline: ≈1174 tests
      across the suites including the 23 cross-pass invariants in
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
- **The cross-pass invariants suite passes.**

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

## 0.2 — Reliquat de session (ordre de reprise)

(P3c — retraits `auto` / `unset` / `~`-wildcard / `for-in` — et P3e —
compound assigns `??=` / `&&=` / `||=`, clôt PROP-048 — sont landés.)

- **P3d — enforcement sema** : E0022 `abstract class` non instanciable
  (site : `hir_builder/expr/mem/allocation.rs`, code à ajouter dans
  `error/code.rs` après E0021) ; rejet `string + null`
  (`expr/coerce/string_concat.rs::ensure_string` — vérifier d'abord le
  type HIR du littéral null sur ce chemin) ; rendu `string` au lieu de
  `String` dans les messages (chercher le site qui n'utilise pas
  `pretty_type`). PROP-012 (warning `volatile`) est bloqué : sema n'a
  pas de canal warning — décision de design préalable.
- **P4 — incremental build** : rien de commencé. Stage 0 = scaffold
  `crates/axle_db` (Query/Db/MemoryCache + détection de cycles), puis
  blockers S (B-04/B-07/B-08/B-11), puis Stage 1 (TokenizeQ/
  ParseModuleQ derrière `AXLE_DB_DISABLED=1`). Plan : §15.2 +
  l'audit INCREMENTAL_BUILD_18_05_2026.md.
- **Review finale du diff `main..dev`** (demandée, non faite) :
  repasse anti-conneries — notamment les commentaires en prose
  anglaise dégradés par le sed `boolean`→`bool` dans les `.rs`
  (« a single bool back », « Legacy bool shortcut » : remettre le mot
  anglais *boolean* là où ce n'est pas le mot-clé Axle). La partie
  sync `.claude/docs` (CONV-035/036) est faite.
- **Commentaires de code périmés** (repérés au sync docs, une passe
  mécanique) : `axle_codegen/src/config.rs:3` (« Kept separate from
  `compiler.rs` » — le fichier est devenu `compiler/`) ;
  `exceptions/post_call_check.rs:135` (« A `None` id (e.g. a
  constructor invoke) » — les ctors passent `Some` désormais) ;
  `native/numeric/math.rs` doc de module (« absExactI32 », « inline
  @link_name bindings » — c'est `absCheckedI32/I64` via `ffi/libm`) ;
  commentaires citant « E0292 » (`axle_common/src/target_features.rs`,
  `lower_ctx.rs`, `hir_builder/mod.rs`, `axle_cli/pipeline/mod.rs`)
  alors que la factory mint E0001 — minter E0292 ou corriger ;
  `hir_checks/unsupported_features.rs:23` cite E0706 retiré.
- **U-004 suivi perf** : `__txtFormatDecimal` alloue un `i8[]` de
  20 octets par appel (ex-scratch pile) — à surveiller au prochain
  passage bench ; si chaud, réintroduire un scratch pile sûr.
- **Fuzz généreurs H2/H3** (`ast_gen`/`hir_gen`) : après l'oracle
  d'invariants (landé), valeur réelle — M-L chacun.

## 15. Audit-driven strategic chantiers

Large multi-week initiatives surfaced by `.claude/audit/sprint-0{1,2,3,4}/`
that have detailed plans on disk but no implementation yet. Each
bullet is a *chantier*, not a one-off task — pick the audit doc
when starting one for the full algorithmic plan.

### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source : `.claude/audit/exceptions/AXLE_CAPTURE_README.md`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `throws` clause
(consumes the clause, so callers don't need their own `throws`).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

### 15.2 Incremental build / function-level cache

Source : `.claude/audit/sprint-05/INCREMENTAL_BUILD_18_05_2026.md`.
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

Source : `.claude/audit/sprint-03/FUZZING_18_05_2026.md` (trimmed to the
residue — the base infra shipped). The `crates/axle_fuzz` workspace
exists (excluded from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`), the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed. Remaining, genuinely unbuilt:

- **Structured/type-directed generators** (`arbitrary`-based `ast_gen` /
  `hir_gen` / `ty_gen`) — the audit's largest deliverable; the shipped
  harnesses drive raw bytes through the real pipeline instead. (Also
  tracked in §0.2.)
- **`fuzz_roundtrip_source`** — O0-vs-O3 self-differential miscompile
  harness.
- **Triage tooling** (`triage.sh`, `classify.sh`, `update_regression.sh`)
  + auto-promotion of minimised crashes to `tests/regression/`.
- **Fuller oracle coverage** — only I-SEMA-3/5 and I-CG-3 are enforced
  today; the rest of the §5 invariant catalogue is aspirational.

### 15.4 Async follow-ups — reactor, scheduler, lifted gates

The two-world surface is shipped: `spawn` → `Task<T>` (`.join()` /
`.isAlive()`), `async fn` → `Future<T>` (`await`), real coroutine
state machines (`hir_passes/async_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- ~~Reactor / event loop + non-blocking IO~~ — SHIPPED: `poll(2)`
  reactor (`TaskEntry::Io` + `IoPollable`) for sockets, worker
  offload (`TaskEntry::Offload`) for files / DNS / HTTP, re-entry
  guards in the machines. Remaining refinements: epoll/kqueue for
  >1024 fds (poll(2) scales linearly), a bounded offload pool
  (thread-per-call today), Windows reactor (offload fallback today),
  and readiness-result reuse (the park's poll result is discarded;
  rounds re-attempt every op).
- **Lift the MVP structural gates** as the machine grows: E0721
  awaits-in-loops (needs CFG-level state conversion), E0722
  await-in-try/defer/synchronized (needs suspension-aware cleanup
  scopes), E0724 spawn-of-async (thread + coroutine composition).
- **Awaits inside lazy operands** (`&&` / `||` / `??` rhs, ternary /
  match-expression arms): `normalize` deliberately does not hoist
  through short-circuit positions; gate or implement.
- **Eager-IO short-circuit** — when `register_io_eager` resolves an IO
  instantly (loopback sockets, data already buffered), the state machine
  still yields back to the event loop and costs a full extra round before
  state_n+1 can consume the result. Root cause: the codegen always emits
  "call IO, transition to state N+1, return" — it never checks "is the
  IO already done? if so, continue inline". Fix: in `async_lowering`, if
  the IO future handle points to a Done entry at the re-entry guard site,
  elide the yield and fall through to the consuming state. This would
  reduce `await`-overhead from 2 rounds to 0 for instantly-resolved IOs,
  the dominant cost in the HTTP bench (3 IOs per request × 2 rounds = 6
  event-loop rounds that could be 0). Tracked because it requires a
  sema+codegen change, not a runtime change.
- **Liveness-minimised frames** — `async_lowering/frame.rs` hoists
  every local; a first-use..last-use vs await-position interval walk
  shrinks the frame (interface ready: `frame_resident` set).
- **Cancellation / drop of an unconsumed handle** — a never-awaited
  Future leaks its frame, a never-joined Task its join handle (same
  contract; documented).
- **Exception marshaling across spawn threads** — thread thunks stay
  lossy (the worker's pending slot dies with its TLS); coroutines
  propagate correctly by construction. Sharpen `may_throw`'s
  conservative Await taint while at it.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **`SOCK_NONBLOCK` is Linux/BSD-only** (`net/async_io_sys.rs`, behind
  `#[cfg(unix)]`): would fail to compile on Apple targets. macOS is not a
  CI target today (Linux + `x86_64-pc-windows-gnu`); when it becomes one,
  switch to `socket(2)` + `fcntl(O_NONBLOCK)` (portable POSIX).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Task<T>`/`Future<T>`; `HirAwaitTimeout` could carry
  an `AwaitRuntime` (it is Future-only today); `lower_async` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them); the E0724 spawn-of-async gate only checks `HirCallTarget::Function`,
  not `Method`.
- **Native-method receiver lock-step** — `build.rs` checks that each
  `native fn` symbol exists, but not that a non-`static` method's shim
  takes the `handle` receiver instance dispatch prepends. A shim that omits
  it compiles and then aborts on the first call (the `HttpClient`
  async-method crash, fixed by making those methods `static`). Extend the
  FFI lock-step to compare arity / receiver so the next such mismatch fails
  the build.

### 15.5 Syntax coherence sweep (85 propositions)

Source : `.claude/audit/sprint-03/SYNTAX_COHERENCE_18_06_2026.md`
§9 catalogue. 26 P0 + 33 P1 + 26 P2/P3 propositions. Shipped by the
concurrency-coherence pass: PROP-017 (the async surface is now real,
not spec-only), PROP-059 (dedicated `spawn builtin` E0713 message);
PROP-068 (async lambda parsing) stays gated on closures. P0
highlights :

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

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link_name` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/{math,random}`, `time/{time,datetime}`,
`system/{cli,env,log,process,sysinfo,system}` — each migrates onto the
§3.4 syscall layer when reached. Permanent-native (design decision, not
pending): `regex`, `concurrent/*`, `net` resolution, RNG global state,
`handles.rs` / runtime.

### 15.7 LSP handler taxonomy (optional)

`completion.rs` has been split into a `completion/` submodule and
`server.rs` is back within the 450-line cap (434 LoC), so the file-size
pressure is gone. The remaining (optional) step is foldering each
dispatcher handler into `handlers/{hover, completion, goto_def,
code_action, …}.rs` with a stable internal contract, so the future
Salsa layer (§7) can plug in per-handler. Low priority — no convention
violation outstanding.

### 15.8 Sema↔codegen contract P0 violations

Source : sprint-02 hir_builder ↔ codegen audit (git history).
Multiple weeks across several PRs.

Mostly resolved — §6.2's reconciliation closed the genuine residuals
(nonnull on params / field loads / local loads, call effects /
tail-position, auto-vectorize hints all sema-stamped; branch weights
and per-callee facts ruled N/A). What survives of this chantier is the
TBAA / alignment / Bool-Char-range trio: pure total functions of the
type today, to be stamped as an `AliasClass`/`AccessMetadata` only
when §6.3's hierarchical TBAA (A-1) lands. Tackle as part of §6.3.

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

The sprint-02 STALE list is cleared (full `.claude/docs` ↔ code sync,
every area). Open items:

- **`language.md` has no `struct` section** despite
  `tests/samples/compile_pass/structs/` (12 samples: value semantics,
  copy independence, nested field writes); the spec mentions `struct`
  only in passing (E0705 row, destructuring patterns).
- **`?.` (SafeNav) and `type` aliases** are lexed (`Token::SafeNav`,
  `Token::TypeAlias`) but undocumented in `language.md` — pin the
  implementation status and document the shipped surface.
- **`axle_project` has no README** while every other workspace crate
  has one (its `lib.rs` module doc is the only surface).
- **Dual `ErrorCode` enums** :
  `axle_diagnostics::code::ErrorCode` (family-numbered E0101…, W0101…
  + `legacy_name`, W-codes never emitted) coexists with
  `axle_sema::error::code::ErrorCode` (the E0xxx scheme the catalogue
  documents). Worth a consolidation decision.
- Sprint-04 syntax-coherence proposals PROP-006 / PROP-008 /
  PROP-015 / PROP-016 / PROP-017 / PROP-018 / PROP-020 / PROP-022
  / PROP-023 / PROP-025 / PROP-026 are pure doc fixes — bundle
  into one doc PR.
- `language.md` Error-handling section to be authored when `!`
  capture lands (§15.1).
- `simd/auto-vectorize.md` defers its not-covered list here — keep it
  in sync with `hir_passes::auto_vectorize` when the pass grows.

---

## 18. Multi-language benchmark infrastructure

Phase C (the benchmark runner) is shipped in-tree as `crates/axle_bench/`
(`axle bench --compare cpp,rust`, `axle profile`), and a multi-language
corpus already lives under `tests/bench/` (`mandelbrot`, `nucleotides`,
`http_server`, `arena_micro`, `simd_sort`, …). The standalone phased plan
was retired: Phases A and D–G assumed a 3-repo **GitLab** topology
(`axle-dev` / `axle-benchmarks` / `axle-website`) that was not adopted —
this repo ships the runner in-tree and uses GitHub Actions. The only live
backlog is **Phase B's named comparable suite** (`matmul_128`,
`primes_sieve`, `string_concat`, `fibonacci_recursive`, `nbody` + the
`ownership_chain` / `exception_polling` / `arena_alloc` micros), which do
not yet exist under those names. The greenfield sister-repo / website
phases below are kept only as the original sketch — treat the GitLab/CI
specifics as obsolete.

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

## 19. Multi-crate / workspaces — follow-ups

Rust-style multi-crate landed: `axle.toml` `[workspace] members` +
`[package] kind = "bin"|"lib"`, the crate dependency graph
(`axle_project::workspace`, cycle-detected + topo-ordered),
`resolve_workspace` (per-crate merge keeping cross-crate `use`),
`axle_sema::analyze_workspace` (per-crate namespace via the IdTable
`base`/`local` split, `ExportTable` for `pub` visibility, cross-crate
`use dep::Item` + qualified `dep::item(..)`, crate-symbol mangling
`__axle_crate_<crate>_<item>` for non-root crates), `axle build` workspace
path, `axle new --lib`. Two crates may declare the same bare name; E0027
(item not found) / E0028 (item not `pub`) gate cross-crate references.

Open follow-ups (none blocking):
- **LSP cross-crate** (Phase 6, deferred): the LSP per-file model
  (`axle_project::unit` / `model::build_unit`) still folds cross-crate
  `use` in with `keep_cross_crate=false` (blanked), so hover/completion
  resolve **within** a crate but not across the boundary. Needs the
  workspace graph + `ExportTable` threaded into the span-preserving unit
  builder. No regression today — cross-crate editor resolution simply
  isn't offered yet.
- **`axle new --workspace`**: scaffold a root `[workspace] members = […]`
  + member dirs. Pure sugar — a workspace already works by hand
  (`axle new` bin + `axle new --lib` deps wired via `[dependencies]`).
- **Qualified cross-crate *type* without `use`** (`dep::Type` in type
  position): only the `use dep::Type;` form resolves cross-crate types
  today; the inline qualified-type path falls through to E0014. Wire it
  in `types::resolve_named` via `ctx.resolve_crate_item` when a path
  root is a dep alias.
- **E0026 (unknown crate alias)**: retired before landing — an unknown
  `use foo::x` root falls back to the opaque-import path and a qualified
  `foo::x()` to callee-not-callable. Re-introduce a dedicated diagnostic
  if the fall-through proves confusing in practice.
- **Stdlib `use` aliases are workspace-global** in a multi-crate build
  (the `base` view is shared): `use std::io::println as p` in crate A
  makes `p` visible in crate B too. Benign (same stdlib everywhere); make
  per-crate if it ever bites.
- **git / registry dependencies**: `Dependency` is path-only; the enum is
  shaped for future `git`/registry sources + SemVer resolution.
- **Java-style visibility deprecation**: `public`/`private`/`protected`
  still parse (mapped to the same `Visibility`); migrate samples to `pub`
  and eventually drop the Java keywords.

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
