# Effects — `may_throw`

**What.** Which exception classes can leave each function: an error mask per
function, stamped on `HirFunction::escapes`. "May this function raise at all" is a
question asked of that mask, never a second stored fact.

**Why.** Codegen emits a post-call failure poll only where a call may raise. A
wrong "cannot throw" deletes a poll and lets an exception cross a call unhandled;
a wrong "may throw" only costs a poll. So **every unresolved site taints**, and
each exception to that rule states its reason below.

**How to read it.** One body walk per function collects the sites that let an
exception out and the static callees; a fixpoint then propagates the mask. The
`try`-side question (which clause covers what reaches each `try`) closes the page.

Index: [`../effects.md`](../effects.md). Sibling pages: [purity](purity.md), [stable callees](stable-callees.md), [termination](termination.md), [cold functions](cold-fn.md).

| Step or question | File | Entry point |
|---|---|---|
| The pass | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/may_throw.rs` | `compute` |
| Which body a call enters | `crates/2-sema/axle_sema_facts/src/call/` | `CallEdge`, `TraitRows::of` |
| The mask type | `crates/0-base/axle_hir_core/src/verdict/effects/error_mask.rs` | `ErrorMask` |
| Ranks of classes | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/error_numbering.rs` | `HirProgram::errors` |
| Per-`try` verdict | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs` | `HirTryCatchStmt::rethrow` |
| Codegen readers | `crates/3-codegen/axle_codegen_lowering/src/read/function.rs` | `may_throw`, `fail_shape` |

```text
 error_numbering ──► ranks
                      │
 body walk: seeds + callees ──► fixpoint over the inverse call graph ──► HirFunction::escapes
                                                                             │
                     ┌───────────────────────────────────────────────────────┤
                     ▼                              ▼                        ▼
          codegen post-call poll             ctor_init zero-fill       licm / branch_outline
