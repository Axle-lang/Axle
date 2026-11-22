# Exceptions lowering — the failure transport, throw/catch + class registration

**What.** How a thrown exception travels out of a callee, reaches a `catch` in an enclosing frame, runs `finally` bodies on the way, and frees the objects it carried.

**Why.** Axle's failure transport is a polling design: a raise sets a slot or a return tag, and each call site checks it. It needs no unwind tables and works on every target, Windows included.

**How.** A raise either writes a failure record and returns a tag, or stashes into a thread-local slot. Every call site that can fail polls for it and branches to a dispatch chain.

`hir_codegen/exceptions/` — Axle's try/catch implementation is a
**polling design** (the failure transport in its polling form), not strict LLVM-EH.

Two transports carry a failure out of a callee. A function carries one or the
other, never both:

| Transport | What the callee does | What the call site does |
|---|---|---|
| **in the value** | takes a trailing `ptr` (the failure record its caller owns) and returns `{ i64 tag, T }`, or the tag alone when it answers nothing. On a failure it writes `(payload, class id)` into the record before returning the non-zero tag | branches on the tag, then reads the record. The runtime slot is not touched |
| **in the runtime slot** | throws with `__axle_throw`, which stashes into the thread-local slot and returns normally | probes `axle_has_exception` after the call |

The **in the value** transport covers a function the failure transport tagged.
The **in the runtime slot** transport covers everything else: a foreign
declaration, an exported body, the entry point, a coroutine machine, a
constructor, a function reached through a value.

A failure crosses from one transport to the other at exactly two places, both
in `exceptions/unwind.rs` and `post_call_check.rs`: a frame that is **not**
tagged re-arms the slot (`__axle_throw`) with what it read from a record, and a
**tagged** frame that meets a failure raised through the slot (a constructor, an
`await`, a native throw) takes it out of the slot into its own record.
`FailureSource` says which of the two a site's arm reads.
[`failure-transport.md`](../../errors/failure-transport.md) is the model of the transport.

## Why polling

Strict LLVM-EH requires `invoke` / `landingpad` / `resume` + MSVC SEH
funclets. The kernel opens no door onto a catch pad, a catch switch or a
cleanup pad. The polling design is
simpler and **Windows MSVC-compatible out-of-the-box** (no SEH). Strict LLVM-EH is not built; see Limits / Uncabled.

## Runtime ABI symbols

All names live in `axle_common::abi::symbol` — codegen never types
them as string literals.

| Constant | Symbol | Role |
|---|---|---|
| `symbol::THROW` | `__axle_throw` | The single throw entry point: stashes `(ptr, class_id)` into the thread-local slot and returns normally. `fn_name::THROW = "throw"` is the ABI key `abi::resolve_symbol` maps to this symbol (and `InternalRole::Throw` its overridable role) — not a separate runtime façade. |
| `symbol::NATIVE_THROW` | `axle_native_throw` | Pure `(class_name_ptr, message_ptr)` shape — called from `#[axle_native]` Rust code; the runtime resolves `class_name → class_id` and hands off to `__axle_throw`. |
| `symbol::HAS_EXCEPTION` | `axle_has_exception` | `i1` probe of the runtime slot — the question a site whose callee raises through the slot asks after a call, and the one a spawn thunk asks before it reads a result. |
| `symbol::TAKE_EXCEPTION` | `axle_take_exception` | Consume the thread-local exception slot; returns the `ptr` payload (clears both `ptr` and `class_id`). |
| `symbol::CURRENT_EXCEPTION_CLASS_ID` | `axle_current_exception_class_id` | Read the stashed `class_id` without clearing the slot — feeds the dispatch chain's `i32 == expected_id` compare. |
| `symbol::UNHANDLED_EXCEPTION` | `axle_unhandled_exception` | Terminal abort: print the class and its `message`, free the arena, `exit(1)`. Emitted by `emit_unwind_terminator` in `main`. The class comes from the registry by id, or — for a native raise the registry could not place — from the name kept at the throw. |
| `symbol::REGISTER_EXCEPTION_CLASSES` | `axle_register_exception_classes` | `(table_ptr, count) → void` — emitted once at `main`'s prologue, over a `.rodata` array of `(class_name_ptr, class_id)` rows covering every user-visible exception class, and only for a program `uses_exceptions` marks as handling them. `symbol::REGISTER_EXCEPTION_CLASS` is the same registration for one class, kept for the runtime's own tests. |
| `symbol::EXCEPTION_FREE` | `axle_exception_free` | `(ptr) → void` — free a consumed exception object. Emitted on every exit that abandons the catch binding (normal completion, `return` / `break` / `continue`, or a `throw` that leaves the handler) — the catch binding is the caught object's single owner. Null- and native-placeholder-safe: a non-class throw or a cross-call stdlib (placeholder) catch is a no-op. libc-frees by pointer alone, so a subclass instance larger than the base it was caught as is fully reclaimed. It first releases the `message` buffer at field 0 (`axle_string_free`: null- and literal-safe), which the object owns — see [Who owns the message](#who-owns-the-message). |

There is **no** `axle_is_subclass` or `axle_get_exception_class_id`
runtime helper. The static class id of the thrown value is known to
sema and stamped on the throw stmt itself; the dispatch chain is a
plain `i32 == expected_id` compare (see below).

## HIR shape

