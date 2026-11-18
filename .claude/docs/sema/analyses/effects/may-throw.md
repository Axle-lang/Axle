# Effects — `may_throw`

`may_throw` decides which exception classes can leave each function. The verdict is an error mask per function, stamped on `HirFunction::escapes`; "may this function raise at all" is a question asked of that mask, never a second stored fact.

**Why.** Codegen emits a post-call failure poll only where a call may raise. A wrong "cannot throw" deletes a poll and lets an exception cross a call unhandled; a wrong "may throw" only costs a poll. Every unresolved site therefore taints, and the arms below state the reason for each exception to that rule.

**How to read it.** One body walk per function collects the sites that let an exception out and the static callees; a fixpoint then propagates the mask. The `try`-side question, which clause covers what reaches each `try`, closes this page.

Index: [`../effects.md`](../effects.md). Sibling pages: [purity](purity.md), [stable callees](stable-callees.md), [termination](termination.md), [cold functions](cold-fn.md).

## `hir_analyses/effects/may_throw.rs`

Computes, for each `HirFunction`, **which** exception classes can leave it —
a set, not a flag: `HirFunction::escapes`, an [`axle_hir::ErrorMask`] over the
program's dense ranks (`HirProgram::errors`, numbered by `error_numbering`
before this pass). The engine is `axle_sema_kernel::dataflow::propagate_joined`
over the sites that let an exception **out** of a body (`CallSites::tainting`,
one body walk per function): a resolved site the `catch` clauses around it do
not cover, plus the covered sites of a callee that raises beyond its
declaration. A `try` that handles the whole `!` set of the call it wraps leaves
its caller clean, which is what keeps a `try`-wrapping helper from forcing a
poll through its entire caller chain. A class the program cannot name — a
`Thread.join` re-stash, an `await`, a site the resolver could not reach — is
the mask's `unnamed` bit rather than a rank. The pass runs again after
`fault_lower` (`may_throw_post_fault`, followed by `call_effects_post_fault`),
so a function that lost its last throw site stops being polled; the second run
only shrinks the set.

**One carrier, two doors.** The mask is the only fact. The yes-or-no question
has two doors, both projections of it:

| Door | Asked by |
|---|---|
| `HirFunction::may_throw()` — `!escapes.is_empty()` | a reader holding the node: `ctor_init`, `branch_outline`, the hoist gate, `licm`'s snapshot, `hir_dump`, codegen `read::function::body_may_throw` |
| `HirProgram::may_throw_for(id)` — the same answer for an id, `false` for one the program does not carry | codegen's post-call poll, `read::function::may_throw` |

A function `push_function` copies under a fresh id keeps its source's mask, so
the copy answers what its body says; a stored id set would have answered
`false` for it until the next run. The serialised `HirFunction::may_throw: bool`
is still written beside the mask in the same loop, read by no pass; a test pins
the two doors and that flag to the mask on a real program.

Which body a call site enters is not resolved here. It comes from
`axle_hir_facts::call` — the one resolution six passes read — which
classifies each site as a `CallEdge` and, crucially, **reports** a miss instead
of judging one. This pass then applies its own policy to that classification,
and the policy is stated at the arm rather than implied by the resolution: an
unknown callee taints, because the taint only ever adds a poll while assuming
non-throwing drops one and lets an exception cross the call unhandled. Two
facts the edge carries invert that reading, each with its reason at the arm: a
stdlib handle class' synthesised `_new` declaring no `throws`, and a call
through a value of the **C ABI** — a bare code address has no thread-local to
leave a pending exception in, and no coercion crosses the two ABIs (the one
cast pair is `ptr ↔ thin fn`), so an FFI table accessor does not mark its whole
caller chain throwing.

A `new Foo(args)` lowers to an allocation expression (`HeapAlloc` /
`StackAlloc` / `SharedAlloc` / `ArenaAlloc`), never a
`HirCallTarget::Constructor`, so the shared resolution recovers a call edge to
`Foo`'s constructor from the allocation node (by `ctor_of`).
Without that edge a function whose only throwing site is a constructor
invocation would stay out of the set, the caller would skip its
post-call poll, and the constructor's exception would be swallowed. A
stdlib handle class' missing `ctor_of` (its synthesised `_new`) is not a
taint while that `_new` declares no `throws`; a genuine unresolved ctor stays
conservative.

