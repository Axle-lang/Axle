# Exceptions lowering — the failure transport, throw and class registration

**What.** How a thrown exception travels out of a callee, and how each call site learns that it did. The catch side (dispatch, the caught object, `finally`) and the unwind edges have their own pages.

**Why.** Axle's failure transport is a polling design: a raise sets a slot or a return tag, and each call site checks it. It needs no unwind tables and works on every target, Windows included.

**How.** A raise either writes a failure record and returns a tag, or stashes into a thread-local slot. Every call site that can fail polls for it and branches to the unwind edge that sends the failure on.

`axle_codegen_lowering/src/exceptions/` — Axle's try/catch implementation is a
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

A failure crosses from one transport to the other at exactly two places, both in `exceptions/unwind.rs` and `post_call_check.rs`: a frame that is **not** tagged re-arms the slot (`__axle_throw`) with what it read from a record, and a **tagged** frame that meets a failure raised through the slot (a constructor, an `await`, a native throw) takes it out of the slot into its own record.

`FailureSource` says which of the two a site's arm reads.

[`failure-transport.md`](../../errors/failure-transport.md) is the model of the transport.

```text
 callee fails
   ├─ tagged:      write (payload, class id) in the caller's record, return tag != 0
   └─ not tagged:  __axle_throw stashes in the thread-local slot, return normally
                          │
 call site:  branch on the tag  |  axle_has_exception()
                          ▼
              post_call.unwind  (see unwind-edges.md)
```

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `throw` | `exceptions/throw.rs` | `lower_throw` |
| Poll after a call | `exceptions/post_call_check.rs` | `emit_post_call_unwind_check` |
| Leave the frame on a throw | `exceptions/unwind.rs` | `emit_unwind_terminator` |
| `LeaveTry` | `exceptions/leave_try.rs` | `lower_leave_try` |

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
| `symbol::CURRENT_EXCEPTION_CLASS_ID` | `axle_current_exception_class_id` | Read the stashed `class_id` without clearing the slot — feeds the `switch` of the catch dispatch. |
| `symbol::UNHANDLED_EXCEPTION` | `axle_unhandled_exception` | Terminal abort: print the class and its `message`, free the arena, `exit(1)`. Emitted by `emit_unwind_terminator` in `main`. The class comes from the registry by id, or — for a native raise the registry could not place — from the name kept at the throw. |
| `symbol::REGISTER_EXCEPTION_CLASSES` | `axle_register_exception_classes` | `(table_ptr, count) → void` — emitted once at `main`'s prologue, over a `.rodata` array of `(class_name_ptr, class_id)` rows covering every user-visible exception class, and only for a program `uses_exceptions` marks as handling them. `symbol::REGISTER_EXCEPTION_CLASS` is the same registration for one class, kept for the runtime's own tests. |
| `symbol::EXCEPTION_FREE` | `axle_exception_free` | `(ptr) → void` — free a consumed exception object. Emitted on every exit that abandons the catch binding (normal completion, `return` / `break` / `continue`, or a `throw` that leaves the handler) — the catch binding is the caught object's single owner. Null- and native-placeholder-safe: a non-class throw or a cross-call stdlib (placeholder) catch is a no-op. libc-frees by pointer alone, so a subclass instance larger than the base it was caught as is fully reclaimed. It first releases the `message` buffer at field 0 (`axle_string_free`: null- and literal-safe), which the object owns — see [Who owns the message](catch-and-finally.md#who-owns-the-message). |

There is **no** `axle_is_subclass` or `axle_get_exception_class_id`
runtime helper. The static class id of the thrown value is known to
sema and stamped on the throw stmt itself; the catch dispatch is one
`switch` on it ([catch and finally](catch-and-finally.md)).

## HIR shape

`HirStmtKind::Throw(HirThrowStmt { value, thrown_class })` carries both the operand and the resolved class id. Sema's `stmt::exceptions::throw` peels the value's `HirType` through `peel_class_id` at lowering time so codegen reads `throw.thrown_class.map(|t| t.0)` without re-walking the type.

`None` means a non-class throw — the abort path doesn't need a class id, and the catch dispatch treats the absence as "doesn't match any catch".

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

The gate that leads is `call_conv::has_internal_linkage` — the same one `is_fastcc_eligible` asks.

