# `factory_inline` — an allocation behind a call

**What this page covers.** The pre-check transform that splices a factory's
returned allocation into the `let` that calls it: the gap it closes, where it
sits, why running it before the checks is admissible, the gate a site must pass,
and the splice machinery it shares.

Module: `crates/2-sema/axle_sema/src/hir_passes/dispatch/factory_inline/`.

`factory_inline` makes `let a = make(i)` visible to the escape analysis as
`let a = new Node(i)`. A **factory** is a function whose whole body is one
returned heap allocation.

```text
  fn make(i : i32) : Node {              let a = make(i);
      return new Node(i);        ──▶     ... becomes ...
  }                                      let a = new Node(i);
```

## The gap it closes

[`escape_promote`](escape-promote.md) is intra-procedural. It promotes
`let a = new Node(i)` to the stack the moment it proves the object does not
escape. It cannot look through `let a = make(i)`: inside `make` the allocation
*is* returned, which is an escape there. So the allocation stays `HeapAlloc`, a
`malloc` and a `free` per call.

Written behind the call, `let a = make(i)` reaches a stack promotion only when
the factory is inlined. Written where it is used, it is promoted directly. The
behind-the-call shape therefore pays a `malloc` / `free` pair per call for as
long as nothing inlines `make`. The cost grows with the call count, not with the
object.

> **Unverified:** that LLVM's inliner removes the same pair once it inlines
> `make`, so the gap matters less at the optimisation level people build at.
> No measurement backs it.

## What it does

The pass splices the factory's returned allocation into the binding. That is the
intra-procedural shape `escape_promote` already solves: the pass adds no new
promotion analysis and clones no function. The un-inlined factory stays in the
program, so a call in any other position still reaches it.

The caller then gets its **own** verdict, not the factory's. A scope-local
binding promotes to the stack. A binding whose value is stored into a buffer
that outlives it stays on the heap, exactly as if the user had written the
allocation at that line. The sample
`tests/samples/compile_pass/optimize/factory_inline_promotes_the_returned_object.axle`
exercises this path.

## Placement

```text
  pre-check:  ... array_idioms -> factory_inline -> ctor_inline
                                  -> escape_analyse -> escape_promote
  ---------------------------- blocking checks ----------------------------
  post-check: inline_trivial -> ... (no factory_inline)
```

(`hir_passes/transforms_schedule/pre_check.rs`.) None of the three rows declares a
`requires`: each is a position, and spelling a position as a dependency is what
the tier rules reject.

- Before `ctor_inline`: a spliced `new C(...)` is a site `ctor_inline` can then
  open in turn. Both must run before `escape_promote`.
- Not in the post-check half, where `inline_trivial` lives: an allocation exposed
  after the escape pass has run is invisible to that pass.
- `Transform::tier` classifies it `PassTier::Lower`, like `ctor_inline`. It feeds
  `escape_promote` the shape that pass promotes, so it is mandatory for exactly
  as long as that pass is, and it stays on at the `-O0` floor.
- The row declares `SemaFact::DropPlan` as a fact it may clear, like the other
  pre-check rows that move where a binding's storage lives (`ctor_inline`,
  `escape_analyse`, `escape_promote`).
- It is disabled on the LSP path (`SPAN_REWRITING` in `hir_passes/pipeline.rs`):
  hover on the call would otherwise find a `new T(...)` the user never wrote at
  that position.

## Why a pre-check inline is admissible

The rule the pre/post split rests on is that inlining must **follow** the safety
walkers. A substituted body can surface consume and borrow patterns the `Call`
never exposed, and then `ownership::check` reports on shapes the user did not
write.

`ctor_inline` runs before the checks, and its licence is that it invents **no
new ownership edge**: `new C(...)` already means the container owns its
children. This pass claims the same licence. `let a = make(i)`, where `make`
returns `HeapOwned<Node>`, already makes the caller the sole owner of a fresh
object. The splice makes the allocation site visible without changing who owns
what.