A `super(args)` is the third constructor call shape, and the only one that is
a **statement** (`HirStmtKind::SuperCall`): the default descent visits its
arguments and nothing else, so an expression-only scan never sees the base
constructor it runs. The shared graph reads the edge off the `base_ctor` the
statement carries, resolved once at lowering. Without it a derived constructor
whose only throwing site is `super(...)` into a `! E` base ctor stays out of
the set, and every `new Derived()` skips its poll while the base ctor's
exception crosses it unseen. The edge is the same one `nofree` and the
`alwaysinline` cycle search read, so the omission costs more than a poll.

A `HirCallTarget::Import` or `Indirect` target taints the calling
function **conservatively** (`may_throw = true`): an import is an unresolved
cross-module callee, and Axle has no points-to analysis over function values —
a lambda or function value called through `Indirect` included — so the
concrete throws-behaviour is unknown here. Assuming it non-throwing would let the caller
skip its post-call unwind poll and swallow an exception, so the unknown cases
err toward tainting.

A `HirCallTarget::TraitMethod` is **not** among them. The set of bodies such a
call can reach is closed: codegen emits a `switch` over exactly the
`trait_dispatch_rows` entries for that trait, keyed on the receiver's
`__type_id`, whose default arm aborts — a receiver outside the set runs no body
at all. The scanner therefore inserts every row's `FunctionId` as an ordinary
call edge, and the fixpoint joins them. Tainting instead would mark every
function containing a virtual call as throwing, and its callers with it. The
rows are not filled at this pass's position in the schedule, so it derives its
own copy through `axle_hir_facts::call::trait_rows::TraitRows::of` — one
expansion of a trait's targets, the rows of the coercion boxes included (a
struct, enum or primitive reaches a trait-typed slot through a box whose shim is
not in the class table yet), so the two cannot disagree about which bodies are
reachable.

> **Unverified:** the codegen side of this claim (a `switch` on `__type_id` whose
> default arm aborts) was not traced; only the sema side, `may_throw.rs` and
> `trait_dispatch_rows.rs`, was read.

The sharpest illustration of why the classification reports rather than
decides is the stdlib handle ctor. `HashMap` / `File` register their
constructor as the synthesised FFI `_new()` under the mangled symbol, so the
class misses the `ctor_of` index by construction and the edge comes back
`CallEdge::UnresolvedCtor { stdlib_handle: true, handle_ctor_throws }`.
`may_throw` trusts it exactly as far as the declared error set goes: the edge
carries the emptiness of the synthesised ctor's `throws` (read off the class's
`handle_ctor` fact), so a `throws`-free `_new` is exempt — tainting it would
force a dead exception poll on every `new HashMap()` caller — and a `_new`
declaring `throws` taints like any other throwing constructor. That second
case is unreachable from the shipped library, and by a gate rather than by
reading: `axle_stdlib/build.rs` refuses a handle class (any `extern "C" fn
m(self, …)`, non-exception) whose `constructor` carries a `!` clause, naming
this poll as the reason. `hir_analyses/effects/nofree.rs` distrusts the
**same edge**: trusting a handle `_new` to be free-free would stamp its caller
`nofree` on an unverified property of foreign code, and LLVM could then hoist a
load across a free. One edge, two opposite answers, each named at its arm —
which is exactly what a shared resolution that decided for both would have made
impossible.

**Shape.** One body walk per function collects both the seed predicate (`throws T`
/ a direct throw / an `await` or `timeout` — the consumed handle re-raises its
body's exception — / a launch, which raises when the platform refuses it / an
unresolved method or ctor) and its statically known
callees; the fixpoint then propagates over the *inverse* call graph through
`axle_sema_kernel::dataflow::propagate`, so each function id enters the worklist
at most once and no body is re-walked — `O(N + E)` in the function and call-edge
counts, not quadratic in call-graph depth. Builtins, runtime calls, lambdas and
imports are added conservatively: they go through call paths that never reach
`lower_llvm_call`, so they gate no poll.

Both halves of the seed read the body's own `catch` frames. The **call** half
answers it through `HirProgram::caught_here` — a site written inside a `try` whose clauses
catch everything its callee can leave seeds nothing — and the **`throw`** half
through the same frames, from the same walk: a `throw` no enclosing clause
answers is the only one that seeds. So the mask is what can *leave* the body,
never what it mentions, and a `try` the body writes around its own raise costs
it nothing at the signatures that carry the failure
(`read::function::fail_shape`).