`HirStmtKind::Throw(HirThrowStmt { value, thrown_class })` carries
both the operand and the resolved class id. Sema's
`stmt::exceptions::throw` peels the value's `HirType` through
`peel_class_id` at lowering time so codegen reads `throw.thrown_class.map(|t| t.0)`
without re-walking the type. `None` means a non-class throw — the
abort path doesn't need a class id, and the dispatch chain treats
the absence as "doesn't match any catch".

`program.subclass_closure: HashMap<TypeId, Vec<TypeId>>` (populated
by [`hir_analyses::subclass_closure`](../../sema/analyses/lowering-stamps.md))
caches the per-exception transitive subclass list — over the exceptions the
program *holds*, which is why naming one pulls in every stdlib exception below
it ([`stdlib-class-synthesis.md`](../../sema/lowering/stdlib-class-synthesis.md#naming-an-exception-admits-the-ones-below-it)) ; the catch chain
reads it through the `HirProgram::catch_closure(expected) -> Vec<TypeId>`
query (which returns the closure, or `[expected]` for an unregistered
id) instead of recomputing the closure per arm or holding a private
`catch_id_set` in codegen state.

This id-based capture must stay equivalent to sema's **name-based** coverage
check (`exception_check.rs`, see
[`sema/checks/exception-and-return.md`](../../sema/checks/exception-and-return.md#one-model-no-exemption-both-sides-of-the-stdlib-seam)):
a throw sema accepts as
covered must be captured by the matching catch here, and vice versa.

## The signature axis

`read::function::fail_shape(cg, f)` is the one answer both the declaration and
every call site read:

- **`None`** — the plain signature. Every function a program does not compile
  the body of, plus the shapes whose signature something outside decides: a
  native symbol, an `extern "C"` export, the entry point, a coroutine machine,
  a constructor (called by the allocation path), a destructor (called through a
  function pointer by the runtime), a function whose address is taken (a
  dispatch row, a spawn target, a first-class value).
- **`Tagged`** — the failure transport, for a function that escapes
  (`HirFunction::escapes` non-empty) and is reached only by a direct call this
  program emits.

The gate that leads is `call_conv::has_internal_linkage` — the same one
`is_fastcc_eligible` asks. A relocatable bitcode blob (the stdlib and runtime
build) is compiled from its own program, so the `address_taken` set it sees is
not the one a binary linking it computes; shaping a signature there would ship
a definition whose caller declares another. So the transport is confined to a
whole-program or split build of one program, and the shipped stdlib bitcode is
untouched by it.

`types::callable::carry_failure` builds the tagged return —
`{ i64 tag, T }`, or the bare `i64` when `T` is `void` — and the failure record
pointer trails the user parameters for the reason the closure environment does: every
param-position attribute keeps its slot.

The return *position* is the one thing the pair costs. `return_attrs` states
`nonnull`, `noundef`, `dereferenceable` and `noalias` about the value a function
returns, and a tagged declaration has no such value: its return slot holds the
aggregate. So a tagged function is declared with no return attributes at all
(`declare.rs`'s `with_return`), and a fallible factory loses the `noalias` its
fresh allocation had earned. Stating it per field is not something LLVM offers.

Two doors write the tag, and both read the return type the declaration chose:
`exit/failure.rs::emit_tagged_return(FailureTag::Answered, value)` on the clean
exit funnel (every `return`, every tail expression, the fall-through
terminator), and the same with `FailureTag::Left` from
`unwind::emit_unwind_terminator`, which is the failure exit. Nothing else ends a
tagged body.

At the site, `expr/calls.rs` appends the failure record and reads the tag back:

```llvm
%pair = call { i64, T } @f(args…, ptr %emplace)
%tag  = extractvalue { i64, T } %pair, 0
%v    = extractvalue { i64, T } %pair, 1
%fail = icmp ne i64 %tag, 0
br i1 %fail, label %dispatch.exc, label %normal.continue
```

`extractvalue` on a register the call just produced is what the optimiser sees
through; a tagged call is never marked `tail`, because the record points
into the calling frame and a tail call would let the callee's frame start where
that one ends.

**One failure record serves a whole frame** (`ProgramCodegen::failure_record`).
A tagged frame hands its callees the record it was itself given, so a failure it
only forwards is already where its caller will look and needs no copy; a frame
given none (the entry point, a coroutine machine, anything the runtime drives)
keeps one `{ ptr payload, class id }` slot of its own
(`EmitState::failure_record_slot`, allocated on first need). The arm of a
failing site loads `(payload, class id)` from it into SSA *before* any `finally`
or cleanup runs, which is what lets a later failure caught inside that code
overwrite the record without losing the first.

In a tagged frame the record also makes a `throw` cost no runtime call:
`emit_failure_exit` writes the pair and returns the tag, where any other frame
re-arms the runtime slot with `__axle_throw`. The one throw that still goes through the
runtime is a stdlib exception (`axle_native_throw` resolves the class by name),
whose slot is emptied into the record at once.

## Throw

`throw Foo(args)` builds the exception object, writes
`(value_ptr, class_id)` into the active try-scope's slots (when one
is on the stack, through `TryScope::receive`) and branches to its dispatch BB. When no try-scope
is on the stack, `lower_throw` first runs every active `finally`
(`emit_finallies_above_depth(0)`) then the `cleanup::steps::emit` cleanup
chain, then takes the runtime path `__axle_throw(value, class_id)` — it
stashes the exception and the function returns; an unhandled exception
that reaches `main` aborts via `axle_unhandled_exception`.

**Cross-module stdlib-exception throws.** A throw whose class is a
**stdlib** exception (the thrown type is in `HirProgram::stdlib_exception_classes`,
read by `read::class::stdlib_exception_name`) does *not* use the
raw-`class_id` path: `lower_throw` routes it through
`axle_native_throw(class_name, message)` instead
(`Thrown::abort_by_class_name`). A stdlib exception's `TypeId` differs
between the stdlib bitcode module (where the throw may be emitted) and
the user program (where the `catch` clause matches), so raw ids would
miss; canonicalising through the runtime's name→id registry (populated
by `main`'s class prologue) makes the catch match by **name** regardless
of the emitting module. User-defined exception classes keep the
raw-`class_id` path (same id on both sides).

This is the one throw lowering that hands **no pointer** on: the runtime gets
the message and the `catch` downstream binds the per-thread placeholder, so the
thrown instance has no later owner. `Thrown::abort_by_class_name` releases it
there, gated on `HirThrowStmt::value_owned` — `drop_insertion`'s verdict on
whether the throwing frame was that object's sole owner, read off the drop-insertion verdict.

`value_owned` is `true` for:

- an allocation made in the frame;
- a call proven to hand storage over;
- a name the frame both holds the release for and **acquired**.

Holding alone is not ownership: `let b = h.exc; throw b;` files `b` against the
field's backing so the reclaim can reach it, and `Holder`'s destructor releases
the same object — giving it away there frees it twice. A borrowed parameter and
a `catch` binding hold no release at all. All three stay `false`, which leaks
on this path rather than freeing what another owner still has.

The verdict is taken of the value as the source wrote it. When `drop_insertion`
binds a raising value into a temporary ahead of the releases
([`exits.md`](../../sema/transforms/drop-insertion/exits.md#where-the-value-of-an-exit-runs)),
the `throw` reads that temporary and keeps the verdict of the allocation or the
call it holds.

### The post-call check

After each call to a fn whose error mask lets something out
(`read::function::may_throw`, which asks `HirProgram::may_throw_for`), codegen emits one of two
questions — never both:

```llvm
; a callee that carries the failure in its return
%tag  = extractvalue { i64, T } %pair, 0
%fail = icmp ne i64 %tag, 0
br i1 %fail, label %dispatch.exc, label %normal.continue

; a callee that raises through the runtime slot
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %dispatch.exc, label %normal.continue
```

`exceptions/post_call_check.rs` takes the question as an argument
(`emit_post_call_unwind_check`) and runs the same arm behind either;
`emit_polled_unwind_check` is the door for the sites whose callee cannot carry
it — the runtime verbs (`await`, `join`, a timeout), a constructor, a
dispatch-row body, a spawn target. The arm that runs is the same
for both; only where it finds the pair differs (`FailureSource`), and two sites
of one cleanup set share an arm only when they read it from the same place.

Sema's [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md)
computes `may_throw`; codegen skips the check for calls proven
non-throwing → zero cost for the normal hot path. The mask is built over every
call shape — a `Call`, the constructor an allocation runs, and the base
constructor a `super(...)` statement runs — so the poll after `new Derived()`
is present whenever any constructor up the chain can throw. The proof is a
property of the **site as well as the callee**: a call written inside a `try`
whose clauses catch everything the callee's `!` set names lets nothing out, so
neither the surrounding function nor its callers carry a poll for it.

**That includes a virtual call.** A trait dispatch reaches a closed set of
bodies: `expr/trait_dispatch.rs` emits a `switch` over exactly the
`trait_dispatch_rows` rows, keyed on the receiver's `__type_id`, whose default
arm calls `axle_panic_msg` and aborts — a receiver outside the set runs no body
at all. So the join of `may_throw` over the rows bounds what the dispatch can
raise; if that set were wrong, the `switch` would be wrong first.

An **indirect** call is the one site with no callee to classify it by, so the
lowerer asks the value's own type instead: a thin value is a bare C code
address, which cannot leave a pending exception, and `expr/calls.rs` skips the
poll for it. A fat (Axle) value may hold a closure that throws, and keeps it.

- `may_throw` takes those rows as precise call edges rather than tainting every
  dispatching function `unresolvable` — the taint that would make one virtual
  call mark a whole caller chain as throwing.
- The lowerer gates its merge-block poll on the same set.
- The table is filled after `may_throw`'s position in the schedule, so
  `may_throw` derives its own copy through `axle_hir_facts::call::trait_rows::TraitRows` — the
  same pure builder, coercion-box rows included, so the two cannot disagree
  about which bodies are reachable. Every reader of a trait's targets (the
  throw, suspension and reachability walks) takes that one value.

An **indirect** call through a function value stays conservative: Axle has no
points-to analysis over function values, and assuming non-throwing there would
drop a live poll and let an exception skip its handler.

Per CONV-001 ("sema decides, codegen reads"), codegen never re-derives
throwing-ness: `may_throw` (per callee, drives the poll; `nounwind` is on every
function, since no Axle function unwinds) and `uses_exceptions` (per program, gates the class-registry
prologue) are both stamped by sema and read off the field. The
`subclass_closure` is the same idiom — computed once in sema, read by
the dispatch chain, never re-walked in the backend.

### Unwind-edge cleanups

The unwind branch of the post-call check
(`exceptions/post_call_check.rs`, routing in `exceptions/unwind_route.rs`) has three shapes:

```
                     axle_has_exception() == true
                              │
                  is_bare_unwind_edge?  (no try-scope, no active finally,
                              │          no call-site cleanup, empty chain)
              ┌───────────────┴───────────────┐
              │ yes                           │ no
              ▼                               ▼
        bare edge:                  take_exception_into_ssa
        terminator alone            (class_id, then ptr — clears both slots)
        (thread-local left                     │
         exactly as the callee        enclosing try-scope on the stack?
         set it)                    ┌───────────┴───────────┐
                                     │ yes                   │ no
                                     ▼                       ▼
                       run finallies above          run every active finally
                       scope.finally_depth           (depth 0, thread-local
                       + the node's unwind            already clear)
                         cleanups (LIFO)                      │
                       + cleanups above             re-emit the node's unwind
                         scope.cleanup_depth          cleanups (LIFO)
                                     │                        │
                                     ▼                        ▼
                       TryScope::receive            emit_unwind_propagation
                       (ptr, class) → dispatch BB   (__axle_throw + return-undef
                                                     chain, or axle_unhandled_
                                                     exception in main)
```

The first is the
**bare edge**: nothing at all runs between the branch and the
terminator — no try-scope, no active `finally`, no call-site unwind
cleanup for this site, and an empty `ctx::cleanup::steps` (no
`synchronized` unlock, no owned-FFI-string, no caught-exception object, no
arena mark).
`is_bare_unwind_edge` (`exceptions/unwind_arm.rs`) tests exactly
those four plus one about the failure itself — it must already sit where this
frame's caller looks (the slot for a frame the caller polls, the record for a
tagged frame) — and the block collapses to the terminator alone: the exception
stays where the callee left it, and the caller observes the very place this
frame would otherwise have cleared and rewritten. Taking it out and handing it straight back is three opaque
runtime calls that restore the state they found.

`cleanup::steps::is_empty` folds the same list `cleanup::steps::emit`
runs, which is what makes the two answers unable to disagree: a fifth
step is one row, and the predicate sees it by construction.

The **loop edge** (`break` / `continue`, `stmt/break_continue.rs`) is the third
exit. It does not consume the list — its floors are the loop's, and it runs the
loop's `finally` blocks before anything else — but it then emits the same steps
in the same order (the unlock stack, then the FFI buffers, then the caught
objects, then the per-iteration arena scope). A step added to the list is
emitted there in the same position.

The other two shapes take the exception into SSA *first*
(`take_exception_into_ssa` — read `class_id` non-clearing, then
`take_exception`, which clears both runtime slots) so a call inside a
`finally` body can't re-observe the pending exception via its own poll
and spuriously unwind. They then diverge:

- **Enclosing try-scope on the stack.** Run the `finally` blocks of
  any construct abandoned between the call and the target try
  (`emit_finallies_above_depth(scope.finally_depth)`), re-emit the owned-local
  cleanups the raising node carries (`emit_call_site_unwind_cleanups` — sema
  bounds them at the try body's first scope, so the catch keeps everything
  declared before the `try`), run the cleanups registered *inside* the try body
  (`emit_cleanups_above_depth(scope.cleanup_depth)` — a `synchronized`
  lock pushed inside the try must not leak), and route into the
  dispatch chain via `TryScope::receive` with the SSA
  `(ptr, class)`.
- **No enclosing try.** Run every active `finally`
  (`emit_finallies_above_depth(0)`) — with the thread-local
  cleared, so a call inside one of those `finally` bodies polls clean —
  then re-emit the owned-local cleanups sema stamped on the raising
  node's own unwind edge (`emit_call_site_unwind_cleanups` re-lowers
  the statements the node carries, in LIFO drop order), then
  `emit_unwind_propagation` (also used by `rethrow_exception` when no outer
  scope exists, whose out-of-frame arm is the failure hand-off
  `emit_failure_exit`, not a runtime abort), which
  re-stashes the SSA `(ptr, class)` via `__axle_throw` and runs the
  return-undef chain (or `axle_unhandled_exception` in `main`). The
  re-emission is sound against double-free: this edge propagates out
  of the frame, so the normal-path decs for those locals are never
  also reached.

Two more sites take the same path:

- **A throwing constructor.** `call_ctor` (`alloc/heap.rs`) calls
  `emit_polled_unwind_check` with the allocation node's own unwind edge when
  `callee_may_throw`. A constructor cannot carry the failure in its return, so
  the runtime-slot probe is the question; the locals live at `new C(…)` are
  released when the ctor throws.

  The edge also carries what the allocation owes of the block it obtained before
  the call, `UnwindReplay::abandoned`, stamped by
  `hir_analyses::abandoned_release` from the tier and the constructor's
  `HirFunction::unwind_owner`: `HeapFree` on a heap site and `SharedRelease` on a
  shared one whose constructor is `Allocation`, `Withheld` everywhere else.

  When it names a release, `emit_polled_unwind_check_abandoning` runs it through
  `AbandonedBlock::release`
  (`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/abandoned.rs`: `free`
  for a heap block, the refcounted release for a shared one) on the arm ahead of
  those locals. The object is not built, so no destructor runs, and the arm stays
  out of the shared-arm cache, since the address is the site's own.

  A constructor outside the set may have parked `self`, so its block is left. A
  stack or arena allocation, and a constructor run over a parent's sub-object,
  release nothing. The constructor's arguments are evaluated before the block is
  obtained, so an argument that raises owes nothing.
- **A `spawn`.** The lowerer (`concurrency/spawn.rs`) hands the node's own
  unwind edge into the same check, and the unwind pass counts a spawn alongside
  a throwing call: the task door and the `Thread::run` door raise
  `IllegalStateException` when the platform refuses the task its stack or
  fault handler, or the OS its thread, and the owned locals live across a
  refused launch have no owner on that edge. `Thread::create` raises nothing,
  so its poll is never taken.

### Catch dispatch

`try { stmts } catch e : X { handler }` lowers to a value-slot, a
class-slot, and a chain of `i32` compares. The expected class id of
each catch clause is resolved statically via
`HirType::peel_class_id` (the same predicate `thrown_class` is
stamped from), and the subclass closure cached on `HirProgram`
turns the per-class base-class lookup into an O(1) HashMap hit. A
multi-catch clause (`catch e : X | Y`) carries several types in
`HirCatchClause::exception_types`; the dispatch simply **unions** the
subclass closure of every member into one id-set before the compare
chain:

```
try.body:
  <stmts>
  br label %try.exit

try.dispatch:                        ; reached via in-scope throw or post-call poll
  %cls = load i32, ptr %class_slot
  %eq0 = icmp eq i32 %cls, <expected_id_0>
  br i1 %eq0, label %catch.0, label %try.dispatch.next.0

try.dispatch.next.0:
  %eq1 = icmp eq i32 %cls, <expected_id_1>
  br i1 %eq1, label %catch.1, label %try.rethrow

catch.0:
  %e = load ptr, ptr %value_slot
  <handler 0>
  br label %try.exit

catch.1:
  %e = load ptr, ptr %value_slot
  <handler 1>
  br label %try.exit

try.rethrow:                         ; no catch matched
  ; reload value + class, propagate to outer try-scope or hand
  ; the failure out of the frame (record + tag, or __axle_throw).
```

**The tail is not always there.** `HirTryCatchStmt::rethrow` is a sema verdict
(`Rethrow::Never` when every class that can reach the `try` is covered by one of
its clauses). Codegen then allocates no `try.rethrow` block, tests only the
clauses before the last, and enters the last one unconditionally; a `try` with a
single clause reads no class at all. Absent a verdict the default is `Possible`
and the chain is the one above — the asymmetric mistake is `Never`, which would
run a clause on an object of another class.

Subclass dispatch is wired through the closure: each catch arm
compares against `HirProgram::catch_closure(expected)` — `expected` plus
every transitive subclass — so `catch e : Base` matches `Base` and every
exception whose base chain reaches it.

#### Catch-binding ownership (freeing the caught object)

The thrown object is `libc::malloc`'d at the `throw` site, and who owns it is
decided by which lowering the throw took: the native path releases it at the
throw (above), and every other path hands the pointer to the runtime, where the
`catch` clause that binds it is its one owner. On a handler's **normal-completion**
edge (`dispatch.rs::emit_catch_handlers`) codegen emits
`axle_exception_free(e)` — without it every `throw` would leak its object,
caught or not. The free is gated on two facts, both read off the HIR
(CONV-001):

- `HirCatchClause::binding_owned` — stamped by `hir_builder`'s try/catch
  lowering via `axle_hir::value_escapes_block`: `true` only when the caught
  pointer does **not** escape the handler (it is read only to reach its own
  fields, never aliased into storage that outlives the catch, never captured
  by a closure/`spawn`). When it may escape, the object is deliberately
  **leaked** — a leak, never a dangling alias.
- the handler block is still **live** — the normal-completion free runs only
  while the body fell through.

Every exit that **abandons** the handler without passing the object on releases
it, not only the normal-completion edge. While the body is lowered, a
`binding_owned` handler pushes a `CaughtExceptionOwner` (its `value_slot` /
frame field) onto `ScopeStacks::caught_exception_owners`; the exits sweep that
stack, innermost first:

- the **clean-exit chain** (`return`, tail expression) — floor `0`;
- the **`break` / `continue`** unwind — floor is the enclosing `LoopContext`'s
  `caught_exception_depth`, so a transfer that stays *inside* the handler leaves
  the object alone;
- a **`throw` / raising call that leaves the handler** — a fresh
  `throw Other()`, or a call that raises from the handler body. A throw routed
  to an enclosing `try` sweeps against that `TryScope`'s
  `caught_exception_depth` (so a `try` nested inside the handler does not release
  the enclosing handler's object, which its own later exit still owns); a throw
  that leaves the frame sweeps at floor `0` through
  `ctx::cleanup::steps::emit`.

A **rethrow** (`throw e`) is the one throw edge with no owner on the stack: the
bare read makes the binding escape, so sema stamps `binding_owned = false` and
nothing was pushed — the rethrow re-stashes the pointer instead of freeing it.
The `try.rethrow` tail (no arm matched) therefore never frees the propagating
object either; it releases, at floor `0`, only the caught objects of handlers it
is leaving.

The pointer is reloaded from `value_slot` (sync) or the coroutine-frame field
(async, where the per-invocation alloca does not survive a suspension), the
same storage `bind_caught_exception` (`exceptions/caught_object.rs`) wrote. `axle_exception_free` skips the
per-thread native placeholder, so a cross-call stdlib exception (whose
`value_slot` holds the placeholder, not a heap object) is a no-op.

#### Who owns the message

The object owns the `message` buffer it holds, and `free_exception` releases it
before the object. The synthesised destructor releases the slot too, so an
exception that is never thrown — a local the program drops — frees its message:
the acquisition pass decided the copy at the `new` site, so the object is the
slot's single holder whichever constructor wrote it. That is sound only because
every buffer reaching the field is one nobody else owns, which sema guarantees
at the sites (`hir_passes::string_acquire`, with `ExceptionMessages` naming the
field and the constructor parameters that reach it):

- an argument at a message position of `new E(..)` / `super(..)` is handed over
  bare when it is a literal (immortal: the release skips the static tag), a
  concatenation, a call proven to mint an owned `string`, or a dying name;
  anything else is wrapped in `__string_clone`. A position is a message position
  when the constructor stores that parameter, read exactly once and never
  written, into field 0 or forwards it to a base constructor's message position.
  An unresolved constructor or base reads as taking every `string` position;
- a store into the field from anything but such a parameter is copied the same
  way;
- a **view** of the field dies with the object, so a view that outlives the
  handler is copied: returned (`getMessage()` is `return self.message`, so its
  caller owns a copy), assigned, or passed to a parameter or constructor that
  keeps it. A local initialised from a read is a view too — a `string | null`
  binding as much as a `string` one, the nullable lift changing the slot's
  shape rather than where the buffer came from — and is copied where it leaves.
  The copy is made at each leaf of the leaving value, so a view in a ternary
  branch, a block tail or an array element is found as well.
- the field is named by two read shapes, and both are views: `e.message`, and
  `e?.message`, the same read behind the null guard. The guarded read is copied
  only where the receiver cannot be null, because the clone maps a null source
  to the empty string rather than to `null`; on a nullable receiver the guard's
  `null` has to survive, so that read is left alone.

Two positions a reader asks about have no copy to make. A **closure capture**
cannot hold a view: capturing a `string`, a nullable one or an exception is
E0731, so the capture set never reaches this decision. An **array element** is
not a separate position either — a `string[]` literal lowers to one
header-bearing heap buffer plus one `arr[i] = e` store per element
(`crates/2-sema/axle_sema/src/hir_builder/expr/mem/array_buf_binding.rs`), and
those stores are assignments, which the rule above covers. A `super(e.message)`
is a message position of the base constructor, so it takes the `new E(..)` rule.

A native (placeholder) exception is the other owner of its message: the
thread's `MsgBuf` recycles it, and the free skips the placeholder as a whole.

**The un-caught / abandoned cases are freed on the runtime side**, under the
same single-owner rule:

- `Async::all` discards every non-first child exception (`crates/4-runtime/axle_runtime/src/concurrency/coro/join.rs`);
- a cancelled resolved-with-exception future (`axle_coro_cancel`);
- the unhandled handoff (`axle_unhandled_exception`, before `exit(1)`).

Each releases the object through `free_exception` /
`StashedException::discard`, keyed on a native capture vs a heap object, so the
placeholder is never freed and a re-stashed (propagated) exception never is.

**Throws raised inside a nested function call are caught too.** The callee
stashes the exception in the thread-local slot; the post-call
`axle_has_exception` poll detects it and branches to the enclosing try's
dispatch chain, where the same id-set compare runs. The only requirement is
that the thrown value's class id be statically known at the throw site
(stamped on `thrown_class`); a non-class throw carries `None` and matches no
arm.

### `finally`

`try { B } catch … finally { F }` runs `F` on **every** path out of
the construct. Codegen splits those paths in two:

- **Normal completion** — the try-body fall-through and each catch
  handler's fall-through branch to one shared `try.finally` block (in
  place of `try.exit`); it runs `F`, then branches to `try.exit`.
- **Abrupt / rethrow** — the no-catch rethrow tail runs `F` inline
  (the pending exception is held in the slots, so it survives) then
  propagates; and every `return` / `break` / `continue` / a `throw`
  escaping a *catch* body runs `F` inline via
  `ProgramCodegen::emit_finallies_above_depth` before the transfer.

The active `finally` bodies live on `ScopeStacks`' `finally_stack`
(cloned from the HIR — the scope stacks are `'ctx`-only). `TryScope` and
`LoopContext` each snapshot the stack depth so an abrupt exit runs
only the `finally` of the constructs it actually leaves. The walk is the
kernel's `unwinding::Pending`, shared with the cleanup, owned-FFI-string and
caught-object sweeps: those three copy the entries above their floor and
release them newest first whatever the block looks like, while the `finally`
walk is the one with `Termination::StopWhen(current_block_is_terminated)`, so
it stops at the first body that ends the block. The helper
detaches the frames it runs (restoring them after) so a `return` /
`throw` *inside* `F` cannot re-enter the same frame — this bounds
recursion on `try { return } finally { return }` and gives the
**supersede** rule: once `F` exits abruptly the block is terminated
and the original transfer is dropped.

A `throw` inside `F` is **not** covered by the enclosing try's own
catches (it runs outside the protected region) — sema's
`exception_check` walks the finally body only after popping that try's
catch frame, so an uncaught checked throw there is **E0005**.

#### What a `finally` withholds, and where the release is owed

**What is withheld.**

- A raising site releases the owned locals `drop_insertion` stamped on its
  unwind edge, bounded at the floor `drop_insertion::unwind::unwind_reach` gives it.
- A `try` carrying a `finally` receives **every** class: the `finally` runs on
  the way out and may read a binding declared before the `try`. The site's
  floor is that `try` body's first scope, so the owned locals declared
  *before* the `try` (scopes `[0..floor)`) are **withheld** on its unwind
  edge. They are cut into one level per enclosing `try`, innermost first: the
  scopes opened before that `try` and after the one around it. No level
  overlaps the site's own list or another level. A site no `try` receives has
  floor `0`, releases every scope itself, and withholds nothing.
- On the path where no clause of a `try` accepts the class and the exception
  leaves it, that `try`'s level is released by the **exit release** (below),
  after its `finally`.
  `crates/6-tools/axle_cli/tests/integration/unwind_floor_reach.rs` pins it
  with an mmap-tier buffer, so a floor that moved faults inside the `finally`
  rather than quietly reading freed storage, and counts the one release.

**Why the release cannot ride the entry edge.**

- Releasing on the entry edge, the shape the floor was chosen against, frees
  the buffer before the `finally` that reads it has run.
- The release rides the edge *into* the dispatch chain, and the `finally` of
  the `try` being left runs at the rethrow block that chain ends in, so the
  buffer is freed under the `finally` that goes on to read it.
- The release must run **after** the `finally`, on the frame-exit path.

**Why one shared block cannot carry it.**

- The only point after the `finally` is the shared `try.rethrow` block
  (`exceptions/dispatch.rs::emit_rethrow_tail`).
- Every raising site of the `try` body enters it, directly or through a nested
  `try`'s rethrow, with no site identity left in it.
- The set owed there is **per-site**: a site nested in an inner `try` whose
  `finally` receives is stamped at that inner floor, a site directly in the
  body at the outer one, and the two withheld sets differ.

**Three shapes, and what each costs.**

- **Duplicate the dispatch chain and the `finally` per site.**
  - Each raising site gets its own rethrow: its `finally`, its withheld
    release, its propagation.
  - Plain CFG, no new ABI.
  - The `finally` (arbitrary user code) is emitted once per raising site and
    the chain once per site: a body with N raising sites and C clauses writes
    O(N·(C+1)) blocks where the shared chain writes O(C).
- **A selector at the rethrow.**
  - A selector slot beside each `try`'s value/class slots: each raising site
    stores its own index before branching into the dispatch chain, and the
    rethrow, after the `finally`, switches on it (`selector == k → %site_k`,
    any other value rejoining), with `%site_k` running that site's withheld
    release before rejoining.
  - One slot, one store per site, one block per site, one case per site per
    rethrow. It is a kernel `TagSwitch`, the region every other n-way tag
    branch uses.
  - It reuses the single `finally` emission and the shared chain, and is the
    shape that fits this codegen. **This is the one built.**
- **The existing routing.** None affords it: the release has to follow the
  `finally`, and nothing after the `finally` knows the site.

**The exit release is built** (`exceptions/exit_release.rs`). Its input is sema's
and lives in `hir_passes::memory::drop_insertion`: the **withheld levels**.

- They are the owned locals in the scopes below the site's floor, one
  `WithheldLevel` per enclosing `try`, innermost first, which only the walker
  that holds the scope entries can build
  (`unwind_withheld::withheld_unwind_decs`); codegen re-deriving them would be
  the fact-derivation the pipeline forbids.
- A level is replayed at the rethrow tail of its own `try`. Its locals were
  declared before that `try`, on the way to the site, so they are defined on
  the path that reaches that tail; that `try`'s clauses and `finally` are the
  last code able to read them.
- They are stamped on a call site as `UnwindCleanups::withheld` and handed to
  codegen as `UnwindReplay::withheld`, beside the `[floor..]` list the site
  replays on its own edge.
- A `throw` statement carries them as `HirThrowStmt::withheld`
  (`unwind_withheld::withheld_throw_decs`). Its `[floor..]` releases are
  ordinary statements ahead of the `throw`, so the payload holds the withheld
  half alone, minus every binding the thrown value reads.
- A body that is an `async fn` stamps none: its locals become coroutine-frame
  fields afterwards.

**How it runs.**

- Every `try` scope owns an `exit_release_slot` beside its value and class slots,
  and `PendingException` carries the selector, so no route into a scope can leave
  the previous exception's selector behind. A call site or a `throw` that
  registers withheld levels stores its function-unique `ExitReleaseId`; a site
  with nothing withheld stores `0`.
- A site's levels must number the `try` scopes open around it. A count that
  differs is an internal error (`EXIT_RELEASE_LEVELS_OUT_OF_STEP`): replayed one
  scope off, a level would release a local a handler still reads.
- The releases registered by the sites routed into a scope are kept in
  `ScopeStacks`, one list per open `try`.
- Every rethrow tail is a `try` being left. After the `finally` bodies it has
  just run, each registered site gives up the level of that `try`
  (`ExitRelease::leave_try`, collected by `OwedAtTry::leaving_try`), and
  `ProgramCodegen::emit_exit_release` switches on the selector over the sites
  that owe something there and replays the
  matching level.
- Then the exception goes on: to the enclosing `try`, with its selector and
  what its sites still owe, or out of the frame when no scope is left.
- The case blocks of that switch are named by the site's selector
  (`labels::ll_try_exit_release_site(selector)`), not by list position, so the
  IR reads the same whichever scope adopted the list.

**When the release is owed.**

- A level is owed only on the path where the exception **leaves that `try`**.
  A rethrow that routes into an enclosing `try` replays the inner level and
  keeps the outer ones: the enclosing handler reads below the outer floor, and
  those locals are still live.
- A call and a `throw` statement carry the list. Any other raising node (an
  allocation, an `await`) registers nothing, so its exception past a `finally`
  still leaves what the `try` was entered with unreleased.

## Class registration

At `main`'s prologue, codegen lays every user-visible exception class out as
one `.rodata` array of `(name_ptr, class_id)` rows — `{ ptr, i32 }`, padded —
and hands the whole table to the runtime in a single call:

```llvm
call void @axle_register_exception_classes(table_ptr, count)
```

The rows are compile-time constants, so one call covers the set: a call per
class would buy nothing but a registry write lock and a call apiece — the name
strings are interned either way.

The runtime registry (`axle_runtime::exception::registry::EXCEPTION_REGISTRY`)
maps `class_name → class_id` so `axle_native_throw` can resolve the
class id from the Rust side.

## See also

- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` analysis
- [`../../sema/checks/exception-and-return.md`](../../sema/checks/exception-and-return.md) — E0005 checked propagation
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md) — RuntimeCall builder
- `crates/4-runtime/axle_runtime/README.md` — exception registry detail

## Sharing an unwind epilogue — how it is decided

`post_call_check.rs` takes the kernel's `guard_split` — two blocks, the branch,
and the builder left inside the cold one — and fills the unwind arm in place.
It is `guard_split` rather than a `CondGuard` because the arm is anything but
one call and its terminator is the unwind edge, not a rejoin; a `None` from the
split is a condition folded to a constant, which cannot happen here because it
is a runtime call's return, and is refused (`msg::POST_CALL_GUARD_FOLDED`).

When two sites replay the same cleanups under the same frame, the second takes
`guard_split_reusing` instead: the compare branches to the block the first one
built, and nothing is emitted twice. That is the whole reason a frame owning a
resource and making N raising calls writes the resource's release once instead
of N times. Three things have to hold, and they are checked, not assumed.

**The sites must replay one list, and sema says which.** `walker_ops.rs` mints
fresh node ids per site, so a `HirNodeId` is not an identity; and `drop_insertion`
interns the entry list it built the statements from — the released locals, in
order — into a `CleanupSetId` (`crates/0-base/axle_hir/src/ids.rs`) that two
sites with the same list share. A list holding a `defer` body is never
interned, because that body is user code a second site would run against its own
frame. The statements need no fingerprint at interning time: they are a function
of the entries (`mk_dec_stmt` shapes each one from its local's type), so equal
entries mean equal statements. That equality has to survive the passes that
edit a stamped list afterwards, and the door says which kind of edit it is:
`UnwindEdge::cleanups_mut` is for an edit one site alone receives and **drops
the identity**; `cleanups_mut_keeping_set` (`unwind::node_unwind_cleanups_mut_keeping_set`
on a node) is for an edit applied to every site of a set — `thread_locality`'s
atomicity stamp, `async_lowering`'s frame redirection, `release_nulling`'s null
store, each a function of the statement or the binding it names. The unsafe
direction is a keeping edit that reached one site and not its twins; the cleanup
count the arm records catches a length divergence and nothing else.

**The frame around the cleanups must be the same.** `frame_allows_shared_arm` (`exceptions/unwind_arm.rs`) requires no
enclosing `try` (its dispatch chain carries that scope's floors), no active
`finally` (arbitrary user code), and an empty `cleanup::steps` chain — the
`synchronized` unlocks, owned FFI strings, caught objects and arena rewind are
all named by *this* site's scopes. A site where any of the three is present
emits its own arm.

**The value operands must be sound across the sites.** They are, for a reason
of their own: the arm reloads an `Alloca`-backed binding *inside* the shared
block — the per-block caches rotate on entering it, so no earlier block's load
is reused, which would not dominate — and a `Direct` binding has a single
definition that dominates every site.

The soundness argument the arm carries — *this edge propagates OUT of the frame,
so the normal-path decs are never reached* — is a claim about the terminator,
not about which site took it, so a block entered from several sites states it
just as well. One thing the sharing does not preserve is per-site span: a
debug build would attribute the arm to the site that built it. The compiler
emits no debug info.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Strict LLVM-EH (`invoke` / `landingpad` / `resume`, with MSVC SEH funclets) | not built; the kernel opens no catch pad, catch switch or cleanup pad | a kernel door for the EH pads, then the call sites in `expr/calls.rs` and `exceptions/post_call_check.rs` emitting `invoke` where a poll is emitted today |
| The exit release for the locals a `try` withholds (a selector slot per `try`, one store per raising site, a switch at the rethrow that runs each site's withheld release after the `finally`) | built for a call in a synchronous body; open for a `throw` statement, an allocation, an `await`, an `async fn`, and a local declared inside the outermost `try`, all of which leak when the exception leaves the frame | the withheld list stamped by `walker_ops::stamp_throwing_calls` for the other raising shapes, read by `exceptions/exit_release.rs` |
| A caught object whose binding may escape the handler (`binding_owned = false`) is leaked by design, since no owner takes it | deliberate leak, not a release path; a handler that hands the object on needs an owner transfer | the escape verdict `axle_hir::value_escapes_block` would have to name the new owner before `axle_exception_free` could run on that edge |
| An indirect call through a fat function value keeps the runtime-slot poll, because no callee id classifies it | conservative: a closure that cannot throw still pays the probe | a points-to or effect summary over function values, read by `expr/calls.rs` in place of the unconditional poll |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Limits row: the exit release is "open for a `throw` statement" | A `throw` carries `HirThrowStmt::withheld`, and codegen registers it at the throw site; the body of this page says so | contradiction | `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/throw_exit.rs`, `handle_throw`; `.claude/docs/memory/runtime/propagated-exception.md` |
