# Type layout, dispatch, and refcounting

Ten stamps coordinate object layout, class hierarchy, RTTI headers, and refcounting behavior.

## `subclass_closure`

The inheritance closure, for **both** circuits, populated once after the
type table is finalised. One analysis, two stamps, and the two differ in a
way a reader must not get wrong.

| Stamps onto | Field | Shape |
|---|---|---|
| `HirProgram` | `subclass_closure: HashMap<TypeId, Vec<TypeId>>` | exceptions, **inclusive** |
| `HirTypeDef::Class` | `ClassFacts::descendants` | classes, **strict** |

The asymmetry follows from what each default has to mean. `catch_closure`'s
miss answer is `[expected]`, so an inclusive list must contain the parent or
a registered exception would stop catching itself. `descendants` defaults to
**empty** on every class nothing analysed, and an empty *inclusive* list
would fold `x is C` to `false` for an `x` that is plainly a `C` — so it is
strict, and empty reads as "accepts only `C`", which is the conservative
direction. **A reader of `descendants` adds the target itself.**

Each entry `subclass_closure[parent]` lists `parent` itself followed
by every **exception** whose `base` chain reaches `parent`, in
declaration order. Codegen's exception dispatch reads it through the
`HirProgram::catch_closure(expected) -> Vec<TypeId>` query (O(1) per
catch, falling back to `[expected]` for an unregistered id) instead of
recomputing the transitive exception subclass closure per catch arm (O(N×K)
for N exceptions and K catches) or holding its own `catch_id_set` in codegen
state.

**One scan, two filters.** The inverse-`base` index spans both variants —
exceptions and classes — in a single worklist, and the *filter* at each stamp is
what keeps a member of one circuit out of the other's answer. An exception is
dispatched by `catch`, never by reading an object tag, and its hierarchy is
rooted at `Exception`; a class is the reverse, so the two circuits stay separate
by construction.

**Order is part of the stamp.** Every descendant list is sorted by `TypeId`, and
`subclass_closure[parent]` puts `parent` ahead of it: both consumers emit a
`(tag == c1) || …` chain whose boolean is order-independent but whose IR is not,
so a stable order keeps a build from differing from itself.

**A class minted after this pass.** `trait_box_synth` runs later in the analyses
table and pushes a coercion box class; it is declared `base: None` with nothing
deriving from it, so the empty `descendants` default is its correct set. A pass
that synthesised a class *into* an existing hierarchy would have to refresh this
stamp after it — the schedule row order is what says when the answer is final.

## `rtti_layout`

Which classes may **drop** their leading `__type_id` RTTI header. A
class's tag is read at exactly two sites — an `x is T` check and a trait
method dispatch, both loading the leading word off the object pointer — so
a class whose objects reach neither never has its tag read and can lay out
with no header, halving a small leaf (`{ i32 tag, i64 v }` → `{ i64 v }`)
and eliding its per-allocation tag store.

| Stamps onto | Field | Shape |
|---|---|---|
| `HirTypeDef::Class` | `ClassFacts::rtti: RttiLayout` | `Tagged` / `Tagless` |

A class is tagless iff it is a non-throwable `Class` that is: not in any
inheritance relationship (no `base`, not a base), not a trait implementer
(absent from `trait_dispatch_rows` / `trait_impl_closure`), never the receiver of
a `TypeCheck`, and **not a stdlib class** (`stdlib_classes` — its layout is
frozen in `stdlib.bc`, so the user unit must reproduce the header). The
pass reasons over the *negative* set and writes every class, so an un-run
pass leaves each one `Tagged` — the safe default, since a class wrongly
reported tagless would have its first field read as a type id. The
positive spelling is what consumers read; the pass is a **no-op during the
stdlib self-build**
(`is_stdlib_build`) so `stdlib.bc` and every user unit agree on the shared
layout. Codegen reads it only through `ProgramCodegen::class_has_rtti_header`
/ `class_carries_tag` (`rtti_tag`), which gate the slot, the field-index
shift, and the tag stamp together. Throwable classes are never tagless: they keep
the trailing-tag `ExceptionPayload` ABI regardless, and their catch dispatch
matches by `subclass_closure` name, not by reading the object tag.