A relocatable bitcode blob (the stdlib and runtime build) is compiled from its own program, so the `address_taken` set it sees is not the one a binary linking it computes; shaping a signature there would ship a definition whose caller declares another.

So the transport is confined to a whole-program or split build of one program, and the shipped stdlib bitcode is untouched by it.

`types::callable::carry_failure` builds the tagged return —
`{ i64 tag, T }`, or the bare `i64` when `T` is `void` — and the failure record
pointer trails the user parameters for the reason the closure environment does: every
param-position attribute keeps its slot.

The return *position* is the one thing the pair costs. `return_attrs` states `nonnull`, `noundef`, `dereferenceable` and `noalias` about the value a function returns, and a tagged declaration has no such value: its return slot holds the aggregate.

So a tagged function is declared with no return attributes at all (`declare.rs`'s `with_return`), and a fallible factory loses the `noalias` its fresh allocation had earned. Stating it per field is not something LLVM offers.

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
br i1 %fail, label %post_call.unwind, label %post_call.cont
```

`extractvalue` on a register the call just produced is what the optimiser sees
through; a tagged call is never marked `tail`, because the record points
into the calling frame and a tail call would let the callee's frame start where
that one ends.

**One failure record serves a whole frame** (`ProgramCodegen::failure_record`).

A tagged frame hands its callees the record it was itself given, so a failure it only forwards is already where its caller will look and needs no copy; a frame given none (the entry point, a coroutine machine, anything the runtime drives) keeps one `{ ptr payload, class id }` slot of its own (`EmitState::failure_record_slot`, allocated on first need).

The arm of a failing site loads `(payload, class id)` from it into SSA *before* any `finally` or cleanup runs, which is what lets a later failure caught inside that code overwrite the record without losing the first.

In a tagged frame the record also makes a `throw` cost no runtime call:
`emit_failure_exit` writes the pair and returns the tag, where any other frame
re-arms the runtime slot with `__axle_throw`. The one throw that still goes through the
runtime is a stdlib exception (`axle_native_throw` resolves the class by name),
whose slot is emptied into the record at once.

## Throw

`throw Foo(args)` builds the exception object, then `lower_throw` picks one of two exits by whether a `try` scope is open.

| Open `try` scope | What is emitted |
|---|---|
| yes | the cleanups registered inside the body, the caught objects of handlers opened inside it, the withheld releases registered, then `TryScope::receive` stores `(ptr, class_id)` in the scope's slots and branches to its dispatch block |
| no | the `cleanup::steps::emit` chain, then the frame is left |

Leaving the frame depends on the transport of the current function. A tagged frame writes the pair in its failure record and returns the tag (`emit_failure_exit`), with no runtime call.

Any other frame calls `__axle_throw(value, class_id)`, which stashes the exception, and returns. An unhandled exception that reaches `main` aborts through `axle_unhandled_exception`.

**Cross-module stdlib-exception throws.** A throw whose class is a **stdlib** exception (the thrown type is in `HirProgram::stdlib_exception_classes`, read by `read::class::stdlib_exception_name`) does *not* use the raw-`class_id` path: `lower_throw` routes it through `axle_native_throw(class_name, message)` instead (`Thrown::abort_by_class_name`).

A stdlib exception's `TypeId` differs between the stdlib bitcode module (where the throw may be emitted) and the user program (where the `catch` clause matches), so raw ids would miss.

Canonicalising through the runtime's name→id registry (populated
by `main`'s class prologue) makes the catch match by **name** regardless
of the emitting module. User-defined exception classes keep the
raw-`class_id` path (same id on both sides).

This is the one throw lowering that hands **no pointer** on: the runtime gets the message and the `catch` downstream binds the per-thread placeholder, so the thrown instance has no later owner.

`Thrown::abort_by_class_name` releases it there, gated on `HirThrowStmt::value_owned` — `drop_insertion`'s verdict on whether the throwing frame was that object's sole owner, read off the drop-insertion verdict.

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
br i1 %fail, label %post_call.unwind, label %post_call.cont

; a callee that raises through the runtime slot
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %post_call.unwind, label %post_call.cont
```

`exceptions/post_call_check.rs` takes the question as an argument (`emit_post_call_unwind_check`) and runs the same arm behind either; `emit_polled_unwind_check` is the door for the sites whose callee cannot carry it — the runtime verbs (`await`, `join`, a timeout), a constructor, a dispatch-row body, a spawn target.

The arm that runs is the same for both; only where it finds the pair differs (`FailureSource`), and two sites of one cleanup set share an arm only when they read it from the same place.

Sema's [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) computes `may_throw`; codegen skips the check for calls proven non-throwing → zero cost for the normal hot path.

The mask is built over every call shape — a `Call`, the constructor an allocation runs, and the base constructor a `super(...)` statement runs — so the poll after `new Derived()` is present whenever any constructor up the chain can throw.

The proof is a property of the **site as well as the callee**: a call written inside a `try` whose clauses catch everything the callee's `!` set names lets nothing out, so neither the surrounding function nor its callers carry a poll for it.

**That includes a virtual call.** A trait dispatch reaches a closed set of bodies: `expr/trait_dispatch.rs` emits a `switch` over exactly the `trait_dispatch_rows` rows, keyed on the receiver's `__type_id`, whose default arm calls `axle_panic_msg` and aborts — a receiver outside the set runs no body at all.

So the join of `may_throw` over the rows bounds what the dispatch can raise; if that set were wrong, the `switch` would be wrong first.

An **indirect** call is the one site with no callee to classify it by, so the
lowerer asks the value's own type instead: a thin value is a bare C code
address, which cannot leave a pending exception, and `expr/calls.rs` skips the
poll for it. A fat (Axle) value may hold a closure that throws, and keeps it.

- `may_throw` takes those rows as precise call edges rather than tainting every
  dispatching function `unresolvable` — the taint that would make one virtual
  call mark a whole caller chain as throwing.
- The lowerer gates its merge-block poll on the same set.
- The table is filled after `may_throw`'s position in the schedule, so
  `may_throw` derives its own copy through `axle_sema_facts::call::trait_rows::TraitRows` — the
  same pure builder, coercion-box rows included, so the two cannot disagree
  about which bodies are reachable. Every reader of a trait's targets (the
  throw, suspension and reachability walks) takes that one value.

