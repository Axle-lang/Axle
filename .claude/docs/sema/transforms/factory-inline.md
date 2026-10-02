# `factory_inline` — an allocation behind a call

`crates/2-sema/axle_sema/src/hir_passes/dispatch/factory_inline/`

## The gap it closes

[`escape_promote`](escape-promote.md) is intra-procedural. It promotes
`let a = new Node(i)` to the stack the moment it proves the object does not
escape — and it cannot look through `let a = make(i)`, because inside `make`
the allocation *is* returned, which is an escape there. So the allocation stays
`HeapAlloc`: a `malloc` and a `free` per call.

Written behind the call, `let a = make(i)` reaches a stack promotion only when
the factory is inlined; written where it is used, it is promoted directly. So
the behind-the-call shape pays a `malloc` / `free` pair per call for as long as
nothing inlines `make` — a cost proportional to the call count, not to the
object. LLVM closes the gap at `-O2` by inlining `make` itself and removing the
pair, which is why the gap is invisible at the level people build at; this pass
closes it earlier, matching the behind-the-call shape to the inline one wherever
`make` stays out of line.

## What it does

Splices the factory's returned allocation into the binding, so
`let a = make(i)` becomes `let a = new Node(i)` — the intra-procedural shape
`escape_promote` already solves. No new promotion analysis, no IPO clone.

What the caller gets is then its **own** verdict, not the factory's: a
scope-local binding promotes to the stack, and one whose value is stored into a
buffer that outlives it stays on the heap, exactly as if the user had written
the allocation at that line. Both directions are pinned by
`tests/samples/compile_pass/optimize/factory_inline_promotes_the_returned_object.axle`.

## Placement

Pre-check, **before** `ctor_inline` — a spliced `new C(...)` is a site
`ctor_inline` can then open in turn — and therefore before `escape_promote`. It
cannot sit in the post-check half where `inline_trivial` lives: an allocation
exposed after the escape pass has run is invisible to it.

`PassTier::Lower`, and `Transform::tier` says `Lower` for the same reason
`CtorInline` does — it feeds `escape_promote` the shape that pass promotes, so
it is mandatory for exactly as long as that one is. The row declares
`SemaFact::DropPlan` destroyed, like every pre-check row that moves where a
binding's storage lives.

Disabled on the LSP path: hover on the call would find a `new T(...)` the user
never wrote at that position.

## Why a pre-check inline is admissible

The rule the pre/post split rests on is that inlining must **follow** the safety
walkers, because a substituted body can surface consume / borrow patterns the
`Call` never exposed — and then `ownership::check` reports on shapes the user
did not write.

`ctor_inline` is pre-check anyway, and its licence is that it invents **no new
ownership edge**: `new C(...)` already means the container owns its children.
This pass claims the same licence. `let a = make(i)` where `make` returns
`HeapOwned<Node>` already says the caller becomes the sole owner of a fresh
object; the splice makes the allocation site visible without changing who owns
what.

**The condition that licence actually rests on is the refusal of an `own`
parameter.** A callee that consumes an argument moves the consumption into the
caller's scope when its body is spliced, and `ownership::check` would then see a
move the user never wrote — a diagnostic that appears or disappears with the
optimisation level, which no report can explain. Every other gate condition is
there to keep the pass small; that one is there to keep it sound, and
`transform_independence` is what holds it.

## The gate

Only a `let x = f(pure args);` site whose callee `f`:

- has a body that is exactly `return <heap allocation>` — **no `let`**, so there
  is no `LocalId` to renumber into the caller's frame (whose `locals` carries
  holes, which makes any `max + 1` scheme alias a live induction);
- returns that allocation by value as `HeapOwned<T>`, never a borrow;
- takes no `own` parameter;
- allocates with pure arguments (`HirExpr::is_pure_arith_leaf`, the predicate
  `ctor_inline` and `inline_trivial` both gate on), so a parameter read twice
  duplicates something safe to duplicate;
- is not native, not `async`, and not a `carried_body` stdlib generic.

The call site's arguments must be pure for the same duplication reason, and the
call must supply at least the callee's arity.

## No call graph, and why

A body of that shape **cannot call anything**: `is_pure_arith_leaf` excludes
`Call`, so the allocation's arguments hold none and the body holds nothing else.
The pass is therefore structurally non-recursive — there is no cycle to refuse
and no bottom-up order to compute, for the same reason `inline_trivial` needs
neither (its bodies are pure arithmetic leaves, which also cannot call).

That is worth stating because the obvious design — a call-graph planner in
`axle_sema_kernel` with cycle refusal and a growth budget — would have had
exactly one consumer and nothing to refuse. The engine the kernel does own here
is the one both inliners already ride: `dataflow::iterate_to_fixpoint` for
`inline_trivial`'s rounds, and the fresh-id / substitution mechanism, which is
`axle_hir::splice_expr` (see below).

## The mechanism it shares

The splice itself — clone the body, map its leaves onto the call site, refuse to
descend into a grafted argument, re-stamp every id — is
[`axle_hir::build::splice`], and the map is the shared
`axle_hir::PositionalArgs`. It lives in `axle_hir` rather than
`axle_sema_kernel` because it names `HirExpr`, which R-09 forbids the kernel
(`check_l0_purity.sh`). Both other inliners were routed onto it in the same
change; before that the mechanism existed twice.

## See also

- [`escape-promote.md`](escape-promote.md) — what the spliced allocation feeds
- [`overview.md`](overview.md) — the pre/post split and the row order
- [`../../memory/tiers/overview.md`](../../memory/tiers/overview.md) — the tiers a promoted allocation moves between