## `field_inline` + `field_layout` — where a field sits, and what sits in it

Three side tables on `HirProgram`, keyed by `TypeId` rather than `HirNodeId`, so
the copying hazard in the preamble does not apply: a type is not spliced or renumbered.

| Table | Stamped by | Read by |
|---|---|---|
| `layout_repr: HashMap<TypeId, LayoutRepr>` | `type_def::{class,struct_}`, from the `extern "<abi>"` marker (`CPacked` when `@layout(packed)` joins it) | both passes below — it is the author's refusal of each |
| `inline_fields: HashMap<TypeId, HashSet<u32>>` | `hir_analyses::field_inline` | `decl_types`, `mem::field`, `assignment`, `alloc::free` |
| `field_slots: HashMap<TypeId, Vec<u32>>` | `hir_analyses::field_layout` | `ProgramCodegen::phys_field_index`, the single translation point |

The ordering is a requirement, not an accident: `field_inline` decides which
owned children fold into their parent, and `field_layout` then packs a field set
whose widths that decision has already changed. The schedule states the
dependency (`field_layout` requires `field_inline`, which requires
`rtti_layout`); running them the other way packs the shape that the fold is
about to invalidate.

**Absence is the identity in both directions.** A type with no `field_slots`
entry is laid out in declaration order; a `(type, field)` pair absent from
`inline_fields` is a pointer field allocated separately. So an un-run pass reads
as the unoptimised answer, never as a wrong one — the polarity every stamp in
this file is chosen for.

All three are hashed by `hash_side_tables` (`axle_hir::program::fingerprint`),
and the reason is worth stating: neither pass touches a `HirField`, so the body
walk that produces the rest of the fingerprint cannot see their effect. Without
these three entries `pass::watch` reports both passes as **inert** on every type
they rearranged — a pass that did its work and was recorded as having done
nothing. `inline_fields` is flattened to `(type, field)` pairs before hashing
rather than hashed as map entries, because a `HashSet`'s iteration order is not
a fact about the program and rendering it whole would move the number when
nothing did.

Full rules — the gate's refusal clauses, the lending proof, the alignment rank,
and why `extern "C" struct` / `extern "C" class` is an exclusion the compiler cannot
infer — in [`../object-layout.md`](../object-layout.md).

## `thread_locality`

Per-**class** proof that a `Shared<T>` handle never crosses a `spawn`
boundary, so its strong-count traffic can drop from an atomic
increment/decrement to a plain load/add/sub/store. Runs **after**
`trait_dispatch_rows` (it resolves a `spawn` through a trait-typed receiver to
every concrete override via the finalised dispatch table).

| Stamps onto | Field |
|---|---|
| `HirExprKind::RefcountInc` / `RefcountDec` | `atomicity: RefcountAtomicity` (`Atomic` default / `Plain`) |
| `ArrayElementCleanup::RefcountDec` (a `FreeArray` / `ReclaimSlot` slot cleanup) | the same `atomicity` field |
| `HirProgram` | `thread_local_shared_classes: HashSet<TypeId>` — the raw per-class set, for the handful of codegen sites with no HIR refcount node to stamp (a bare-pointer inc/dec on a value already in hand: a closure capture, an env-drop, `Shared::try_unwrap`) |

The stamp is per-**class**, not per-allocation: two aliases of the same
class read the same fact, so aliasing / reassignment can never inc
atomically at one site and non-atomically at another — the same
CONV-001 discipline as `idx_signedness`.

**Algorithm** (`hir_analyses/memory/thread_locality/`): compute an `escaping`
class set, then `thread_local = universe \ escaping`.

1. **Seed from every `Spawn` site** (`seed::seed_spawn_sites`) — the
   spawned argument's own static class, plus every param / return /
   receiver class of the spawn's resolved target(s): a direct call
   (resolved through the shared `OwnershipFacts`), a virtual/trait
   dispatch (every concrete override in `trait_dispatch_rows`), an explicit
   constructor target, or a `spawn new Class(args)` allocation (recovered
   via `HirExpr::allocation_ctor_type`, since it lowers directly to a
   `HeapAlloc`, never a `Call`).