An **indirect** call through a function value stays conservative: Axle has no
points-to analysis over function values, and assuming non-throwing there would
drop a live poll and let an exception skip its handler.

Per CONV-001 ("sema decides, codegen reads"), codegen never re-derives throwing-ness: `may_throw` (per callee, drives the poll; `nounwind` is on every function, since no Axle function unwinds) and `uses_exceptions` (per program, gates the class-registry prologue) are both stamped by sema and read off the field.

The `subclass_closure` is the same idiom — computed once in sema, read by the catch dispatch, never re-walked in the backend.

The catch side is in [`catch-and-finally.md`](catch-and-finally.md): the catch dispatch that matches a pending exception to a clause, the release of the caught object, and the `finally` bodies. The branch a failing poll takes is in [`unwind-edges.md`](unwind-edges.md).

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

- [`catch-and-finally.md`](catch-and-finally.md) — the catch side: dispatch, the caught object and `finally`
- [`unwind-edges.md`](unwind-edges.md) — the branch a failing poll takes, and the sites that share one arm
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` analysis
- [`../../sema/checks/exception-and-return.md`](../../sema/checks/exception-and-return.md) — E0005 checked propagation
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md) — RuntimeCall builder
- `crates/4-runtime/axle_runtime/README.md` — exception registry detail

Guard: `crates/6-tools/axle_cli/tests/integration/exception_poll_coverage_ir.rs`, `thrown_exception_release_ir.rs` and `crates/3-codegen/axle_codegen_lowering/src/exceptions/tests.rs`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Strict LLVM-EH (`invoke` / `landingpad` / `resume`, with MSVC SEH funclets) | not built; the kernel opens no catch pad, catch switch or cleanup pad | a kernel door for the EH pads, then the call sites in `expr/calls.rs` and `exceptions/post_call_check.rs` emitting `invoke` where a poll is emitted today |
| An indirect call through a fat function value keeps the runtime-slot poll, because no callee id classifies it | conservative: a closure that cannot throw still pays the probe | a points-to or effect summary over function values, read by `expr/calls.rs` in place of the unconditional poll |