```

## `hir_analyses/effects/may_throw.rs`

The answer is a **set**, not a flag: an
[`ErrorMask`](/crates/0-base/axle_hir_core/src/verdict/effects/error_mask.rs) over
the program's dense ranks. A class the program cannot name is the mask's `unnamed`
bit rather than a rank: a `Thread.join` re-stash, an `await`, or a site the
resolver could not reach.

The engine is `axle_sema_kernel::dataflow::propagate_joined`, run over the sites
that let an exception **out** of a body (`CallSites::tainting`, one body walk per
function):

- a resolved site the `catch` clauses around it do not cover;
- the covered sites of a callee whose raise the walk cannot bound by its
  declaration (it launches a task, holds an unresolved site, or re-stashes a
  captured exception).

A `try` that handles the whole `!` set of the call it wraps leaves its caller
clean, so a `try`-wrapping helper forces no poll up its caller chain.

The pass runs again after `fault_lower` (`may_throw_post_fault`, followed by
`call_effects_post_fault`), so a function that lost its last throw site stops
being polled. The second run only shrinks the set.

### One carrier, two doors

The mask is the only fact. Both doors are projections of it:

| Door | Asked by |
|---|---|
| `HirFunction::may_throw()` (`!escapes.is_empty()`) | a reader holding the node: `ctor_init`, `branch_outline`, the hoist gate, `licm`'s snapshot, `hir_dump`, `hir_analyses::abi::return_pointer_claim` |
| `HirProgram::may_throw_for(id)` (the same answer for an id, `false` for one the program does not carry) | codegen's post-call poll, `read::function::may_throw` |

A function `push_function` copies under a fresh id keeps its source's mask, so the
copy answers what its body says. The mask is not serialised: a carried body's
verdict is recomputed in every compilation. A test pins the two doors to the mask
on a real program.

## How a call site is classified for `may_throw`

Which body a call site enters is not resolved here. It comes from
`axle_sema_facts::call`, the one resolution six passes read, which classifies each
site as a `CallEdge` and **reports** a miss instead of judging one. This pass
applies its own policy at each arm.

| Site | Policy | Why |
|---|---|---|
| unknown callee | taints | the taint only adds a poll; assuming non-throwing drops one |
| `HirCallTarget::Import` or `Indirect` target | taints | no points-to analysis over function values, lambdas included |
| `HirCallTarget::TraitMethod` | not tainted: every row's `FunctionId` is an ordinary call edge | the set of bodies is closed ([below](#why-a-trait-call-does-not-taint)) |
| a call through a value of the **C ABI** | not tainted | a bare code address has no thread-local to leave a pending exception in, and no coercion crosses the two ABIs (the one cast pair is `ptr ↔ thin fn`), so an FFI table accessor does not mark its caller chain |
| `new Foo(args)` | edge to `Foo`'s constructor | [below](#constructors-are-three-shapes) |
| `super(args)` | edge to the base constructor | [below](#constructors-are-three-shapes) |
| stdlib handle `_new` declaring no `throws` | exempt | the declared set is empty |

### Constructors are three shapes

- A `new Foo(args)` lowers to an allocation expression (`HeapAlloc` / `StackAlloc`
  / `SharedAlloc` / `ArenaAlloc`), never a `HirCallTarget::Constructor`. So the
  shared resolution recovers a call edge to `Foo`'s constructor from the
  allocation node (by `ctor_of`). Without it, the caller would skip its post-call
  poll and swallow the constructor's exception.
- A `super(args)` is the only constructor call that is a **statement**
  (`HirStmtKind::SuperCall`): the default descent visits its arguments only. The
  shared graph reads the edge off the `base_ctor` the statement carries, resolved
  once at lowering. `nofree` and the `alwaysinline` cycle search read the same
  edge.
- A stdlib handle class' missing `ctor_of` (its synthesised `_new`) is not a taint
  while that `_new` declares no `throws`. A genuine unresolved ctor stays
  conservative.

### Why a trait call does not taint

The set of bodies such a call can reach is closed. Codegen emits a `switch` over
exactly the `trait_dispatch_rows` entries for that trait, keyed on the receiver's
`__type_id`, whose default arm panics (`expr/trait_dispatch.rs`): a receiver
outside the set runs no body. So the scanner inserts every row's `FunctionId` as
an ordinary edge. Tainting instead would mark every function with a virtual call
as throwing, and its callers with it.

The rows are not filled at this pass's position in the schedule, so it derives its
own copy through `axle_sema_facts::call::trait_rows::TraitRows::of`. That is one
expansion of a trait's targets, coercion boxes included (a struct, enum or
primitive reaches a trait-typed slot through a box whose shim is not in the class
table yet), so the two cannot disagree on the reachable bodies.

### The stdlib handle constructor: one edge, two policies

`HashMap` / `File` register their constructor as the synthesised FFI `_new()`
under the mangled symbol, so the class misses the `ctor_of` index and the edge
comes back `CallEdge::UnresolvedCtor { stdlib_handle: true, handle_ctor_throws }`.

| Reader | Policy on that edge |
|---|---|
| `may_throw` | trusts it as far as the declared error set goes: a `throws`-free `_new` is exempt (tainting would force a dead poll on every `new HashMap()`), a `_new` declaring `throws` taints |
| `hir_analyses/effects/nofree.rs` | distrusts it: trusting a handle `_new` to be free-free would stamp its caller `nofree` on an unverified property of foreign code, and LLVM could hoist a load across a free |

The `throws` case cannot happen in the shipped library, and a gate holds it:
`axle_stdlib/build.rs` refuses a handle class (any `extern "C" fn m(self, …)`,
non-exception) whose constructor carries a `!` clause, naming this poll.

## What seeds and what does not

One body walk per function collects both the seed predicate and the statically
known callees. The fixpoint then joins the masks over the *inverse* call graph
through `axle_sema_kernel::dataflow::propagate_joined`, and an unsettled solve
answers the over-approximation.

The seeds:

- `throws T` on a native or machine function (any other function is classified
  by its body alone);
- a direct `throw` no enclosing clause answers;
- an `await` or `timeout` (the consumed handle re-raises its body's exception);
- a launch, which raises when the platform refuses it;
- an unresolved method or ctor.

An unresolved builtin or import edge taints as well. Those call paths gate no
poll of their own, so the error is a kept poll, not a skipped one.

Guard: the tests in `effects/may_throw.rs`.

**Both halves of the seed read the body's own `catch` frames.** The call half
answers through `HirProgram::caught_here` (a site inside a `try` whose clauses
catch everything its callee can leave seeds nothing). The `throw` half reads the
same frames from the same walk. So the mask is what can *leave* the body, never
what it mentions (`read::function::fail_shape`).

### `Thread.join` seeds from the callee's registration

`Thread.join` waits for the thread body, then re-stashes onto the joining thread
whatever that body threw. The declared `!` set names only
`IllegalStateException` (`join`'s own refusal), and the body's class is unknown to
the joining site.

So the fact is a set of `FunctionId`s, `HirProgram::reraises_captured_exception`,
populated where the verb is synthesised (`hir_builder::stdlib_class::native_fn`,
the one place holding both class and method name) and keyed on
`naming::{THREAD_TYPE_NAME, THREAD_JOIN_METHOD}`. Seeding the **callee** carries
the taint to an intermediary `fn helper() { t.join(); }`.

## Who reads the `may_throw` verdict

The set is not only codegen's poll.

| Reader | What it does with the verdict |
|---|---|
| `hir_analyses::memory::ctor_init` | reads it as `ctor_inits_all`: a constructor that can unwind keeps its pre-construction zero-fill, one that cannot drops it |
| `hir_passes::branch_outline` (`&& !f.may_throw()`) | refuses a call that may raise |
| `licm`'s hoist gate | refuses a call that may raise |
| codegen | skips the post-call failure check when clean; gives a function that can leave a failure the signature that carries it ([`failure-transport.md`](../../../errors/failure-transport.md)) |

A rule that adds or removes a member therefore moves a `memset` and two
optimisation opportunities in the same step as the poll.

`licm` and `branch_outline` run before phase 3 and need the verdict then. Each
takes its own snapshot through this same `compute`. The phase-3 table recomputes
it on the final HIR, superseding that snapshot.

Codegen does **not** decide `nounwind` from it. "May throw" is a language fact and
"may unwind" an ABI one, and no Axle function unwinds (a throw stashes a
thread-local and returns), so every function carries `nounwind`
([`attrs-fn.md`](../../../codegen/optimization/attrs-fn.md)).

## What reaches each `try` — `HirTryCatchStmt::rethrow`

`call_effects` (`hir_analyses/effects/call_effects.rs`) walks every body with the
`catch` frames around the cursor to classify each call site. The same descent
answers for each `try`: *can a class reach its catch dispatch that none of its
clauses covers?*

Every construct that can raise belongs to the innermost open `try`:

| Construct | What it contributes |
|---|---|
| `throw` | its rank, or the unnamed escape when it names no numbered class |
| a call | the callee's mask |
| an allocation or `super(...)` | the constructor it runs |
| `await` / `spawn` | unnamed |

When the `try` closes, what its clauses do not cover passes to the next one out,
and `rethrow` is `Never` exactly when nothing is left. A handler body and a
`finally` are walked after the frame is popped, so what they raise goes to the
outer `try`, as at run time. The classification names every `HirStmtKind` and
`HirExprKind` variant (no wildcard).

**The mistake is asymmetric.** A `try` wrongly stamped `Never` sends a class no
clause names into the last handler, which reads an object of another class as its
own. One wrongly stamped `Possible` keeps a tail that never runs. So the default
is `Possible`, an unnamed escape is never covered, and `call_effects_post_fault`
recomputes the verdict against the final masks. Codegen reads it in
`exceptions::dispatch::emit_catch_dispatch`
([`exceptions.md`](../../../codegen/lowering/exceptions.md)).

## See also

- [`purity.md`](purity.md): the memory-effect summary of the same bodies, read by codegen's `memory(...)` attribute.
- [`stable-callees.md`](stable-callees.md): reads `may_throw` as one of its refusals.
- [`../effects.md`](../effects.md): the index of the effects pages.