2. **Seed from every foreign-bodied (`extern "C"`) function's signature**
   (`seed::seed_native_functions`) — the FFI boundary is a thread channel
   this analysis cannot see through (the runtime side may hand the value
   to an OS thread the HIR has no view of), so every `extern "C" fn`'s
   params/return are conservatively escaped.
3. **Close over the class-field graph** (`seed::close_over_field_graph`)
   — a bounded worklist walk from every seeded class over its fields
   (including inherited ones, via `HirProgram::base_chain`) and enum
   variant payloads. A field that is (or is an array of) a class pushes
   that class onto the worklist; a field that is specifically
   `Shared<D>` / `Weak<D>` additionally marks `D` itself as escaping (the
   shared block is reachable from an already-escaping object graph). The
   descent is **composite-aware**: it peels the pointer / array wrappers *and*
   the `Tuple` / `Task` / `Future` carriers, so a `Shared<D>` hidden in a
   `(Shared<D>, i32)` tuple field or a `Future<Shared<D>>` is not dropped by a
   single-class peel. That is load-bearing — missing it would promote `D` to a
   non-atomic count it shares across threads, a torn count and a double free.
4. **Bound to the `universe`** (`stamp::collect_universe`) — every class
   named by a `RefcountInc` / `RefcountDec` / `SharedAlloc` node, an
   `ArrayElementCleanup::RefcountDec` slot cleanup (including the cleanups
   a raising node carries on its own unwind edge, the synthesized
   post-call unwind edge), or a `Shared<D>` / `Weak<D>` field type
   anywhere in the program. A class outside this set is never looked up
   by codegen, so including or excluding it is a no-op — bounding to it
   just keeps the stamped set small.

`thread_local = universe \ escaping` is then stamped in place
(`stamp::stamp_atomicity`) onto every refcount node and slot cleanup —
including the unwind-edge cleanups a raising node carries, so a class's
normal-exit and unwind-edge decrements never disagree — and the raw set is
stored on `HirProgram::thread_local_shared_classes`.

**Conservative by construction**: the seeds and the field-graph closure
only ever *add* to `escaping`, never remove from it, so a class this pass
cannot fully account for stays on the safe (atomic) path. No
`analyses_run` bit — an empty output (an un-run pass, or a program with
no `Shared<T>` at all) keeps every class on the atomic path, which is
always correct, merely unoptimised, like `range` / `div_guard` /
`trait_box_synth`.

**Soundness precondition**: `spawn` and `extern "C" fn` are the only thread
channels this analysis models. A covert channel — any other mechanism
that could hand a `Shared<T>` handle to a second thread outside those two
surfaces — would make a `Plain`-stamped class unsound.

## `shared_weak_usage`

Whole-program proof that no `Weak<T>` can exist, unlocking the direct
last-strong-drop free.

| Stamps onto | Field |
|---|---|
| `HirProgram` | `program_weak_free: bool` |

`true` iff no `HirExprKind::Downgrade` node and no `HeapWeak` type appear
anywhere in the program. A `Weak` only comes from `Shared::downgrade`, and the
stdlib is itself `Weak`-free, so a program with neither can never hold a weak
reference: every shared object's weak count is invariably `1`. Codegen's
last-strong drop (`alloc::refcount::emit_refcount_dec_with_drop`) then releases
the block through `axle_shared_dealloc` (a bare `dealloc`) instead of
`axle_shared_free` (an atomic weak decrement + `Acquire` fence) — the codegen
`Acquire` fence guarding the cross-thread strong hand-off is unchanged, so only
*which* free runs differs, never the synchronisation. Conservative and stored
positively, so an un-run analysis leaves it `false` (the full weak-aware free —
the safe default).

## `address_taken`

Program-level stamp: `HirProgram::address_taken: HashSet<FunctionId>` —
the functions referenced **other than as the callee of a direct call**,
which codegen must keep on the C calling convention. Runs last (after
`trait_dispatch_rows` fills the dispatch table and async lowering stamps
`async_frame`) and unions the three indirect-reference edges the current
HIR surface admits:

