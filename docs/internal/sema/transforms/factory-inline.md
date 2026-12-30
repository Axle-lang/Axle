# `factory_inline` — an allocation behind a call

**What.** The pre-check transform that splices a factory's returned allocation
into the `let` that calls it.

**Why.** The escape analysis cannot look through a call, so an allocation behind a
factory would stay on the heap.

**How to read it.** The gap, the position, why running before the checks is
admissible, the gate a site must pass, then the shared splice machinery.

Module: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/factory_inline/`.

`factory_inline` makes `let a = make(i)` visible to the escape analysis as
`let a = new Node(i)`. A **factory** is a function whose body is one
returned heap allocation, with scalar bindings ahead of it, or an object it builds
in place by calls that keep nothing of it.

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
the factory is inlined. Written where it is used, it is promoted directly.

The behind-the-call shape therefore pays a `malloc` / `free` pair per call for as
long as nothing inlines `make`.

The cost grows with the call count, not with the object.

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
- It is disabled on the LSP path (`SPAN_REWRITING` in `hir_passes/config.rs`):
  hover on the call would otherwise find a `new T(...)` the user never wrote at
  that position.

## Why a pre-check inline is admissible

The rule the pre/post split rests on is that inlining must **follow** the safety
walkers. A substituted body can surface consume and borrow patterns the `Call`
never exposed, and then `ownership::check` reports on shapes the user did not
write.

`ctor_inline` runs before the checks, and its licence is that it invents **no
new ownership edge**: `new C(...)` already means the container owns its
children. This pass claims the same licence.

`let a = make(i)`, where `make`
returns `HeapOwned<Node>`, already makes the caller the sole owner of a fresh
object. The splice makes the allocation site visible without changing who owns
what.

The licence rests on two conditions. The first is **the refusal of an `own`
parameter.** A callee that consumes an argument moves the consumption into the
caller's scope when its body is spliced. `ownership::check` would then see a move
the user never wrote. That diagnostic would appear or disappear with the
optimisation level, and no report could explain it.

The second applies to a body that builds its object before returning it: **every
call on the object keeps nothing of it and cannot raise.** A parked object would
leave the caller's frame holding an address a longer-lived name keeps, and an
exception edge in the spliced statements would move the object's cleanup onto the
caller's unwind edge.

Every other gate condition keeps the pass small. These two
keep it sound.

The corpus differential in `axle_sema/tests/transform_independence.rs` does not
hold this licence. It disables only the rows whose tier is `PassTier::Optimise`
(`optional_transforms()`), and `factory_inline` is `Lower`. The refusals are
enforced by the gate itself, in `hir_passes/dispatch/factory_inline/shape.rs`.

## The gate

A site is spliced only when it is a `let x = f(args);` whose callee `f`
is named statically: a function, a class method resolved on the receiver's static
type (Axle has no virtual table), or a static method. A call through a trait names
no single body and is never spliced. The callee has one of two bodies.

| Shape | Body | Becomes, in the caller's block |
|---|---|---|
| Returned | `let k = <value>;` ... `return new T(args);` | the bindings under fresh locals, then `let x = new T(args)` |
| Built | `let out = new T(args);` calls on `out` ... `return out;` | `let x = new T(args)`, then the calls on `x` |

Premises of both, each refusal filed against the function with its blocker:

| Premise | Why |
|---|---|
| The allocation is returned as `HeapOwned<T>`, never a borrow | The caller must become the owner. A borrow would invent an ownership edge. |
| No parameter is `own` | An `own` parameter's move would land in the caller's scope. |
| The allocation's arguments are relocatable (`HirExpr::is_relocatable_operand`) and read no local the body does not declare ahead of it | The statements move in order, so a name, a field read down a chain of names, arithmetic, a plain integer width change (`9 as i64`) and `string.byteLength` read what they read before. A call, an index, an allocation or a checked narrowing does not move. |
| The function may be spliced (`HirFunction::may_be_spliced_into_call_site`) | It is rewritable (`is_rewritable_body`: not `native`, not a machine, not a `carried_body` stdlib generic, not unreached) and not kept out of line (`@inline(never)`, `@heat(cold)`, a `branch_outline` split). |
| An instance method belongs to a class and has `self` as its first parameter | A value type's receiver is passed by address, which `SelfExpr` does not map. |

Premises of the Returned shape:

| Premise | Why |
|---|---|
| Each binding ahead of the return is a scalar (`is_value_primitive`) | A binding that holds storage would be an owned local the caller did not write. A scalar owes no release. |
| Its value is relocatable, or a call to a body that cannot raise, is not a machine and has no `own` parameter, over relocatable arguments | The call runs once, in the caller, where the factory stood. A raising call would put an exception edge in the caller's body. |

Premises of the Built shape:

| Premise | Why |
|---|---|
| The body is `let out = <alloc>;`, expression statements that are calls, `return out;` and nothing else | No branch, loop, `try`, `throw` or early `return`: each would move the object's cleanup. |
| Each call resolves to a body that cannot raise and is not a machine | Same reason. |
| `out` appears only as a whole argument, and at a position `OwnershipFacts::lends_arg` answers for | The callee keeps nothing of it. A receiver counts like any other argument. |
| Every other argument is relocatable and reads no local | The body declares no other local. |

Two more conditions apply to the call site. It must supply at least the callee's
arity, and each argument must be passed one of two ways (`Factory::passing`):

| Argument | Passed | Why it is safe |
|---|---|---|
| Duplicable (`HirExpr::is_duplicable_operand`: a pure arithmetic tree, or a repeatable operand, which adds plain integer width changes) | copied into every position the body reads it, dropped where it reads none | evaluating it again or not at all is invisible |
| Relocatable (`HirExpr::is_relocatable_operand`: a name, a field down a chain of names, arithmetic) and holding a scalar or a class reference (`HirType::is_class_reference`) | evaluated once, ahead of the body, into a fresh caller local `arg$N` the body reads | it is what the call does with an argument; the read changes no order, and the name owes no release, since the object's owner keeps it |

Any other argument refuses the site: a call, an index, or a field read that
yields neither a scalar nor a class reference (a struct value, a string).
A receiver read through a field chain, `self.factory.at(x, y, z)`, is the shape the
second row exists for: the body reads `self` twice, and a copy would read the chain
twice.

A call in any other position (an argument of another call, a receiver, a discarded
statement, an initialiser that is not a `let`) is not spliced: the object needs a
temporary to land in, and the evaluation order of the statement's other operands
would have to be proved.

A site that is not a `let` directly in a block, such as a
`for` initialiser, is not reached.

**A factory's own body is never rewritten** (`run` skips every function in the
factory table), and a binding's call is not revisited after a splice. So the walk
ends whatever the call graph holds.

The shape test is silent: a function that is not remotely a factory is not a
refused opportunity.

Past it, each refusal is filed against the function with its
blocker.

A body that computes floats is also held to its caller's `@float` mode:
[an opened body keeps its float mode](structural.md#an-opened-body-keeps-its-float-mode).

## Locals

A Returned body's bindings get fresh `LocalId`s in the caller, minted by
`LocalMinter::for_function`, which seeds past every id the function ever handed
out. `locals` has holes (a `for-of` induction carries an id with no `HirLocal`), so
`max + 1` would alias a live induction. The splice renames each declaration and
each read through `LocalRename`; an argument substituted for a parameter is the
caller's and is never renamed. A Built body declares no local of its own: the
caller's binding takes the place of `out`.

## No call graph, and why

The pass keeps no call graph. A factory's allocation holds no call, and the splice
does not revisit what it inserts, so it cannot reach a cycle.

A call-graph planner with cycle refusal and a growth budget would have no
refusal to make here.

The tree's direct-call graph
(`hir_analyses/shared/call_graph.rs`) serves `inline_decision`'s `alwaysinline`
decision and is not consulted by this pass.

## The mechanism it shares

The splice clones the body, maps its leaves onto the call site, refuses to
descend into a grafted argument, and re-stamps every id. It is `splice_expr` and
`splice_stmts`, with the map `PositionalArgs`, in
`crates/0-base/axle_hir/src/build/splice.rs`. The map reads `Param(i)` from the
call's `args[i]`, `self` from the receiver's position when the callee has one,
and renames the body's own locals.

`inline_trivial` splices through
`splice_expr`, and `ctor_inline` through `splice_stmts`.

The module lives in `axle_hir` rather than `axle_sema_kernel` because it names
`HirExpr`. Rule R-09 forbids the kernel from naming Axle domain types, and the
`check_l0_purity.sh` gate enforces that.

## Guards

The unit tests of `dispatch/factory_inline/tests.rs`, and the samples
`tests/samples/compile_pass/optimize/factory_inline_*.axle`, among them
`factory_inline_promotes_the_returned_object.axle`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A call outside a `let` directly in a block | Not spliced: the object needs a temporary and an order proof | `Splicer::visit_block` in `factory_inline/site.rs` |
| A factory calling a factory | The outer body is never opened into | the factory-table skip in `factory_inline::run` |
| A callee reached through a trait | Not spliced: it names no single body | `Splicer::callee_of` |

## See also

- [`escape-promote.md`](escape-promote.md): what the spliced allocation feeds
- [`overview.md`](overview.md): the pre/post split and the row order
- [`../../memory/tiers/overview.md`](../../memory/tiers/overview.md): the tiers a promoted allocation moves between