The licence rests on one condition: **the refusal of an `own` parameter.** A
callee that consumes an argument moves the consumption into the caller's scope
when its body is spliced. `ownership::check` would then see a move the user
never wrote. That diagnostic would appear or disappear with the optimisation
level, and no report could explain it. Every other gate condition keeps the pass
small. This one keeps it sound.

The corpus differential in `axle_sema/tests/transform_independence.rs` does not
hold this licence. It disables only the rows whose tier is `PassTier::Optimise`
(`optional_transforms()`), and `factory_inline` is `Lower`. The refusal is
enforced by the gate itself: `returned_allocation` in
`hir_passes/dispatch/factory_inline/mod.rs` declines a factory with an `own`
parameter, and the caller's ownership is unchanged because the returned value
must be `HeapOwned`.

## The gate

A site is spliced only when it is a `let x = f(pure args);` with a plain
function target (`HirCallTarget::Function`) whose callee `f` passes all of these:

| Premise | Why |
|---|---|
| The body is exactly `return <HeapAlloc>`: one statement, no tail result, no `let` | No `LocalId` must be renumbered into the caller's frame. The caller's `locals` carries holes, so a `max + 1` scheme would alias a live induction. |
| The allocation is returned as `HeapOwned<T>`, never a borrow | The caller must become the owner. A borrow would invent an ownership edge. |
| No parameter is `own` | An `own` parameter's move would land in the caller's scope. See above. |
| The allocation's arguments are pure (`HirExpr::is_pure_arith_leaf`) | A parameter read twice duplicates only something safe to duplicate. The same predicate gates `ctor_inline` and `inline_trivial`. |
| The function may be spliced (`HirFunction::may_be_spliced_into_call_site`) | It is rewritable (`is_rewritable_body`: not `native`, not `async`, not a `carried_body` stdlib generic, not unreached) and not kept out of line (`@inline(never)`, `@heat(cold)`, a `branch_outline` split). |

Two more conditions apply to the call site. Its arguments must be pure, for the
same duplication reason (and so a parameter the allocation never reads can be
dropped). It must supply at least the callee's arity, so every parameter the
allocation reads is covered by the substitution.

A function is not spliced into itself. The gate makes that impossible already
(its body is one allocation), but the walk states it rather than depend on the
argument.

The shape test is silent: a function that is not remotely a factory is not a
refused opportunity. Past it, each refusal is filed against the function with
its blocker.

## No call graph, and why

A body of the gated shape **cannot call anything**. `is_pure_arith_leaf`
excludes `Call`, so the allocation's arguments hold none and the body holds
nothing else. The pass is therefore structurally non-recursive. It needs no
cycle refusal and no bottom-up order.

A call-graph planner with cycle refusal and a growth budget would have
no refusal to make here. The tree's direct-call graph
(`hir_analyses/shared/call_graph.rs`) serves `inline_decision`'s `alwaysinline`
decision and is not consulted by this pass. The kernel engine that
`inline_trivial` uses for its rounds is `dataflow::iterate_to_fixpoint`.

## The mechanism it shares

The splice clones the body, maps its leaves onto the call site, refuses to
descend into a grafted argument, and re-stamps every id. It is `splice_expr`,
with the map `PositionalArgs`, in
`crates/0-base/axle_hir/src/build/splice.rs`. `inline_trivial` splices through
`splice_expr`, and `ctor_inline` splices through its statement form
`splice_stmts` from the same module.

The module lives in `axle_hir` rather than `axle_sema_kernel` because it names
`HirExpr`. Rule R-09 forbids the kernel from naming Axle domain types, and the
`check_l0_purity.sh` gate enforces that.

## See also

- [`escape-promote.md`](escape-promote.md): what the spliced allocation feeds
- [`overview.md`](overview.md): the pre/post split and the row order
- [`../../memory/tiers/overview.md`](../../memory/tiers/overview.md): the tiers a promoted allocation moves between