- every `FunctionId` in a `trait_dispatch_rows` slot — trait dispatch selects
  the concrete body by the receiver's `__type_id` and calls it `ccc`;
- every `spawn` target (the walked `Spawn` inner call / `new Class`
  ctor) — the synthesised `__axle_spawn_thunk_*` calls it `ccc`;
- every async resume function (`async_frame.is_some()`) — driven only
  through the runtime's `axle_coro_create` function pointer.

Codegen's calling-convention policy reads this set: an `Internal`,
non-address-taken **free** function is stamped LLVM `fastcc` on its
definition (`functions/declare.rs`) AND every direct call site
(`expr/calls.rs`), through the single `is_fastcc_eligible` predicate — a
decl↔call convention mismatch is UB, so both sides gate on the identical
fact (CONV-001). Constructors / destructors / methods stay `ccc` (they
are invoked through direct paths outside the call lowerer); a function in
`address_taken` stays `ccc` on both sides. An empty set (un-run pass)
keeps every function `ccc` — correct, merely unoptimised.

## `intrinsic_lowering`

Per-function stamp on every faithful-libm `extern "C" fn` binding. Reads
`HirFunction::link_symbol` and, when the symbol is one of the
whitelisted 1:1 IEEE operations (`sqrt` / `fabs` / `floor` / `ceil` /
`trunc` — the single source of truth is `axle_common::abi::libm_symbol`),
stamps `HirFunction::intrinsic: Option<IntrinsicLowering>` with the
matching variant; every other function keeps `None`.

Codegen's function-call lowerer reads `callee.intrinsic` off the
resolved callee: a `Some(kind)` emits the `@llvm.<op>.f64` intrinsic on
the single `f64` argument (one native `sqrtsd` / `vroundsd` / …)
instead of a `call @<sym>` into libm — the `clang` / `gcc` / `rustc`
lowering. Codegen never inspects the symbol name to pick the intrinsic
(CONV-001); the choice is the stamped fact.

Scope is deliberately narrow: only the faithful single-`f64` rounding /
sign / root operations, where the LLVM intrinsic is a
correctness-preserving identity for the libm symbol. The
transcendentals (`sin` / `exp` / `pow` / …) are excluded — their
`@llvm.*` forms still lower to a libm call **and** carry distinct errno
/ precision contracts, so there is no speed win and a real risk of
semantic drift.

## `atomic_lowering`

