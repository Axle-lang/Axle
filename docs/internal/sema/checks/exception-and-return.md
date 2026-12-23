# `exception_check` + `return_type` — E0005 / E0001 + return type compat

**What this page covers.** The exception-coverage walk and the return-type
check. Every exception a call may raise must be caught by an enclosing `try` or
declared in the caller's `!` set. A `return` must produce a value the declared
return type accepts. Both rules are needed because codegen trusts sema's
verdict: an uncovered throw would unwind past a frame that owns no cleanup for it.

```text
call site ──► callee's `!` set ──► covered by a catch frame?  ── yes ──► OK
                                          │ no
                                          ▼
                              covered by the function's own `!` set? ── yes ──► OK
                                          │ no
                                          ▼
                                       E0005
```

## `exception_check.rs` — E0005 / E0001

The walk lives in `crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/exception_check.rs`.
It is a `HirVisit` walk. For each call whose callee declares a thrown type `X`
in its `HirFunction::throws` set (`HirCallTarget::Function`, `Method`, or
`Constructor`), it verifies the call is either:
- Inside a `try { } catch e : X { }` whose catch clause covers `X` (the class or an ancestor), or
- Inside a function whose own `!` error set (lowered to `HirFunction::throws`) lists `X`.

Otherwise it reports **E0005**. `Builtin`, `Indirect`, and `Import` targets
carry no error set, so they are not gated.

A `new Foo(args)` is an allocation expression, not a
`HirCallTarget::Constructor`, so the walk also resolves the constructor
of every `HeapAlloc` / `StackAlloc` / `SharedAlloc` / `ArenaAlloc` site
(via `resolve_alloc` in `crates/2-sema/axle_sema_facts/src/call/resolution/resolve.rs`)
and runs the same coverage check
against the ctor's `!` set. Without this a constructor's checked
exception would be silently bypassed at every `new` site.

A `super(args)` inside a derived constructor is a statement
(`HirStmtKind::SuperCall`) carrying the base constructor sema resolved at
lowering, so the walk checks that ctor's `!` set at the `super` site the
same way. A derived constructor that relays a base ctor's checked
exception must therefore catch it or declare it, like any other caller —
otherwise the relay is the one unattested throw site in the program, and
`may_throw` (which reads the same edge) would be the only thing standing
between it and a skipped poll.

A call through a **trait-typed receiver** (`HirCallTarget::TraitMethod`)
has no single static callee, but the trait *contract* declares the method's
`!` set — the union every declarer must honour. `check_trait_method_throws`
reads the contract's `throws` off `HirTypeDef::Trait` and runs the same
coverage check (`check_throws_set`, shared with the direct-call / `new` paths),
so an exception cannot cross a trait-typed call unhandled even though the
concrete body is selected only at runtime by `__type_id`.

A `throw f()` is one uncovered requirement when `f` itself declares the thrown
class: the call arm reports it at the call's span and `check_throw` stays
silent. Every other class in `f`'s set is still charged by the call arm, and a
trait or `async` callee keeps both checks.

### A launched callee raises where its handle is consumed

`spawn f()` and a call to an `async fn` hand back a `Future` handle, and
the callee's throw is re-raised by the verb that drains the handle —
`await`, `.timeout(ms)`, `Future::all` — not at the launch. So the callee's
`!` set travels with the handle (`handle_origins`), and the walk charges it
where the handle goes:

| The handle | Charged at | Against |
|---|---|---|
| consumed in the function that minted it | the consuming verb | the catch frames there, and the function's own `!` set |
| leaving that function — returned (by `return` or the body's tail), passed to a call, stored into a field, through a pointer or into an element of anything but a local, put in a struct | where it leaves | the function's own `!` set **alone**: no `catch` of it stands where the handle is consumed |
| dying unconsumed — a launch discarded as a statement, or a local some path out of the function reaches without reading it | the statement, or the local's declaration | nothing: no `catch` and no `!` set covers it, because the runtime discards the exception of an abandoned task |

So the launch charges nothing: a `try` around the `await` alone covers the
task (`compile_pass/concurrency/spawned_throw_caught_around_the_await_alone.axle`),
and a `try` around the launch covers nothing once the handle leaves it
(`compile_fail/exceptions/future_returned_out_of_its_try.axle`,
`compile_fail/exceptions/async_call_returned_out_of_its_try.axle`,
`compile_fail/exceptions/future_handed_to_a_helper_inside_a_try.axle`).

A handle that dies unconsumed is charged unconditionally
(`exception_check/abandoned_handles.rs`): the runtime lets the abandoned task
run to its end and discards what it raised (`AbandonedOutcome::release`), so
no frame could ever receive it. A launch whose callee declares nothing charges
nothing, and a body that must run unattended catches what it can raise and
declares nothing. The unread-local half asks the question E0769 asks
(`handle_flow::handles_unread_at_exit`, `Unread::SomePath`), so the two checks
agree on which handles are lost. Samples:
`compile_fail/concurrency/spawn_discarded_of_a_throwing_task_loses_its_exception.axle`,
`spawn_handle_never_read_loses_its_exception.axle`,
`handle_read_on_one_path_only_loses_its_exception.axle`,
`async_call_dropped_loses_its_exception.axle`; passing twins
`compile_pass/concurrency/dropped_task_that_declares_nothing_is_allowed.axle`
and `task_exception_received_where_the_handle_is_awaited.axle`.

`handle_origins` traces, per function, which launches each local holds
handles from: a flow-insensitive union over every write into the local (a
`let`, an assignment to it or to one of its elements, a `for … of` element),
closed over copies between locals, so a local written from two launches
answers for both. A handle-valued expression is made of the launches it
performs (a `spawn` task, a call typed `Future`) and the locals it reads,
through an index, a tuple element, an array or tuple literal, a ternary, a
`match`, a block's value and an `Future::all` join.

- **A plain function returning a `Future`** counts as minting it, its `!`
  set naming what the handle may raise — the stdlib's convention
  (`HttpClient::getAsync(url) : Future<string> ! IOException`, whose body
  `return spawn blockingGet(url)` is charged against that set). Its call is
  charged at its own site too, since a plain body may raise before it hands
  the handle over; consumed on the spot, the one charge stands.
- **An `async fn` call** charges nothing at the call: the call builds the
  machine and runs none of the body.
- **A handle the function did not mint** — a parameter, a field read, a
  call's result handed through — carries nothing at its consumption: the
  function that let it go answered for it against its own `!` set.
- **A `Thread::run` / `Thread::create` entry** stays charged at the launch:
  `join()` re-raises the thread's throw, and the launch is where the walk
  places it.

Which way this runs: the function letting a handle go answers for what the
handle raises wherever it is consumed, and the function consuming it is
charged nothing, so a callee that receives a handle and declares nothing may
let the raise through its frame — its caller declared it. The residual hole
is a received handle the callee stores on the heap and that a third
function, after the caller returned, consumes: no binding traces it there.

The `finally` block is walked with its own catch frame (`hir_checks/exceptions/exception_check.rs`); the runtime order is documented in `codegen/lowering/exceptions.md` (`axle_codegen_lowering/src/exceptions/finally.rs`).

A `finally` block is walked **after** the enclosing try's catch frame
is popped: the finally runs outside the protected region, so a
`throw` (or a call to a throwing callee) inside it must be covered by an
**outer** catch or the function's own `!` error set — otherwise it is
**E0005**, exactly as if it sat after the whole `try`/`catch`. A copy of the
block at an exit sits in a `LeaveTry`, which is walked the same way: outside the
`try` it leaves, inside every one around.

```axle
fn readFile(path : string) : string {
    return open(path).read();   // E0005: open() declares ! IOException
}

fn readFile(path : string) : string ! IOException {
    return open(path).read();   // OK
}
```

### One model, no exemption, both sides of the stdlib seam
Every thrown or propagated exception must be declared in the enclosing `!` set
or caught — any family, `RuntimeException` and `Error` included, in user code
and in the standard library's own build alike. There is no second model and no
flag selecting one.

Uniformity is the point, and it is asymmetric in cost. The code with the least
licence to let an undeclared exception escape is the code every user program
calls, and a standard library exempted from the rule hides what it raises where
nobody looks: not at its own build, which succeeds, but at run time in the
caller, as an exception no `catch` was written for. So a stdlib function's `!`
set is its complete contract, and the status-line parser of `axle/net/httpreq.axle`
handles what its `substring` cuts can raise, with a `catch _`, rather
than letting it out of a `: i32` signature.

Nothing marks a family as more or less obliged. A marker that selects an
exemption is a marker whose removal is invisible — every build stays green and
the contract is simply gone — and a marker kept for documentation once the
exemption goes is one the next reader believes still gates something.

Coverage is **polymorphic**: catching (or declaring)
a parent covers every descendant, because the check walks the thrown
class's `base` id-chain (`HirProgram::thrown_chain`) and matches any `TypeId` in
the active catch frames or the function's own error set
(`ThrownChain::is_covered`). A non-class / non-throwable thrown or caught value
is rejected with **E0001** (`throw_non_exception` / `catch_non_throwable`,
gated by `class_is_throwable`).

> **Invariant — id-based coverage ≡ id-based catch.** This check decides
> coverage by **`TypeId`** (the thrown class's `base` id-chain via
> `HirProgram::thrown_chain` / `ThrownChain::is_covered`), aligned with codegen's *capture*
> by **TypeId** (`HirProgram::catch_closure`, see
> [`codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md)).
> Keying coverage on the id rather than the simple class name closes the
> cross-module aliasing hole: two exception classes that share a simple name
> across crates do not cover one another, so sema's verdict cannot diverge
> from codegen's id-based dispatch.
> The models coincide because the `class_is_throwable(id)` gate filters both
> `throw` and `catch` upstream of the match, and a cross-module
> stdlib↔user throw is reconciled by `axle_native_throw(name, …)`. A user
> subtype of a stdlib exception caught by a parent
> (`exception MyIO extends IOException` caught by `catch e : Exception`) is the
> seam where the two could drift; `compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle`
> pins it.
>
> The id-set is `HirProgram::catch_closure` (`axle_hir`, `program/query/queries.rs`),
> which reads the closure sema stamps through `hir_analyses::subclass_closure`.
> The codegen side is in the codegen exceptions page.

The one place throws are compared **by name, not by `TypeId`**, is trait
conformance: `trait_conformance.rs`'s `impl_throws_within_contract` checks that
an implementing method throws no *more* than the trait contract's `throws` set
promises — every declared throw, not only a family that once carried a marker,
because a call through a trait-typed receiver sees the contract's set and
nothing else. It reuses the thrown chain's `names` (`HirProgram::thrown_chain`)
deliberately — a stdlib trait
synthesised from `stdlib_meta.bin` / `runtime_meta.bin` resolves its `throws`
names to fresh `TypeId`s distinct from the ones the class that declares the trait resolves,
so a `TypeId` comparison would spuriously reject every conforming stdlib impl
(the synthesized-exception distinct-`TypeId` landmine). Coverage keying stays
id-based; only this declarer-vs-contract subset comparison is name-based.

**Both sides of that comparison fail towards accepting, and the two are
separate claims.** An implementation throw whose class name does not resolve
yields an empty chain and is skipped. A *contract* that declares throws none of
which resolve is a contract this compilation could not read — not a contract
that permits nothing — and is skipped too. Guarding only the implementation
side makes an unreadable contract indistinguishable from an empty one, which
rejects every conforming declarer rather than accepting a non-conforming
one: the failure runs the opposite way from the one the name-based comparison
was written to prevent, and looks the same from the outside.

A stdlib trait's contract reaches the check across `stdlib_meta.bin`, so
`HirTraitMethodExport::throws` carries the **names** taken from the AST
(`collect_throws_names`, keyed `Trait.method`), for the same reason
`HirFunctionExport::throws` does: a module is compiled alone, so a
cross-module exception class is not a `HirType::User` on the way out and
reading the HIR drops it. The pair
`compile_pass/traits/impl_stdlib_trait_contract_throws.axle` and
`compile_fail/exceptions/impl_throws_beyond_stdlib_trait_contract.axle` holds
both directions across that crossing; the same pair against a locally declared
trait cannot, since a lost contract rejects the conforming case too.

| | Coverage check (`ThrownChain::is_covered`, thrown ↔ caught / `!` set) | Trait conformance (`impl_throws_within_contract`) |
|---|---|---|
| Compares by | `TypeId` (`ThrownChain::ids`, the `base` id-chain) | class **name** (`ThrownChain::names`) |
| Why | aligned with codegen's *capture* by `TypeId` (`HirProgram::catch_closure`) — the two verdicts must never diverge | a stdlib trait's contract resolves its `throws` names to `TypeId`s distinct from the ones the class that declares the trait resolves (fresh per `stdlib_meta.bin` decode); a `TypeId` comparison would spuriously reject every conforming stdlib impl |
| Failure direction on an unresolved name | — (names are not compared here) | fails towards **accepting**: an unresolved implementation throw ⇒ empty chain, skipped; an unresolved *contract* throw ⇒ the whole contract is skipped (not treated as empty, which would reject every conformer) |
| Pinned by | `compile_pass/exceptions/user_subtype_stdlib_caught_by_parent.axle` | `compile_pass/traits/impl_stdlib_trait_contract_throws.axle` + `compile_fail/exceptions/impl_throws_beyond_stdlib_trait_contract.axle` |

### Owned-local release on the propagation edge

This check governs *which* exceptions may propagate; the memory model
governs *what is freed* when one does. When an exception leaves a frame
with no enclosing `try`, the owned locals live at the throwing call must
still be released on the synthesised unwind edge — `drop_insertion`
stamps them per call site and codegen re-emits them before propagating.
A throwing **constructor** unwinds the same way: the ctor-invoking
allocation expression (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` /
`SharedAlloc`) carries the stamp on its own node id, and codegen's
`call_ctor` reads it on the post-ctor unwind edge.
See
[`../../memory/runtime/propagated-exception.md`](../../memory/runtime/propagated-exception.md).

## `return_type.rs` — E0001 return compat

The check is `crates/2-sema/axle_sema_passes/src/hir_checks/types/return_type.rs`. It
checks each `return expr` is compatible with the declared return type. The rules
are [`../typing/assignability.md`](../typing/assignability.md)'s `Return`
context: two integers of the same signedness, an integer into a float, and
`f32 → f64` are accepted — **including a narrower integer width**. A narrowing
return is not an error: `hir_passes::numeric::return_widening` wraps the value in
a truncating `Cast`, so the conversion is explicit in the HIR and codegen has
nothing to guess. A float into an integer, or a signedness flip, is refused.

```axle
fn returnsI32() : i32 {
    return 42 as i64;           // OK: narrowed by an inserted truncating cast
}

fn returnsI32FromFloat() : i32 {
    return 3.9;                 // E0001: float → int is refused
}

fn returnsString() : string {
    return null;                // E0001 (string non-nullable)
}
```

## See also

- [`flow-reachability.md`](flow-reachability.md) — E0009 (missing return) + reachability
- [`../typing/assignability.md`](../typing/assignability.md)
- [`../../errors/catalogue.md`](../../errors/catalogue.md)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A received handle that the callee stores on the heap and a third function consumes after the caller returned | not traced: no binding follows the handle there | `hir_checks/concurrency/handle_origins.rs` |
| `Builtin`, `Indirect` and `Import` call targets | carry no error set, so they are not gated | `exception_check.rs`, once those targets carry a `!` set |
| Sema-side ordering of the `finally` walk | not confirmed by an excerpt | `hir_checks/exceptions/exception_check.rs`, `finally` arm |
