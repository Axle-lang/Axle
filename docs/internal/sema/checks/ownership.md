# Ownership checks — E0281 + E0283 + E0793 + flow lattice E0501-E0506 + borrow escape E0513 + receiver move E0765 + consumed-receiver drop E0788

**What.** The ownership walkers in `hir_checks/ownership/`: who may read, move or
lend a value.

**Why.** An `own` value has exactly one owner, and a `borrowed` or `mut` parameter
is lent only for the duration of the call. The walkers reject a program that reads
a value after it moved, writes through a read-only receiver, or lets a borrow
escape its call.

**How to read it.** The file tree and table first, then one section per code. They
run as the `ownership` row of `pipeline/checks_schedule.rs`.

| Question | Section |
|---|---|
| Why is `mut` refused as unused (E0281)? | [E0281](#e0281--mut-parameter-never-mutated) |
| Why is a write on a borrowed parameter refused (E0283)? | [E0283](#e0283--read-only-parameter-written) |
| Use after move, double move, `drop` (E0501 to E0506)? | [Flow lattice](#flow-lattice-e0501-e0506) |
| Borrow leaves the call (E0513)? | [Borrow escape](#borrow-escape-e0513-borrow_escapers) |
| Borrowed object handed to a task (E0509)? | [Launch](#launch-of-a-borrowed-object-e0509-launch_borrowrs) |
| Field of `self` handed on (E0765, E0788)? | [Receiver move](#receiver-move-e0765-receiver_movers) |

```text
hir_checks/ownership/
├── mutate.rs          E0281         a mut parameter never written
├── receiver_mut.rs    E0283         a read-only self written or mutated
├── mut_value.rs       E0793         a mut value with no caller storage
├── flow/              E0501-E0506   move/use lattice over the control flow
├── launch_borrow.rs   E0509         a borrowed object handed to a task or a thread
├── closeable_check/   E0511         a resource that does not reach its release on every path
├── borrow_escape.rs   E0513         a borrow leaves the call that lent it
├── lent_result.rs     E0513         what a call hands back of a borrow, given to a new owner
├── shared_view.rs     E0513         the object of a `Shared<T>`, kept through a `*`
├── receiver_move.rs   E0765, E0788  a field of self handed on, or returned from an own self with a drop()
├── borrowed_values.rs               what a value names of the objects a function borrows
├── place_aliases.rs                 which locals name a place somebody else owns
├── projection.rs                    a field projection spelled as the source wrote it
├── loop_size.rs                     the size a loop-header fixpoint bounds its turns from
└── final_exit/        E0001         a value the finished body releases twice
```

`final_exit/` is not one of the rules of `ownership::check`. It runs from
`pipeline/program_run.rs` between the last rewrite and the analyses. A second release
is an internal error; a storage no path gives back is a line on
`Subject::FinalRelease`.

## Sub-modules

| Sub-module | Codes | Role |
|---|---|---|
| `mutate.rs` | E0281 | Counter: `mut` parameter never mutated or lent on |
| `receiver_mut.rs` | E0283 | A read-only `self` receiver is mutated |
| `mut_value.rs` | E0793 | A `mut` struct or tuple parameter of a function with no caller storage |
| `flow/` | E0501-E0506 | Fixpoint walker on the binding lattice |
| `borrow_escape.rs` | E0513 | A `borrowed`/`mut` reference binding — or an owning field read out of one — escaping its owner |
| `lent_result.rs` | E0513 | What a function hands back of a borrowed object, given to a new owner |
| `shared_view.rs` | E0513 | `*p` over a `Shared<T>` bound, stored, returned, thrown, given away or left to a task ([the view](../../memory/tiers/shared-refcount.md#the-object-lent-pmethod-and-readp)) |
| `launch_borrow.rs` | E0509 | A borrowed object, or a part of one reached by a field, a slot, a call or a local, handed to `spawn`, `Thread::run` or `Thread::create` |
| `closeable_check/` | E0511 | A binding of a closeable type that does not reach its release, or hand the duty on, on every path |
| `borrowed_values.rs` | — | What a value names of the objects a function borrows, read by `lent_result.rs` and `launch_borrow.rs` |
| `place_aliases.rs` | — | The one tracker of which locals name a place somebody else owns, shared by the walkers above |
| `projection.rs` | — | A field projection spelled as the source wrote it, for the diagnostics that name one |
| `loop_size.rs` | — | How many statements and expressions a loop holds: the size a loop-header fixpoint argues its turn bound from |
| `receiver_move.rs` | E0765, E0788 | A field of `self` handed to a new owner while `self` keeps it; a field returned from a consumed `self` whose class runs a `drop()` |

`check` (`ownership/mod.rs`) runs every rule of the table above on each user
function. A function whose body was carried from a stdlib template
(`HirFunction::carried_body`) is skipped: it was ownership-checked at the
stdlib build, and its per-instance clone holds compiler-managed refcounts that
the move walk would misread.

- `mutate.rs` and `receiver_mut.rs` are simple linters. Both read a call
  result as the arguments its callee may hand back (`ResultSources`), built once
  per program in `ownership/mod.rs`.
- `flow/` is real flow-sensitive analysis. A double consume of an `own` value
  is a flow-sensitive verdict (E0501), branch- and loop-aware.
- E0280 is not emitted. Its counter-based rule gave false positives on
  conditional consumes and was replaced by E0501.

## E0281 — `mut` parameter never mutated

```axle
fn maybeUpdate(mut x : MyClass) {
    x.field;            // E0281: 'x' is `mut` but never mutated — use borrow instead
}
```

The parameter must be written at least once, or handed to something that may
write it. Each row below is one write:

| Gesture | Example | Asked of |
|---|---|---|
| assignment, compound assignment, `++` / `--` | `x = …`, `x.field += 1`, `x.0 = …` | `HirExpr::lvalue_write_target` |
| a call whose callee takes it `mut` | `x.inc()`, `bump(mut x)` | `HirProgram::lent_arguments` |
| a construction whose constructor takes it `mut` | `new Tables(mut x)`, `super(mut x)` | `HirProgram::arguments_lent_to_constructor` |
| a store with no body | `v.store(x, i)` | `HirCallTarget::written_argument` |

A callee that takes it without `mut` is no write.

**A call with no body counts when it stores into the parameter's buffer:**
`v.store(x, i)`, `v.storeCompressed(x, i, m)`, `setU32BE(x, …)`. No parameter
list says so, so the target declares the position it writes through
(`HirCallTarget::written_argument`, read from `VectorOp::written_buffer_argument`
and the builtin row's `CallerWrite`), and `lent_arguments` adds that argument to
the ones a `mut` parameter takes.

A lent argument is resolved through `StorageNames::reaches`, the relation E0283
reads. It looks through casts, and a `Shared<T>` receiver reaches its callee as
`c as T`: resolved any other way, the same signature is refused with `mut`
(E0281, no write seen) and without it (E0283).

## E0283 — read-only parameter written

`receiver_mut.rs` runs once per `self` receiver and per parameter declared
without `mut` / `own` (`OwnershipKind::Borrowed`), whatever its type: a struct,
a class, an array, a `Shared<T>`, a trait. Such a parameter
borrows the value read-only, so the body may read it but may not, *through the
parameter*:

- **write a field or an element** — `self.field = v` (`receiver_readonly_write`),
  `p.field = v` (`param_readonly_write`) — including through a store with no
  body: `v.store(p, i)`, `v.storeCompressed(p, i, m)`, `setU32BE(p, …)` write
  `p`'s buffer, read through the same `HirCallTarget::written_argument` E0281
  counts (`compile_fail/ownership/readonly_array_param_vector_store.axle`,
  `readonly_array_param_word_store.axle`), nor
- **call a `mut self` / `own self` method** on it
  (`receiver_readonly_call`, `param_readonly_call`) — that would mutate it transitively. The callee
  is found for every call shape: a free or struct function (`Function`), a
  class method (`Method`, resolved through the class's method table) and a call
  through a trait, whose receiver is the one the contract declares
  (`TraitMethod`). Held by
  `compile_fail/oop/self_readonly_calls_mut_method.axle` and
  `compile_fail/functions/param_readonly_struct_*.axle`.

All four factories key on the same E0283. The rule is one sentence a reader can
apply to a signature without opening the type: **without `mut`, the call cannot
change the argument**. What the write would have done differs by type (through a
struct it lands in a copy the caller never sees, through a class, an array or a
`Shared<T>` it reaches the caller's object unannounced), and both are refused.
The class and array forms are held by
`compile_fail/ownership/readonly_class_param_field_write.axle`,
`readonly_class_param_calls_mut_method.axle`,
`readonly_array_param_element_write.axle`,
`readonly_shared_param_field_write.axle` and
`readonly_class_param_lent_to_a_mut_parameter.axle`.

A raw `ptr<T>` parameter is not checked: it is memory the program manages by
hand, announced by `unsafe`. A local bound to a call result is the parameter
when the callee may hand back its storage (`let d = h.cell(); d.n = 0;`):
`StorageNames` follows a call through `ResultSources`, which solves, once per
program, which argument positions each function's result may name (the parameter
itself or `self`, a field, an element, a local bound to one, or another call's
result, to a fixpoint). A result built from `new` or a scalar names none; a
callee that cannot be named hands back every argument that can hold storage,
which refuses a little more than the program does and never less.

Reassigning a parameter as a whole (`n = n + 1`) is not a write through it.
Constructors and destructors carry an implicitly mutable receiver
(`OwnershipKind::Mutable`, injected by the constructor lowering in `hir_builder::function`) and are
never checked. Handing the parameter to a callee's `mut` parameter is a write
too (`readonly_param_lent_to_mut`): the callee writes what it is handed.

The arguments are paired with the callee's parameters through
`HirProgram::bound_value_arguments`, because a trait contract lists no receiver
while the call's arguments lead with one; the contract's own receiver convention
is `HirTraitMethod::receiver`, read by `callee_receiver`.

**What a declaration from another build says.** A stdlib function reaches a
program as a declaration rebuilt from the metadata. Its parameters carry the
prefixes the source declared (`HirFunctionExport::param_ownership`,
`HirClassExport::ctor_param_ownership`, `HirTraitMethodExport::receiver` and
`param_ownership`), so `readBytes(mut buf)` is known to write its buffer and a
`mut self` method to write the object it is called on.

**E0281 and a contract.** A method that honours a trait contract spells `mut`
where the contract does, whether or not its own body writes
(`HirProgram::contracts_honoured_by`); such a parameter is not reported as
never mutated.

## E0793 — a `mut` value with no caller storage

`mut_value.rs` refuses a `mut` parameter held by value where `param_passing` keeps the
by-value convention: a constructor or destructor, a machine, an `extern "C"`
function or export, a lambda, and at the launch site a `spawn` whose target
declares one. The body would write a copy and the caller's value would stay as
it was.

An argument that names no storage (`bump(make())`) is accepted: the value is a
temporary nobody else holds, as
`compile_pass/structs/mut_param_writes_through_to_the_caller_local.axle` holds.
Rejecting here keeps a `mut self` promise honest: a method that mutates must
declare it, so a caller passing a shared receiver knows what can change.

## Flow lattice E0501-E0506

`flow/` — fixpoint walker catching the branch- and loop-sensitive patterns a flat counter cannot:

- Use-after-move on a CFG path
- Double-move on a path
- Inconsistent states at join (one branch moves, the other doesn't)
- Move from within destructor (cycle)

### The lattice and its `meet`

Each binding sits in one of six states (`flow/binding_state.rs`): `LiveOwned`,
`LiveBorrow`, `Consumed { at }`, `Dropped { at }`, `MaybeDropped { at }`, and `MaybeConsumed { at }`
— the "consumed on some paths but not others" state a branch join produces.
`State::meet` is the branch-join reduction, defined arm-by-arm rather than by a
catch-all:

- a `Consumed` on one side against a still-readable other widens to
  `MaybeConsumed` (the conditional-consume that fires E0505 on the next read);
- `Dropped` against a readable side widens to `MaybeDropped` (a `drop` on some paths only, reported where the binding leaves scope);
- a `MaybeConsumed` on either side sticks;
- the arm the catch-all would otherwise swallow: `Consumed × Consumed` stays `Consumed`, keeping the **earliest** span so the double-move diagnostic points at the first move (`if c { take(own w) } else { take(own w) }` is moved on every path).

`BindingState::join` (`flow/binding_state.rs`), the per-binding algebra `State::meet`
folds over every key, is total and commutative — every pair of states has a
defined answer, so there is no unreachable-pair fallback to get wrong:

```text
   pre-branch state S
          │
   ┌──────┼──────┐            fork S once per arm (If / Ternary / Match /
   ▼      ▼      ▼            MatchType / ?? / try-catch), via walk_branch_body
  arm1   arm2   arm3          (expression position) or walk_scoped_block
   │      │      │            (statement position)
   ▼      ▼      ▼
 forget arm-locals (each arm's own `let`s never leak into the join)
   │      │      │
   └──────┴──────┘
          ▼
    State::meet  (BindingState::join, per binding key, table below)
          ▼
   joined state after the branch
```

| `join(a, b)` | LiveOwned | LiveBorrow | Consumed | MaybeConsumed | Dropped | MaybeDropped |
|---|---|---|---|---|---|---|
| **LiveOwned** | LiveOwned | LiveBorrow | MaybeConsumed | MaybeConsumed | MaybeDropped | MaybeDropped |
| **LiveBorrow** | LiveBorrow | LiveBorrow | MaybeConsumed | MaybeConsumed | MaybeDropped | MaybeDropped |
| **Consumed** | MaybeConsumed | MaybeConsumed | Consumed (earliest span) | MaybeConsumed | Dropped | MaybeDropped |
| **MaybeConsumed** | MaybeConsumed | MaybeConsumed | MaybeConsumed | MaybeConsumed | MaybeDropped | MaybeDropped |
| **Dropped** | MaybeDropped | MaybeDropped | Dropped | MaybeDropped | Dropped (earliest span) | MaybeDropped (earliest drop) |
| **MaybeDropped** | MaybeDropped | MaybeDropped | MaybeDropped | MaybeDropped | MaybeDropped (earliest drop) | MaybeDropped (earliest drop) |

A release on every path (`Dropped` against `Dropped` or `Consumed`) stays
`Dropped`; a release on some paths only, and anything met with `MaybeDropped`,
is `MaybeDropped`, which keeps the earliest drop's span and is reported on a
read and where the binding leaves scope; `Consumed`/`LiveOwned`/`LiveBorrow` widen to `MaybeConsumed`
where the branches disagree (`E0505` on the next read); `Consumed` on both
sides stays `Consumed`, keeping the earliest move's span so the double-move
diagnostic names the first move, not the last one the walker happened to
visit.

A key present on only one side is kept as-is — absence means "this
binding does not exist on that path", the opposite convention from the L0
kernel's `MapLattice` (absence there means "unconstrained"), which is why
this domain does not ride it.

The walker handles short-circuiting branch shapes (`If`, `Ternary`, `Match`,
`MatchType`, `??` / `NullCoalesce`) with a clone-and-meet pattern: the per-arm
state is forked from the pre-branch state, walked independently, then joined —
`if` through `then.meet(&else)`, the multi-arm forms (`Match` / `MatchType`)
through the shared `meet_all` fold.

Expression-position arms ride
`walk_branch_body`, the statement-position `if` its `walk_scoped_block`; both
walk the arm and then **forget the arm's own block-scope locals** before the
meet, so a `let` bound inside one alternative never leaks a binding into the
join.

That arm-local hygiene is applied uniformly across `If` / `Ternary` / `Match` /
`MatchType` / `NullCoalesce`. A consume that only happens on the rhs of `a ?? b`
widens to `MaybeConsumed` past the merge instead of polluting the lhs-succeeded
path.

A `catch` is not a sibling arm of the `try`: it is entered from any point the
protected block can raise, so its entry state is the **join of the states at
those raising sites** (the lattice's handler policy, stated on `State` and read
through the kernel's `ProtectedBlock::join_of_raising_sites` door) — every
`throw`, and every node the unwind-edge predicate
(`axle_sema_facts::cfg::unwind`) names as able to leave the frame, plus the base
constructor a `super(...)` runs. A call or an allocation is a raising site only
when its callee declares a `!` set (see
[`flow-lattice.md`](../../memory/ownership/flow-lattice.md#a-handler-starts-where-its-try-can-raise)).

A binding the block consumed before the raise is therefore spent in the handler
rather than reading as live. The block's own `let` bindings are forgotten from
those states (they do not exist in the handler), a nested `try` with clauses
keeps its own raises off the outer handler's entry, and a bare `try`/`finally`
hands them on.

Loops (`while` / `do-while` / `for` / `for-of`) converge the binding lattice
over the **cycle** — the header test, the body and the latch — until the state
stabilises, a bounded fixpoint driven by the shared L0 door
`axle_sema_kernel::dataflow::loop_cycle::settle_loop_cycle`. The turn bound is
argued from the height of the binding lattice and the size of the loop, and a
walk that still meets it is a typed internal error at the loop, not a state kept
(see
[`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md),
*Current limits*).

The header is a node of the cycle, so the test is re-walked on the state the
previous turn left and a consume the body performed surfaces there; a `for`'s
update runs at the latch, where the language puts it; and the state after the
loop is the header with the test applied. The kernel owns the
converge-until-`state == prev` loop, the `meet` stays here as policy.

A re-bind through an lvalue (`apply_lvalue_write`) restores a `Local` to
`LiveOwned` (a later use is valid even after a prior consume), but a **`Param`**
keeps its `LiveBorrow` contract: a write mutates *through* the binding and never
transfers ownership, so a borrowed / `mut` param stays `LiveBorrow` (a later
`own`-transfer still trips E0504) while only an owned param is restored to
`LiveOwned`. A borrowed param never reaches `Consumed`, so its current state
alone distinguishes the two.

A rebind of the whole binding also drops the fields
charged on it — a new object takes the old one's fields with it — and a **field**
write (`h.buf = …`) puts a value back into that field, clearing the charge a
transfer left there.

### The places a transfer is charged to

The lattice tracks bindings **and their fields** (`BindingKey::Field { root,
chain }`, where `chain` is the sequence of fields read out of `root`). A
transfer out of a bare place charges the binding; a transfer out of a field read
(`new Wrapper(h.buf)`, `w.w = h.buf`) charges the **field**.

The difference is what survives: a charged binding is gone, while a charged
field leaves the object readable, its remaining fields usable, and a field
written again holding a value again — so an object refilled field by field is
accepted. Charging the **root** instead would refuse that legitimate read.

A field still charged at the end of the function is a block two owners will
release — the object's synthesised destructor and the new owner — which is
**E0502**, raised once per charged field at the transfer's span. Nothing re-reads
the field in that shape, so the read-side E0501 cannot see it; a read that *does*
follow is E0501, at the read. A transfer out of a field of `self` stays outside
this lattice (no binding under `self`) and is refused by `receiver_move` as
E0765.

Two trackers follow the locals that name something somebody else owns:

| Tracker | Readers | Answers | Order of the code |
|---|---|---|---|
| `ownership/place_aliases.rs` (`PlaceAliases::places`) | `receiver_move` (E0765), `launch_borrow` (E0509), `borrow_escape` and `lent_result` (E0513) | every place the local may name here | a store on one path only adds |
| `flow/dependents/` | the lattice (E0502, E0504, E0506) | what the local denotes here: another name's object, a field, or storage inside one | part of the flow state, joined with it |

A rebinding to anything else clears those places only when it runs on every
path: inside a branch, a loop body, a handler, a short-circuit operand or a match
arm the alias stays, because the other path still holds it. That errs toward
refusing — a local rebound on every arm keeps its alias past the join — and never
toward the double free a missed alias is.

A loop body is walked turn by turn (`AliasWalk::walk_turns`, on the kernel's
`loop_cycle::settle_loop_cycle`) until the bindings a turn leaves are the ones it
started from. An alias bound at the end of the body is therefore seen by an escape
at its start, which the next turn runs. A refusal found on two turns is reported
once.

The may-reading is a **set of places per local**, not one place. A write on a
path that cannot be skipped replaces the set; inside a branch, a loop or a
handler it only adds to it, and a rebinding to anything else leaves it.

A single place per local cannot settle a rotation (`let t = a; a = b; b = t;`
over two locals bound to different fields hands every turn a different place)
and would drop a place bound on one arm when another arm binds a different one.
A set only grows, so every turn is monotone over a finite set, and each check
asks about every place a local may name: `receiver_move` and `launch_borrow`
refuse once per site, naming the first; `borrow_escape` judges each carried
borrow on its own, so a binding and an owned field of it are not merged into
whichever was written last.

The turn bound is argued from that: at most one local changes per node of the
loop, a set grows by the places held at entry and those the nodes name, and the
writes climb two steps (`Bindings::ascent_steps`). A walk that does not settle is
therefore a bug in the argument, and it is refused rather than truncated: the
bindings fall back to the entry ones with every place the turns bound added and
every local the loop wrote made ambiguous, and a check that has a diagnostic sink
reports an internal error at the loop.

A `match` payload binder is such a field: it projects a slot of the scrutinee's
inline union, and the scrutinee's tag-keyed `DropEnumPayload` still releases it.
Handing it to a new owner is therefore E0502 — unless
`hir_passes::payload_binder_move` stamped the binder
(`HirLocal::binder_owns_payload`), which means sema moved the payload out of the
scrutinee for that arm: codegen clears the union slot and `drop_insertion` files
the binder as the arm's releaser. The stamp covers a top-level `EnumVariant`
binder whose scrutinee is a local the body initialises with an `EnumCtor`; a
root binding, a struct sub-pattern, or an unproven scrutinee keeps the refusal.

The moving arm leaves the scrutinee itself **partially alive**, which the pass
states as `HirLocal::payload_moved_out` on that local. The walk is
flow-sensitive about it: the moving match reads the scrutinee before the move,
then records it `Consumed`, so any later read — a second `match`, a pass by
value, an argument — is **E0501** at the read. Binding the cleared slot or
copying it into another frame would hand a null payload to a destructor.

The walker descends into all statement kinds that can move or borrow a binding:

- `Throw`, `TryCatch`, `Synchronized`, `SuperCall`, `Defer`
- `ArrayFill` / `ArrayCopy` (emitted by `array_idioms`)
- Scoped-block statements share the `walk_scoped_block` helper (walk, then forget scope-locals)

A new scoped `HirStmtKind` cannot walk without also forgetting its locals.

A callee parameter consumes its argument when:

1. It is declared `own<T>`, **or**
2. It carries `ContainerMove::Consumes` — a stamp placed by stdlib-collection reclaim (`instantiate::element_reclaim::insert_reclaim_and_mark_moves`) on elements the container **takes**: `string`, owned class, or `Weak<U>`.

**Exception**: `Shared<U>` elements are **not** consumed; the callee acquires via `RefcountInc` instead.

**Strings** — the caller's source binding is kept alive by `hir_passes::string_acquire`, which rewrites the argument to `__string_clone(s)` whenever the source survives. The consumed argument is the copy; `s` is only read. A name that **dies** at the call (declared in the same block from a producer, read once, never rewritten) is handed over bare, and then the binding truly is consumed.

**Later uses** of a consumed argument fire **E0501** (`use_after_consume`, or `use_after_store` when the value left through a store, which has no `own` argument to name); passing a borrowed binding fires `own_from_borrow`.

### Two arguments of one call

Every argument is read before any is consumed, so a variable written twice is alive both
times. `flow/one_site.rs` compares the arguments of one call, `new` or `super(..)` once
they are all charged.

| Written | Why | Verdict |
|---|---|---|
| `pair(own a, own a)` | two owners of one object | E0501 |
| `swap(own a, a)`, or another name of `a` | the callee may release `a`, then read it | E0501 |
| `swap(own a, a.part)`, `swap(own all, all[0])` | the same, when the callee releases what it takes | E0501 |
| `put(own a, a.part)` | the callee keeps `a`, so its part is still there | accepted |
| `swap(own a, a.count)` | a number is copied before the call | accepted |

A value that reaches the object through a call (`a.me()`) is not followed.

See [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) for code and algorithm detail.

## Borrow escape E0513 (`borrow_escape.rs`)

A `borrowed` / `mut` reference is second-class — valid only for the call that
lent it. The flow lattice does no region inference, so a borrow that is
*returned* or *stored into a location that outlives the call* would dangle with
no diagnostic.

`borrow_escape.rs` closes that hole by forbidding the escape positions, each
surfacing **E0513** (the full account is
[`borrow-escape.md`](borrow-escape.md)):

- an explicit `return <borrow>`, or the implicit tail-expression return;
- a store into a field, an element, through a pointer or over the caller's value
  (`obj.f = b`, `arr[i] = b`, `*p = b`, `out = b` for a `mut out`);
- a value laundered through a value-position conditional, destructured into its
  branches so each is judged on its own;
- a value stored inside a literal (`obj.pair = (b, 1)`).

`lent_result.rs` refuses the same object when a function hands it back:
`obj.f = held(b)` ([Behind a call](borrow-escape.md#behind-a-call)).

The receiver `self` is exempt (builder `return self`), and a `Shared<T>` stored
into a field or element is co-ownership, not an escape.

A field read out of a borrow is a copy only when the field owns nothing.
`m.store` of a class type, or `m.buf` of an array type, is the object `m`'s
owner releases: stored into a field, an array element or through a pointer, it
gains a second owner and is released twice. Such an owning projection rooted at
a tracked borrow (`m.store`, `m.inner.store`, or a local bound to one) is
refused in those **store** positions as E0513, worded for the field.

A **return** of one stays legal — it is the getter shape the `self` exemption
admits, answered at the caller by `drop_insertion`. `Shared<T>` / `Weak<T>`
fields are refcounted and stay out.

The tracked parameter types are the exhaustive `HirType::is_escapable_ref`
predicate, minus the value types that own nothing:

| Types | Tracked | Why |
|---|---|---|
| `HeapOwned`, `HeapShared`, `HeapWeak`, `Borrow`, `ArenaRef`, `TraitObject`, `User` (peeling `Nullable`) | yes | references |
| scalars, `string`, `TypeParam`, raw `Ptr`, `Tuple`, `Range`, `Vec` | no | passed by value |
| `User` value type owning nothing at any depth (`HirProgram::is_inert_value_ty`) | no | copied into its slot |
| `Array` (`T[]`) | no | the stdlib forwards and stores array params as ownership transfers |
| `Function`, `Future` | no | capture ownership and the handle model govern them |

The last two rows are **deliberate**, enumerated without a wildcard so they are
not "fixed" into the gate.

## Launch of a borrowed object E0509 (`launch_borrow.rs`)

A task or thread outlives the call that made it, so an object it is handed must
be kept alive by something other than the launching frame: a count
(`Shared<T>` / `Weak<T>`), or the task itself through an `own` hand-over. An
object the function only borrows is neither, so every launch argument that names
one is refused, whichever way it was reached:

| Argument, `b` being borrowed | Names | Verdict |
|---|---|---|
| `b`, `self`, `b.cell` | that place | E0509 |
| `b.get()` with `get` returning `self.cell` | a part of `b` | E0509 |
| `cells[0]`, or `c` in `for (c of cells)` | a part of `cells` | E0509 |
| `p.x` after `let p = Pair { x: b.cell, y: new Cell() };` | `b.cell` | E0509 |
| `p.y` after the same line | nothing | accepted |
| `b.get().clone()` | nothing: a new object | accepted |
| `b.counted`, a `Shared<T>` field | a count of its own | accepted |

An `await` before the function returns changes nothing: the rule is about who owns the
object, and it reads the same wherever the launch stands.

**One reading for two checks.** `borrowed_values.rs` (`BorrowedValues::named_by`) answers
what a value names of a borrowed object, for this check and for `lent_result.rs`:

```text
        value ──► BorrowedValues::named_by ──► the places it may name
                    │        │        │
        PlaceAliases      LentResults      Within: Slot, Member, Payload
        a local           a call           what the function put it in
                             │
              ┌──────────────┴──────────────┐
              ▼                             ▼
     lent_result  E0513            launch_borrow  E0509
     a new owner                   a task or a thread
```

- `Within` is the stack of what holds the object. Reading `p.y` where the object was put
  in `x` names nothing, so a value made beside a borrowed one stays free.
- A call handed such a holder may have read any of its members: its result is held to be
  the borrowed one.
- `LentResults` errs towards *not lent*. A call no body answers for, through a function
  value, is accepted.

What counts as an object is `HirProgram::is_launch_object`: a class, a trait-typed
value or a dynamic array. A scalar, a `string`, a struct value, a counted
handle and a stdlib handle are copied or counted and stay legal. A field of an
object the function itself owns (`job.state` for a local `job`) is accepted: the
frame owns it, and the launch's handover (`escape/handover`) decides its fate.

The `own` form is what the handover then transfers: when the launch is the
parameter's only appearance in the body, outside a loop, the worker releases it.

## Receiver move E0765 (`receiver_move.rs`)

The flow lattice charges a transfer to the binding it comes from: handing
`o.store` to a parameter that takes it makes `o` dead, and the next read of `o`
is E0501. `self` is no binding there — it outlives every statement of the body —
so a transfer out of a field of `self` has no state to spend, while `self`'s
synthesised destructor still releases the field: `new Holder(self.store)` into
an `own` parameter would be a double free at `Owner`'s teardown.
`receiver_move.rs` refuses every such transfer — an argument a callee consumes,
a constructor argument it consumes, a store into a place outliving the binding
(`other.f = self.store`, `self.a = self.b`) — reading the same three
`OwnershipFacts` verdicts the flow tracker applies, so the two agree on what
moved.

A local bound to a field of `self` (`let s = self.store;`) names the object
without owning it, and the flow lattice seeds every declared local as an owner,
so the rule carries the field through the local: handing `s` on is refused as
handing `self.store` on, until `s` is rebound. A field moved out and refilled
before any read is refused too: the field's own liveness is not modelled for a
`self` field — the flow lattice tracks fields of a local or a parameter, not of
`self`, which has no binding.

**E0788.** The same file refuses the one transfer that leaves through no call
and no store: a `return` of a sole-owned field of a **consumed** receiver (`own
self`) — directly, through a local bound to it, or from a branch of a
value-position conditional — when the receiver's class has a `drop()` written by
the user, itself or through a base (`Finalization::UserEffecting`, stamped by
`synth_destructors` before the checks run). Returning the field takes the
storage out of the object, so `drop_insertion` withholds the owner's teardown to
keep the buffer from being freed twice; that teardown is where the user's
`drop()` runs, so it would be skipped, and running it after the move would read
a field that is gone. The verdict on what is sole-owned is the one E0765 uses
(`store_consumes`).

A class whose teardown is synthesised only returns a field freely, and an `own
self` that moves nothing out keeps running its `drop()`. The static class of the
receiver decides: a base-class method consumed on a subclass object whose own
`drop()` the base does not know is not seen.

## See also

- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — keywords these checks validate
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) — lattice + E05xx codes
- [`../../errors/catalogue.md`](../../errors/catalogue.md)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Liveness of a field of `self` after a move-out and refill | not modelled: the flow lattice tracks fields of locals and parameters, not of `self` | `hir_checks/ownership/flow/` (a `self` binding would need a lattice entry) |
| A local alias of a read-only class parameter (`let d = c; d.n = 1;`) | accepted: the alias is not followed, so the write reaches the caller's object | tracking the locals bound to a read-only parameter in `receiver_mut.rs` |
| A write through the raw address of a parameter's buffer (`bufferAddr(buf)` handed to a native) | not seen: a raw pointer is outside the rule, so the parameter needs no `mut` | none planned; `unsafe` is what announces it |
| A native function that fills a buffer | held to its declaration only: nothing checks that `extern "C" fn read(buf : i8[], …)` should say `mut buf` | a review of the stdlib's native declarations |

The skip is the `carried_body` guard in `check` (`hir_checks/ownership/mod.rs`);
the carried-body model itself is in
[`../lowering/stdlib-generic-monomorphisation.md`](../lowering/stdlib-generic-monomorphisation.md).