Per-function stamp on the native stub of every stdlib atomic-cell method
(`AtomicI32`, `AtomicI64`, `AtomicBoolean`: `get`, `set`, the counter steps,
`compareAndSet`, `swap`). Reads `HirFunction::link_symbol` and, when
`AtomicLowering::for_symbol` recognises it (the symbols are
`axle_common::abi::atomic_symbol`'s), writes `HirFunction::atomic_lowering`
through `set_atomic_lowering`: the cell width and the operation. Every other
function keeps `None`; a non-native function is skipped whatever its name.

Codegen's call lowerer reads the stamp off the resolved callee and emits the
hardware atomic at the call site, behind a null guard, instead of a `call` into
the shim. It is a sibling of `intrinsic_lowering` and not a variant of it: that
table doubles as the pure-call whitelist, which an operation on shared memory
must stay out of. The field is serialised in `stdlib_meta.bin`, so adding it bumped
the schema version.

## `upsert_role`

`HirFunction::upsert_role: Option<UpsertRole>`, stamped by
`hir_builder::function::upsert_role` from the author's
`@upsert("lookup" | "insert" | "probe" | "slot_read" | "slot_write")`
annotation on a container method.

It is not read by codegen. It is read by `hir_passes::upsert_idiom`, which fuses
a lookup followed by an insert on the same container into a single probe — so
the stamp is what tells a *transform* which method plays which part. The
alternative, matching on method names, makes the fusion a property of what a
container's author called `get`.

It is hashed with the rest of `HirFunction`'s facts for the same reason the
layout tables are: a stamp nobody hashes is a pass reported as inert. Mechanics
in [`../../pipeline/overview.md`](../../pipeline/overview.md) §`upsert_idiom`.

## `ffi_string_ownership`

Per-function flag on every `HirLocal` that holds an owned `AxleString`
returned from a `#[axle_native]` shim. Stamps
`HirLocal::owns_ffi_string: bool`. Codegen emits the runtime
`axle_string_free` of the underlying buffer at function exit for
stamped locals.

A candidate is disqualified (flag dropped) when it is reassigned,
returned, parked in a longer-lived aggregate / non-local lvalue, handed to
a callee that retains it, reached by a `spawn` launch, aliased into another
binding (`let o = s`, `out = seg`), or has its address taken. The move case
is [`arg_is_moved`], a
per-callee policy on top of the shared
`axle_hir_facts::ownership::retention::OwnershipFacts`. It answers by kind
of callee: a **builtin** off its append-only retention row (none retains,
so `Console::print(s)` leaves `s` owned by this scope); a declared **`own`**
parameter, or **any `async`** callee (whose frame keeps every argument it is
handed), moves the buffer; a callee with **no body** — a native shim,
whichever call-target spelling — is cleared by its declared signature (a
borrowed `AxleString` parameter is a view the shim copies out of when it
retains); and a callee **with a body** is moved unless a per-parameter proof
clears it, since only stdlib collection mutators carry the precise
`container_move` stamp and a bodied method can otherwise park a borrowed
argument in an owned field. This is the table and the proof the escape
promoter also reads, so a string handed to an `own` parameter is never freed
both by the callee and by this pass's scope-exit `axle_string_free`. When no
proof exists — an async body, a carried stdlib body, an unresolvable target
— the buffer is treated as retained, so the flag drops: dropping the flag
leaks (memory-safe), while keeping it would free a pointer the callee still
holds — a use-after-free. The conservative direction is always to drop.

The ownership flag lives on the HIR (`HirLocal::owns_ffi_string`),
read off the field — codegen keeps no `EmitState` mirror set.

The candidate rule follows the owned *value*, not one syntactic shape: a local
is flagged when its type is `string`, its initialiser produces an owned buffer —
a `+` concatenation, a `Call` to a native `string` shim, a call to a user
function proven `returns_owned_string`, or an `await` (or `.timeout(ms)`) of a
launch proven to hand its `String` over — it is never reassigned (no `Assign` /
`Compound` / `IncDec` targeting it), and its value never leaves the scope. So
`let s = (i64ToString(n) + "\n").repeat(k)` is flagged exactly as
`let s = native()` is. Anything broader risks a double free (reassignment
discards the old owned pointer) or a free of a value the caller now owns (a
return transfers ownership).

**Loop bodies and async frames** are where the flag must be read off the scope
that owns it. A candidate declared in a loop body is freed at the loop back-edge
— and on every `break` / `continue` — not only at function exit: the loop builder
frees each owned-string slot registered inside the body before branching back,
then nulls the slot so the exit sweep re-reads null. In an `async fn` the flagged
locals become coroutine-frame fields, recorded on
`HirFunction::async_frame_drops` and released by the runtime's
`teardown_coro_frame` on the completion, exception and cancel paths — a flag
missed there leaks one buffer per coroutine, not per scope. The frame is the sole
releaser of such a string: nothing in the body frees it, so
`async_lowering::release_nulling` (whose evidence is a release statement in the
body) cannot find it, and the flag has to carry it. A local handed to a `throw`
on one path keeps the flag for the same reason — the frame still owns it on the
paths that do not throw — and `async_lowering` clears the slot as the throw
hands the buffer to the exception (`null_thrown_owned_fields`), so the teardown
cannot free it under the `catch`.

## See also

- `../lowering-stamps.md` — the master index
- `object-layout.md` — `field_inline` + `field_layout` in full
- [`../../../memory/tiers/shared-refcount.md`](../../../memory/tiers/shared-refcount.md) — `Shared<T>` / `Weak<T>` lifecycle, `thread_locality` guard
- [`../../../codegen/lowering/exceptions.md`](../../../codegen/lowering/exceptions.md) — exception dispatch codegen
- [`../../../codegen/lowering/memory.md`](../../../codegen/lowering/memory.md) — field/layout codegen consumer
