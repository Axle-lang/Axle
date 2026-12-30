# Type layout, dispatch, and refcounting

**What.** The stamps that decide how an object is laid out in memory, how a
class hierarchy is dispatched, and how reference counts are updated and freed.

**Why.** Each of these facts changes the emitted IR and the bytes at runtime. A
wrong layout reads a field from the wrong offset, a wrong dispatch set runs the
wrong body, and a wrong refcount is a torn count or a double free. Codegen must
therefore read them and never derive them (CONV-001).

**How.** A sema step writes each stamp onto a field of the HIR or of `HirProgram`, and a later
reader takes it from there. The reader is codegen for most, and a sema pass for a few:

```text
sema pass  ──writes──▶  HIR field / side table  ──read by──▶  codegen or a later pass
```

| Question | Section |
|---|---|
| What does `catch` or `is` accept? | [`subclass_closure`](#subclass_closure) |
| Why is there a type-id header, or not? | [`rtti_layout`](#rtti_layout) |
| Where does a field sit? | [`field_inline` + `field_layout`](#field_inline--field_layout--where-a-field-sits-and-what-sits-in-it), [object layout](../object-layout.md) |
| Why is a refcount atomic? | [`thread_locality`](#thread_locality), [`shared_weak_usage`](#shared_weak_usage) |
| Why does a class get a count or leak? | [`object_sharing`](#object_sharing) |
| Why is a call `ccc`, or polled? | [`address_taken`](#address_taken), [`call_convention`](#call_convention), [may-throw](../effects/may-throw.md) |
| Why is a libm call not an intrinsic or a kernel? | [`intrinsic_lowering`](#intrinsic_lowering), [`CallSiteFacts::vector_math`](#callsitefactsvector_math) |
| Who frees an FFI string? | [ffi string ownership](../effects/ffi-string-ownership.md) |

## The stamps at a glance

| Stamp | Field | Writer pass | Reader (codegen) | Meaning |
|---|---|---|---|---|
| `subclass_closure` | `HirProgram.subclass_closure` (exceptions, inclusive) and `ClassFacts.descendants` (classes, strict) | `hir_analyses::dispatch::subclass_closure` | `catch_closure`, `read::class::hierarchy::descendants` | the types an `is` test or a `catch` accepts |
| `rtti_layout` | `ClassFacts.rtti: RttiLayout` | `hir_analyses::layout::rtti_layout` | `read::class::keeps_rtti_header`, `ProgramCodegen::class_has_rtti_header` | whether the leading `__type_id` header exists |
| `field_inline` | `HirProgram.inline_fields` | `hir_analyses::layout::field_inline` | `read::class` | which owned children live inside their parent |
| `field_layout` | `HirProgram.field_slots` | `hir_analyses::layout::field_layout` | `ProgramCodegen::phys_field_index` | the physical slot of each field |
| `object_sharing` | `ClassFacts.sharing`, `HirProgram.ownership_proofs` | `hir_analyses::memory::object_sharing` (a transform row) | the field cleanups chosen after it | whether a class needs a count |
| `thread_locality` | `RefcountInc` / `RefcountDec` `atomicity`, `HirProgram.thread_local_shared_classes` | `hir_analyses::memory::thread_locality` | `read::memory::refcount_atomicity`, the refcount emitters | whether a `Shared<T>` count may be updated without atomics |
| `shared_weak_usage` | `HirProgram.program_weak_free` | `hir_analyses::memory::shared_weak_usage` | `alloc::refcount::dec::free_role` | whether the last strong drop may use the bare dealloc |
| `address_taken` | `HirProgram.address_taken` | `hir_analyses::memory::address_taken` (after `trait_dispatch_rows` and machine lowering) | `hir_analyses::abi::call_convention`, `hir_analyses::effects::failure_record`, `hir_analyses::abi::window_claims` | which functions are reached other than by a direct call |
| `call_convention` | `HirFunction.call_convention` (`CallConvention`) | `hir_analyses::abi::call_convention` (after `address_taken`) | `optimization::attrs::call_conv::is_fastcc_eligible`, with the build's linkage | whether the definition and every direct call may carry `fastcc` |
| `failure_record` | `HirFunction.failure_record` (`FailureRecord`) | `hir_analyses::effects::failure_record` (after `may_throw` and `address_taken`) | `read::function::takes_failure_slot`, with the build's linkage | whether the signature may carry the failure transport: it can raise and every caller is a direct call |
| `intrinsic_lowering` | `HirFunction.intrinsic` | `hir_analyses::dispatch::intrinsic_lowering` | the function-call lowerer (`ops::float_intrinsic`) | which libm bindings lower to an `@llvm` intrinsic |
| primitive method dispatch | `CallSiteFacts.vector_math` | `hir_builder` (`try_numeric_method`) | the function-call lowerer (`ops::vector_math`) | which method calls compute a routine the runtime also carries as a vector kernel |
| primitive method dispatch | `CallSiteFacts.int_extremum` | `hir_builder` (`try_numeric_method`) | sema: the interval interpreter and the relational graph (codegen reads none) | which signed `min` / `max` call returns one of its two operands |
| `atomic_lowering` | `HirFunction.atomic_lowering` | `hir_analyses::dispatch::atomic_lowering` | the call lowerer | which stdlib atomic-cell stubs lower to a hardware atomic |
| `upsert_role` | `HirFunction.upsert_role` | `hir_builder::function::upsert_role` (from the author's annotation) | `hir_passes::idioms::upsert_idiom` (a transform, not codegen) | which container method plays which part of an upsert |
| `owns_ffi_string` | `HirLocal.owns_ffi_string` | `hir_analyses::memory::ffi_string_ownership` | `read::local::owns_ffi_string` | the scope owns an `AxleString` and must free it on exit |

## `subclass_closure`

The inheritance closure, for **both** circuits, populated once after the type
table is finalised. One analysis writes two stamps, and the two differ in a way a
reader must not get wrong.

| Stamps onto | Field | Shape |
|---|---|---|
| `HirProgram` | `subclass_closure: HashMap<TypeId, Vec<TypeId>>` | exceptions, **inclusive** |
| `HirTypeDef::Class` | `ClassFacts::descendants` | classes, **strict** |

The asymmetry follows from what each default has to mean.

| List | Miss answer | So it is |
|---|---|---|
| `catch_closure` (exceptions) | `[expected]` | inclusive: it must contain the parent, or a registered exception would stop catching itself |
| `descendants` (classes) | **empty** on every class the analysis did not reach | strict: an empty *inclusive* list would fold `x is C` to `false` for an `x` that is plainly a `C` |

**A reader of `descendants` adds the target itself.**

Each entry `subclass_closure[parent]` lists `parent` itself, followed by every
**exception** whose `base` chain reaches `parent`, in declaration order. Codegen's
exception dispatch reads it through the `HirProgram::catch_closure(expected)` query
(O(1) per catch, falling back to `[expected]` for an unregistered id). Without the
stamp, every catch arm would recompute the transitive subclass closure.

```text
inverse-base index (one scan)
   ├── filter: exceptions ─▶ subclass_closure[parent]   (inclusive)  ─▶ catch_closure
   └── filter: classes    ─▶ ClassFacts.descendants      (strict)     ─▶ x is C
```

**One scan, two filters.** The inverse-`base` index spans both variants in a single
worklist. The filter at each stamp keeps a member of one circuit out of the other's
answer. An exception is dispatched by `catch`, never by reading an object tag, and
its hierarchy is rooted at `Exception`. A class is the reverse, so the two circuits
stay separate by construction.

**Order is part of the stamp.** Every descendant list is sorted by `TypeId`, and
`subclass_closure[parent]` puts `parent` first. Both consumers emit a
`(tag == c1) || …` chain whose boolean is order-independent but whose IR is not,
so a stable order keeps a build reproducible.

**A class minted after this pass.** `trait_box_synth` runs later in the analyses
table and pushes a coercion box class. It is declared `base: None` with nothing
deriving from it, so the empty `descendants` default is its correct set. A pass
that synthesised a class *into* an existing hierarchy would have to refresh this
stamp after it. The row order in the schedule says when the answer is final.

## `rtti_layout`

Which classes may **drop** their leading `__type_id` RTTI header. A class's tag is
read at exactly two sites: an `x is T` check and a trait method dispatch. Both load
the leading word off the object pointer. A class whose objects reach neither site
never has its tag read, so it can lay out with no header. A small leaf such as
`{ i32 tag, i64 v }` becomes `{ i64 v }`, and its per-allocation tag store is elided.

| Stamps onto | Field | Shape |
|---|---|---|
| `HirTypeDef::Class` | `ClassFacts::rtti: RttiLayout` | `Tagged` / `Tagless` |

A class is tagless iff it is a non-throwable `Class` that is:

- not in any inheritance relationship (no `base`, and not a base);
- not a trait declarer (no `traits`, absent from `trait_dispatch_rows` and `trait_impl_closure`);
- never the receiver or the target of a `TypeCheck`;
- **not a class whose layout is frozen in `stdlib.bc`**, which a user unit must reproduce.

| A class listed in `stdlib_classes` | Layout |
|---|---|
| any class but a unit-local generic instance | frozen: keeps the header |
| a generic instance with type arguments and every method defined in this unit | free to drop it |
| such an instance a value can carry across the `stdlib.bc` boundary (`stdlib_boundary_classes`) | frozen |

The pass reasons over the *negative* set and writes every class. An un-run pass
therefore leaves each class `Tagged`, which is the safe default. A class wrongly
reported tagless would have its first field read as a type id. The positive
spelling is what consumers read.

During the stdlib self-build the pass stamps every class `Tagged`
(`is_stdlib_build`), so `stdlib.bc` and every user unit agree on the shared layout.
Codegen reads the stamp through `read::class::keeps_rtti_header`. That reader feeds
`ProgramCodegen::class_has_rtti_header`, which gates the slot, the field-index shift
and the tag stamp together. `ProgramCodegen::class_carries_tag` (`types/rtti_tag.rs`) adds the
throwable case to that gate for the allocation-side tag store. Throwable classes are never tagless. They keep the
trailing-tag `ExceptionPayload` ABI, and their catch dispatch matches by
`subclass_closure` name, not by reading the object tag.

## `field_inline` + `field_layout` — where a field sits, and what sits in it

Three side tables on `HirProgram`, keyed by `TypeId` rather than `HirNodeId`: a
type is not spliced or renumbered, so the copying hazard does not apply.

| Table | Stamped by | Read by |
|---|---|---|
| `layout_repr: HashMap<TypeId, LayoutRepr>` | `hir_builder::type_def::layout_decl`, from the `extern "<abi>"` marker (`CPacked` when `@layout(packed)` joins it) | both passes below: it is the author's refusal of each |
| `inline_fields: HashMap<TypeId, HashSet<FieldIndex>>` | `hir_analyses::layout::field_inline` | `read::class::layout` (`read/class/layout.rs`), its only reader |
| `field_slots: HashMap<TypeId, Vec<u32>>` | `hir_analyses::layout::field_layout` | `ProgramCodegen::phys_field_index`, the single translation point |

```text
rtti_layout ─▶ field_inline ─▶ inline_fields ─┐
                                              ├─▶ field_layout ─▶ field_slots ─▶ phys_field_index
layout_repr (author's refusal) ───────────────┘
```

The ordering is a requirement. `field_inline` decides which owned children fold
into their parent. `field_layout` then packs a field set whose widths that
decision has already changed. The schedule states the dependency (`field_layout`
requires `field_inline`, which requires `rtti_layout`). Running them the other way
would pack the shape the fold is about to invalidate.

**Absence is the identity in both directions.** A type with no `field_slots` entry
is laid out in declaration order. A `(type, field)` pair absent from `inline_fields`
is a pointer field allocated separately. An un-run pass therefore reads as the
unoptimised answer, never as a wrong one.

All three are hashed by `HirProgram::hash_side_tables` (`axle_hir`, `program/table_fingerprint.rs`).
Neither pass touches a `HirField`, so the body walk that produces the rest of the
fingerprint cannot see their effect. Without these entries the pass observer would
report both passes as inert on every type they rearranged.
`inline_fields` is flattened to `(type, field)` pairs before hashing, because a
`HashSet`'s iteration order is not a fact about the program.

The full rules (the gate's refusal clauses, the lending proof, the alignment rank,
and why `extern "C" struct` / `extern "C" class` is an exclusion the compiler
cannot infer) are in [`../object-layout.md`](../object-layout.md).

## `thread_locality`

A per-**class** proof that a `Shared<T>` handle never crosses a `spawn` boundary.
Where the proof holds, its strong-count traffic drops from an atomic
increment or decrement to a plain load, add, sub and store. The pass runs **after**
`trait_dispatch_rows`, because it resolves a `spawn` through a trait-typed receiver
to every concrete override in the finalised dispatch table.

| Stamps onto | Field |
|---|---|
| `HirExprKind::RefcountInc` / `RefcountDec` | `atomicity: RefcountAtomicity` (`Atomic` default, or `Plain`) |
| `ArrayElementCleanup::RefcountDec` (a `FreeArray` or `ReclaimSlot` slot cleanup) | the same `atomicity` field |
| `HirProgram` | `thread_local_shared_classes: HashSet<TypeId>`, the raw per-class set |

The raw set exists for the codegen sites that have no HIR refcount node to stamp: a
bare-pointer inc or dec on a value already in hand, such as a closure capture, an
env drop, or `unshare`.

The stamp is per-**class**, not per-allocation. Two aliases of one class read the
same fact, so aliasing or reassignment can never increment atomically at one site
and non-atomically at another. This is the same CONV-001 discipline as
`idx_signedness`.

**Algorithm** (`hir_analyses/memory/thread_locality/`). Compute an `escaping` class
set, then `thread_local = universe \ escaping`.

A declared type is not the object behind it. Every class that escapes brings every class an
instance declared as it may be (`DynamicTypes`: subclasses, and the classes implementing a
trait), at the seeds and along the field graph.

1. **Seed from every `Spawn` site.** The spawned argument's static class is seeded,
   along with every parameter, return and receiver class of the spawn's resolved
   target. A direct call, a trait dispatch (every concrete override) and a
   `spawn new Class(args)` allocation are all covered.
2. **Seed from every body-less `extern "C"` function signature.** The FFI
   boundary is a thread channel this analysis cannot see through, so every
   `extern "C" fn` parameter and return is conservatively escaped.
3. **Close over the class-field graph.** A bounded worklist walk from every seeded
   class, over its fields (including inherited ones) and enum variant payloads. A
   field that is, or is an array of, a class pushes that class. A field that is
   specifically `Shared<D>` or `Weak<D>` also marks `D` as escaping. The descent is
   composite-aware: it peels the pointer and array wrappers and the `Tuple`, `Task`
   and `Future` carriers. A `Shared<D>` hidden in a `(Shared<D>, i32)` tuple field
   therefore still escapes `D`. Missing it would give `D` a non-atomic count shared
   across threads, which is a torn count and a double free.
4. **Bound to the universe.** The universe is every class named by a refcount node,
   a slot cleanup (including the cleanups a raising node carries on its unwind edge)
   or a `Shared<D>` or `Weak<D>` field type. A class outside this set is never
   looked up by codegen, so bounding to the universe only keeps the stamped set small.

`thread_local = universe \ escaping` is then stamped in place onto every refcount
node and slot cleanup, including the unwind-edge cleanups. A class's normal-exit and
unwind-edge decrements therefore never disagree. The raw set is stored on
`HirProgram::thread_local_shared_classes`.

**Conservative by construction.** The seeds and the field-graph closure only ever add
to `escaping`, never remove from it. A class the pass cannot fully account for stays
on the atomic path. An empty output (an un-run pass, or a program with no `Shared<T>`)
keeps every class atomic, which is always correct, merely unoptimised.

**Soundness precondition.** `spawn` and `extern "C" fn` are the only thread channels
modelled. A covert channel that could hand a `Shared<T>` handle to a second thread
outside those surfaces would make a `Plain`-stamped class unsound. See Limits below.

## `object_sharing`

A per-**class** verdict on whether an instance may be held by more than one owning
place. A class stored into a field, or into a slot of a field array, is released by
the container's destructor on the assumption that the container is its only holder;
`self.b[0] = self.a[0]` falsifies it, and both destructors then release the object.
The pass runs once, after `bound_dispatch` and before the field cleanups are
chosen. It stamps and files; it rewrites no expression.

| Stamps onto | Field |
|---|---|
| `ClassFacts` | `sharing: ClassSharing` (`Sole` default, `Counted`, or `Unrepresentable`), through `set_sharing` |
| `HirProgram.ownership_proofs` | `sharing_witnesses: Vec<SharingWitness>`, sorted: one row per site that decided a class's verdict, for every member of its family |
| the decision journal | `Subject::ObjectSharing`, one `Declined(Blocker)` per site |

**Algorithm** (`hir_analyses/memory/object_sharing/`). A `SharingLedger` from the sema
kernel (`ownership::sharing`) holds the lattice; this pass files into it.

1. **Declare the families.** Every class carrying `ClassFacts` is declared and united
   with its base, so a class and its descendants are one family. A class whose layout
   is fixed outside this unit (`ClassOrigin::layout_is_mutable_here()` false) is
   forbidden a count.
2. **File every store** into an owning place: a field, or a slot of an array a field
   holds, of an owned class pointer. The stored value is a unique transfer when it is
   a fresh allocation or `null`, a clean single-owner temp, an `own` parameter, or the
   result of a call whose callee hands it over. That last answer is
   `CalleeReturns::hands_over`, the one `drop_insertion` reads: a call through a
   trait-typed receiver hands over when every body dispatch may reach does, so the
   store is a transfer here exactly when the caller owes its release there.
   Anything else is a read of a second holder, and the class's family needs a count.
   A slot of an array never equals another slot, so `self.a[0] = self.a[1]` counts.
3. **A `Trait` slot** unites the trait with its declarers and forbids the family
   a count, because the trait-object release has no counted form.
4. **Close.** A family that needs a count is `Counted`; one that also has an obstacle is
   `Unrepresentable`, which keeps the uncounted behaviour (a leak, never a corruption)
   and says why.

**Conservative by construction.** A value the pass cannot show to be handed over is
read as a second holder, so a wrong answer costs a class a count it did not need,
never a double release. `axle_why subject:"object sharing"` lists each site with what
would unblock it.

## `shared_weak_usage`

A whole-program proof that no `Weak<T>` can exist, which unlocks the direct
last-strong-drop free.

| Stamps onto | Field |
|---|---|
| `HirProgram` | `program_weak_free: bool` |

The flag is `true` iff no `HirExprKind::Downgrade` node and no `HeapWeak` type appears
anywhere in the program. A `Weak` only comes from `downgrade`, and the
stdlib is itself `Weak`-free. So a program with neither can never hold a weak
reference, and every shared object's weak count is always `1`.

Codegen's last-strong drop (`alloc::refcount::dec::free_role`) then releases the
block through `axle_shared_dealloc`, a bare `dealloc`, instead of `axle_shared_free`,
which performs an atomic weak decrement and an `Acquire` fence. The `Acquire` fence
guarding the cross-thread strong hand-off is kept in both cases. Only *which* free
runs changes, never the synchronisation.

The flag is stored positively, so an un-run analysis leaves it `false`, the full
weak-aware free. That is the safe default.

## `address_taken`

A program-level stamp: `HirProgram::address_taken: HashSet<FunctionId>`. It holds
the functions referenced **other than as the callee of a direct call**, which codegen
must keep on the C calling convention. It runs after `trait_dispatch_rows` (which
fills the dispatch table) and after the machine lowering that makes the resume functions.
It unions four indirect-reference edges:

- every `FunctionId` in a `trait_dispatch_rows` slot. Trait dispatch selects the
  concrete body by the receiver's `__type_id` and calls it `ccc`;
- every `spawn` target (the walked `Spawn` inner call or `new Class` constructor).
  The synthesised `__axle_spawn_thunk_*` calls it `ccc`;
- every machine resume function (`MachineForm::Resume`). It is driven only through the
  runtime's `axle_coro_create` function pointer;
- every function named by a `FnValue` or `Closure` node (`let f = foo;`, a hoisted lambda).
  It is called through the fat function pointer, `ccc`.

The calling-convention verdict reads this set; codegen does not.

## `call_convention`

A per-function stamp, `HirFunction::call_convention` (`CallConvention::C` or
`Fast`), written through `HirFunction::set_call_convention` after `address_taken`.
`Fast` is granted to a **free** function that only direct calls of this program
reach:

| Barred (stays `C`) | Why |
|---|---|
| a native symbol | the linker resolves it to a C definition |
| an `extern "C"` export | C code outside the program calls it |
| the entry point | the C runtime calls it |
| a function in `address_taken` | a dispatch row, a spawn thunk or a resume pointer calls it `ccc` |
| a constructor, destructor, method or static method | `new`, `super(…)`, a scope-exit destructor and the dispatch switch call it through `ccc` paths outside the call lowerer |

**The journal.** Every function that holds a body files one `CallingConvention`
line at its function: `EveryCallerIsADirectCall` for `Fast`, or the first edge that
kept it on `C`, in the order of the table: `FunctionAddressTaken`,
`CalledFromOutsideTheProgram` (a native symbol, an export or the entry),
`CalledThroughOtherLowerers` (a constructor, destructor or method). The verdict
(`ConventionVerdict`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/abi/call_convention/verdict.rs`) is
the value the stamp is written from. A native or unreached function is stamped and
files nothing. The tests are
`crates/2-sema/axle_sema_passes/src/hir_analyses/abi/call_convention/journal_tests.rs`.

Codegen reads the stamp in one predicate, `is_fastcc_eligible`
(`optimization/attrs/call_conv.rs`), beside the one input that is a property of
the build, the linkage: `fastcc` lands on the definition and on every direct call
site of an internal body. A decl-to-call convention mismatch is undefined
behaviour, so neither side has a rule of its own. An un-run pass keeps every
function `C`, which is correct, merely unoptimised.

## `intrinsic_lowering`

A per-function stamp on every faithful-libm `extern "C" fn` binding. It reads
`HirFunction::link_symbol`. When the symbol is one of the whitelisted one-to-one
IEEE operations (`sqrt`, `fabs`, `floor`, `ceil`, `trunc`, and the single-precision
`floorf` and `ceilf`), it stamps
`HirFunction::intrinsic: Option<IntrinsicLowering>` with the matching variant, provided
the binding declares the variant's width: one parameter and a return type that are both
`f32` for `FloorF32` and `CeilF32`, both `f64` for the others. A binding that names a
faithful symbol with another signature (`floorf` over `f64`, `floor` over `f32`) keeps
`None` and stays a plain libm call. Every other function keeps `None`. The symbol list is `axle_common::abi::libm_symbol`.

The function-call lowerer reads `callee.intrinsic` off the resolved callee. A
`Some(kind)` emits the `@llvm.<op>.f64` intrinsic on the single `f64` argument (`.f32`
for `FloorF32` and `CeilF32`, which is how an `f32` rounds to an integer without
widening), which
LLVM lowers to one native instruction (`sqrtsd`, `vroundsd` and so on). Without the
stamp the call is a `call` into libm. Codegen never inspects the symbol name to pick
the intrinsic (CONV-001). The choice is the stamped fact.

The scope is deliberately narrow. Only the faithful single-`f64` rounding, sign and
root operations qualify, where the LLVM intrinsic is an identity for the libm symbol.
The transcendentals (`sin`, `exp`, `pow` and so on) are excluded from the
lowering. Their `@llvm` forms still lower to a libm call with a different
precision contract, so there is no speed win and a real risk of semantic drift.
They are not left unattributed: the `purity` stamp files them as `memory(none)`
(see [effects.md](../effects.md)), which lets LLVM merge and hoist the unchanged
call.

A transcendental the runtime also carries as a vector kernel is a fact of the
**call**, not of a binding: see
[`CallSiteFacts::vector_math`](#callsitefactsvector_math) below.

## `CallSiteFacts::vector_math`

Stamped where a primitive method is resolved
(`hir_builder/expr/dispatch/calls/intrinsics/primitives.rs`,
`try_numeric_method`), from `VectorMath::of_method` on the stdlib function the
method resolves to. That door is the one place that knows `x.sin()` on an `f32`
is the sine routine: past it, the call names a stdlib function
(`__f32Sin`) whose body forwards to libm, and nothing in the HIR tells it from
any other call. The table is `axle_hir_core::tables::vector_math`.

Codegen reads it through `CallEffect::vector_math`. From a function in
`FpMode::Fast`, in a module the compiler folds the kernels into, the call goes
to the libm routine itself and carries the list of kernels, so the loop
vectoriser widens it into one kernel call per vector
([`../../../simd/cpu-dispatch.md`](../../../simd/cpu-dispatch.md#how-a-loop-reaches-a-kernel)).
Anywhere else the call is the ordinary one to the stdlib function.

The stamp lives on the node, in the boxed site facts, so a clone carries it.
It is not persisted: a carried stdlib body re-read in another build offers no
kernel, which costs speed and nothing else.

## `CallSiteFacts::int_extremum`

Stamped in the same door as `vector_math` (`try_numeric_method`), from
`IntExtremum::of_method` on the stdlib function the method resolves to: the
signed `i32` / `i64` `min` and `max` rows. Past that door the call is an ordinary
call of `__i32Min` and friends, and nothing in the HIR says it returns one of its
two arguments.

Two sema readers use it, and codegen none: the interval interpreter takes
`Interval::min_with` / `max_with` over the argument ranges
([`range.md`](../value-range/range.md)), and the relational graph bounds the
result by each operand it can name ([`dataflow.md`](../relational/dataflow.md)).

The stamp lives on the node, in the boxed site facts, so a clone carries it. It
is not persisted: a stdlib body re-read in another build reads its `min` / `max`
as an ordinary call, which costs a bound and nothing else. The unsigned rows are
not stamped.

## `atomic_lowering`

A per-function stamp on the native stub of every stdlib atomic-cell method
(`AtomicI32`, `AtomicI64` and `AtomicBoolean`: `get`, `set`, the counter steps,
`compareAndSet` and `swap`). It reads `HirFunction::link_symbol`. When
`AtomicLowering::for_symbol` recognises the symbol (the symbols are
`axle_common::abi::atomic_symbol`'s), it writes `HirFunction::atomic_lowering`
through `set_atomic_lowering`. The record holds the cell width and the operation.
Every other function keeps `None`, and a function with a body is skipped whatever
its name.

The call lowerer reads the stamp off the resolved callee and emits the hardware
atomic at the call site, behind a null guard. It does not call the native shim.

This is a sibling of `intrinsic_lowering`, not a variant of it. That table doubles as
the pure-call whitelist, and an operation on shared memory must stay out of that
whitelist. The field is serialised in `stdlib_meta.bin`, so the blob's schema version
covers it (see `crates/0-base/axle_hir_exports/METADATA_VERSIONS.md`).

## `upsert_role`

`HirFunction::upsert_role: Option<UpsertRole>`, stamped by
`hir_builder::function::upsert_role` from the author's
`@upsert("lookup" | "insert" | "probe" | "slot_read" | "slot_write")` annotation on a
container method.

Codegen does not read it. The reader is the transform `hir_passes::idioms::upsert_idiom`,
which fuses a lookup followed by an insert on the same container into a single probe.
The stamp tells the transform which method plays which part. Matching on method names
would make the fusion depend on what a container's author called `get`.

The role is a claim about behaviour, which is why the author writes it. Nothing in a
signature distinguishes a probe that mutates from one that does not. What each role
asserts, and which two the compiler checks, is in
[`../slot-preserving.md`](../slot-preserving.md).

## `ffi_string_ownership`

A per-function flag on every `HirLocal` that holds an owned `AxleString` returned
from a `#[axle_native]` shim. The analysis is `hir_analyses::memory::ffi_string_ownership`.
It stamps `HirLocal::owns_ffi_string: bool`. Codegen emits the runtime
`axle_string_free` of the buffer at function exit for each stamped local, and it reads
the flag off the local (`read::local::owns_ffi_string`), with no mirror set in codegen.

**Candidate rule.** A local is a candidate when its type is `string` and its initialiser
produces an owned buffer. Such an initialiser can be a `+` concatenation, a `Call` to a
native `string` shim, a call to a user function proven `returns_owned_string`, or an
`await` (or `.timeout(ms)`) of a launch proven to hand its `String` over. The candidate
must also never be reassigned (no `Assign`, `Compound` or `IncDec` targets it) and its
value must never leave the scope. So `let s = (i64ToString(n) + "\n").repeat(k)` is
flagged exactly as `let s = native()` is.

**Disqualifiers.** The flag is withdrawn when the buffer may outlive the scope-exit
free:

- the local is reassigned, returned, or parked in a longer-lived aggregate or
  non-local lvalue;
- the local is aliased into another binding (`let o = s`, `out = seg`) or has its
  address taken;
- the local is handed to a callee that retains it. This is the `OwnedStringFacts::moves_string_into_callee` policy.
  It answers by callee kind: a builtin off its retention row; a declared `own`
  parameter, or any machine callee, moves the buffer; a callee with no body is cleared
  by its declared signature; a callee with a body is moved unless a per-parameter proof
  clears it;
- the local is reached by a `spawn` launch.

When no proof exists (a machine, a carried stdlib body, an unresolvable target),
the buffer is treated as retained and the flag drops. Dropping the flag leaks the
buffer, which is memory-safe. Keeping it would free a pointer the callee still holds.
**Every rule runs towards the leak.**

**Loop bodies.** A candidate declared in a loop body is freed at the loop back-edge,
and on every `break` and `continue`, not only at function exit. The loop builder frees
each owned-string slot registered inside the body, then nulls the slot so the exit
sweep re-reads null.

**Machine frames.** In a machine the flagged locals become coroutine-frame fields,
recorded on `HirFunction::frame_drops`. The runtime's `teardown_coro_frame`
releases them on the completion, exception and cancel paths. The frame is the sole
releaser of such a string: nothing in the body frees it. So `machine_lowering::frame::release_nulling`,
whose evidence is a release statement in the body, cannot find it, and the flag has to
carry it. A local handed to a `throw` on one path keeps the flag for the same reason.
`machine_lowering` clears the slot as the throw hands the buffer to the exception
(`ThrownFields::null_in`), so the teardown cannot free it under the `catch`.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`../object-layout.md`](../object-layout.md): `field_inline` and `field_layout` in full
- [`../../../memory/tiers/shared-refcount.md`](../../../memory/tiers/shared-refcount.md): `Shared<T>` and `Weak<T>` lifecycle, and the `thread_locality` guard
- [`../../../codegen/lowering/exceptions.md`](../../../codegen/lowering/exceptions.md): exception dispatch in codegen
- [`../../../codegen/lowering/memory.md`](../../../codegen/lowering/memory.md): field and layout codegen consumer

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Thread channels other than `spawn` and `extern "C" fn` | not modelled; a `Shared<T>` handle passed through another channel would leave a `Plain` class unsound | a new seed for each channel in `hir_analyses/memory/thread_locality/` |
| A global read from a task | no seed reads a global. A global is a folded constant (a non-constant initialiser is **E0720**), so none can hold a `Shared<T>` handle | a seed in `hir_analyses/memory/thread_locality/seed.rs`, once a global can hold a handle |