A verb whose call **re-raises an exception its producer captured** seeds
without an edge, from the callee's own registration. `Thread.join` waits for the
thread body, then re-stashes onto the joining thread whatever that body threw.
The declared `!` set cannot carry it — it names only `IllegalStateException`,
`join`'s own refusal, while the class the body chose is unknown to the joining
site, exactly as it is to an `await` — so that set says nothing about the
body's raise, and reading it as the whole answer is what would drop the poll
after `t.join()` the day the declaration changed. The fact is
`HirProgram::reraises_captured_exception`, a set of
`FunctionId`s populated where the verb is synthesised
(`hir_builder::stdlib_class::native_fn`, the one place holding both the class and
the method name) and keyed on `naming::{THREAD_TYPE_NAME, THREAD_JOIN_METHOD}`.
Seeding the **callee** is what carries the taint to an intermediary
`fn helper() { t.join(); }`; a per-call-site fact would leave the helper's own
callers believing it cannot throw.

**Who reads it, and what each turns it into.** The set is not only codegen's
poll: `hir_analyses::memory::ctor_init` reads it as `ctor_inits_all` — a
constructor that can unwind keeps its pre-construction zero-fill, one that
cannot drops it — and `hir_passes::branch_outline` (`&& !f.may_throw()`) and
`licm`'s hoist gate both refuse a call that may raise. A rule that adds or
removes a member therefore moves a `memset` and two optimisation opportunities
in the same step as the poll, which is why the seeding rule above is stated
here rather than only at the reader a change is aimed at. `licm` and
`branch_outline` run before phase 3 and need the verdict then, so each takes its
own snapshot through this same `compute`; the phase-3 table recomputes it on the final HIR, superseding
that snapshot for every reader below.

Codegen reads it twice: it skips the post-call failure check when
`may_throw == false` (zero hot-path cost), and it gives a function that can leave
a failure the signature that carries it
([`../../../errors/failure-transport.md`](../../../errors/failure-transport.md)). It does
**not** decide `nounwind`:
"may throw" is a language fact and "may unwind" an ABI one, and no Axle function
unwinds — a throw stashes a thread-local and returns — so every function carries
`nounwind` ([`../../../codegen/optimization/attrs-fn.md`](../../../codegen/optimization/attrs-fn.md)).

### What reaches each `try` — `HirTryCatchStmt::rethrow`

`call_effects` (`hir_analyses/effects/call_effects.rs`) walks every body with
the `catch` frames the cursor sits inside, to classify each call site. The same
descent answers a second question for each `try`: *can a class reach its
dispatch chain that none of its clauses covers?* Every construct that can raise
belongs to the innermost open `try` — a `throw` (its rank, or the unnamed escape
when it names no numbered class), a call (the callee's mask), the constructor an
allocation or a `super(...)` runs, and `await` / `spawn` (unnamed). When the
`try` closes, whatever its clauses do not cover is passed to the next one out, and
`rethrow` is `Never` exactly when nothing is left. A handler body and a `finally`
are walked after the frame is popped, so what they raise goes to the `try`
outside, as it does at run time.

The classification names every `HirStmtKind` and `HirExprKind` variant (no
wildcard), so a new construct has to state what it can raise.

The mistake is asymmetric. A `try` wrongly stamped `Never` sends a class no
clause names into the last handler, which then reads an object of another class
as its own; one wrongly stamped `Possible` keeps a tail that never runs. So the
default is `Possible`, an unnamed escape is never covered (a clause cannot be
shown to name a class nobody named), and the verdict is recomputed by
`call_effects_post_fault` against the final masks. Codegen reads it in
`exceptions::dispatch::emit_dispatch_chain`; see
[`../../../codegen/lowering/exceptions.md`](../../../codegen/lowering/exceptions.md).

## See also

- [`purity.md`](purity.md): the memory-effect summary of the same bodies, read by codegen's `memory(...)` attribute.
- [`stable-callees.md`](stable-callees.md): reads `may_throw` as one of its refusals.
- [`../effects.md`](../effects.md): the index of the effects pages.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| The serialised `HirFunction::may_throw: bool` | Written beside the mask, read by nobody | Removed with the next metadata schema bump, which moves every later field of a carried body |
