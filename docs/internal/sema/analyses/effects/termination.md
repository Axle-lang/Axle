# Effects — termination

**What.** A whole-program analysis (a caller returns only if its callees do) that
stamps two facts per function on `HirProgram::termination`.

| Fact | Proves | Read by | If unproven |
|---|---|---|---|
| `will_return` | the function returns or traps | `stable_callees` (the hoist gate) | the loop keeps its per-iteration guard |
| `must_progress` | every loop makes forward progress | `functions/declare.rs`: `mustprogress` | no attribute |

| Step | File |
|---|---|
| driver and call-graph fixpoint | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/termination/compute.rs` |
| per-body hazard walk | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/termination/walker.rs` |
| counted-`for` proof | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/termination/counted_for.rs` |
| ctor / dtor edges | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/termination/walker.rs` |

**Why.** LLVM deletes a loop it can prove is finite and side-effect-free, and it deletes a call it can prove returns. A false proof therefore removes real work. `must_progress` requires a strict bounded counted loop, and `will_return` is a least fixpoint, so a cycle never joins.

**How to read it.** `will_return` is the callee gate of [`stable-callees.md`](stable-callees.md) and never becomes LLVM's `willreturn`. Codegen attaches `mustprogress` from `must_progress`.

Index: [`../effects.md`](../effects.md). Sibling pages: [stable callees](stable-callees.md), [purity](purity.md), [may-throw](may-throw.md).

## `hir_analyses/effects/termination/`

The pass stamps two facts on each `TerminationInfo`:

- `will_return` — the function is proven to **terminate**: no loop
  (`while` / `do-while` / `for` / `for-of`) **and** every call it issues
  reaches a callee already proven to return.
- `must_progress` — every loop makes **forward progress**, which is
  sound even when `will_return` is false. It is set when no call appears
  inside a loop, every call reaches a proven-returning callee, and every
  loop in the body is a *proven-bounded counted `for`*. Strictness matters:
  `i <= n` with `n` at the type maximum would wrap past it and spin forever,
  so it is rejected — the same wrapping-integer hazard the value-range
  analyses guard against.

### The counted `for`

The shape is not recognised here. `counted_for.rs` asks the one counted-loop
recogniser every consumer reads, `axle_sema_facts::loops::counted`, through
`of_for_either_way`: an induction stepped toward its limit under a strict `<` or
`>`, either spelling, either direction, written by nothing but its own step, its
address never taken. The proof adds what a `mustprogress` claim needs on top:

| Rigour on top of the shape | Refuses |
|---|---|
| the induction is declared by the header (`for (let i = …; …)`) | a reused enclosing binding |
| the step is exactly one | `i += 2`, which can jump past the type's maximum |
| the header compares in the induction's own type | an `i8` counter tested against `1000` in `i64`, which wraps before it gets there |
| the limit is a literal, or a binding neither rebound in the body nor address-taken | a limit that moves with the count |

A falling count comes back as a `CountedFor` naming its direction, never as a
bare `CountedShape`, so the hoist, `short_trip` and the idioms, which reason
about a rising induction, cannot be handed one.

The loop classifier is an **exhaustive** `match` over `HirStmtKind`
(CONV-003 / CONV-028): a new statement variant breaks the build rather
than defaulting to "not a loop", which would leave `must_progress` true
and let LLVM delete a genuinely infinite loop.

### The callee gate

`will_return` is a *least* fixpoint over the direct-call graph: a
function enters the proven set only once all its callees are in it. A
purely local proof ("no loop, no *self*-call") is unsound in two shapes,
both of which the fixpoint closes:

- **mutual recursion** — `a() → b() → a()` is loop-free and self-call-free
  in each body, so a local proof stamps both; LLVM then deletes the
  recursion outright.
- **an acyclic call to a non-returning callee** — `a()` calls a `spin()`
  that loops forever. `a` is loop-free, so a local proof stamps it; the
  always-inliner then pulls `spin`'s loop into `a`, where the surviving
  `willreturn` deletes it and falls through to `unreachable`.

A target is classified by whether a **body** is reachable for it, not only by
whether it resolves.

| Target | Verdict |
|---|---|
| a user function | proven only when the fixpoint proves it |
| a body-less leaf (`extern "C"`, `Builtin` / `VectorBuiltin`) | assumed to return: a leaf the compiler ships and controls; denying it would forfeit the proof almost everywhere and close no reachable hazard |
| unknown (function pointer, cross-module import, class with no registered constructor, trait slot with rows not whole) | denies both proofs |

A call through a trait-typed receiver is the exception that is closed: codegen's
dispatch `switch` is keyed on exactly the rows `TraitRows` holds (class rows and
coercion boxes), so the walk records one edge per declarer and the call
returns when each of them does. The pass reads `TraitRows::of` itself because
`trait_dispatch_rows` is published later in the schedule.

Two families of call edge are inserted by sema/codegen rather than written as a
`Call` node, and both are gated:

- a **constructor edge** — `new Foo()` lowers to an allocation expression and
  `super(...)` to a statement, both running a real ctor body. The allocation's
  `Foo::__ctor` is resolved through the shared `axle_sema_facts::call`
  resolution and the base ctor is read off the `base_ctor` the statement
  carries; both are fed to the fixpoint like any callee, so a program that only
  *allocates* keeps its proof instead of forfeiting it to a phantom opaque
  edge;
- a **destructor edge** — a release that may run a `drop()` is a call to a
  user-authored body:

  | Release | Bodies it may run |
  |---|---|
  | `StackDtor`, `DropOwnedObject` | the class's |
  | `DropTraitObject` | each declarer's |
  | `FreeArray`, `ReclaimSlot` | what one slot is owed: a class's, each declarer's of a trait, the last drop of a handle |
  | `DropEnumPayload` | those of every payload, whichever variant the value holds |
  | `RefcountDec` | the class's: whether the reference is the last is decided at run time |
  | `DropClosureEnv` | the last drop of each captured handle |
  | `CancelFutureHandle` | the result's, when the task had already settled |

  One door answers, `axle_sema_facts::call::released::ReleasedBodies`, and the call
  graph and the reading of a wait ask it too. The class is the object's own for a
  `StackDtor`, the type of its owner for the others
  ([`synthesised-destructors.md`](../../../memory/runtime/synthesised-destructors.md#an-owner-typed-by-a-base)).
  A class with no destructor adds no edge.

**The door is exhaustive over `HirStmtKind`**: a new teardown statement breaks the
build until the bodies it may run are named.

### What codegen attaches

Stored on `HirProgram::termination: HashMap<FunctionId, TerminationInfo>`.

- `mustprogress` goes on a function that may write memory, from `must_progress`; a
  bounded looping function that never returns still earns it.
- A function that writes nothing never gets it: LLVM would read the pair as
  `willreturn`.
- `will_return` never becomes LLVM's `willreturn`: a proven path may end in a
  trap, which `willreturn` makes undefined
  ([`attrs-fn.md`](../../../codegen/optimization/attrs-fn.md)).

LLVM uses `mustprogress` to delete a provably side-effect-free bounded
loop's redundant back-edge and to hoist loop-invariant work; a false
`mustprogress` on a genuinely infinite side-effect-free loop would let it
delete the loop entirely, which is why the counted proof is strict.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Teardown `__dtor` edges in `termination` | The router is not compiler-exhaustive: a new teardown statement emitting a `__dtor` breaks no build and its edge escapes the gate | An exhaustive match in `record_stmt_call_edges` (`termination/walker.rs`) |

## See also

- [`stable-callees.md`](stable-callees.md): the callee gate that reads `will_return`.
- [`purity.md`](purity.md): the other half of the attribute set on the same function.
- [`may-throw.md`](may-throw.md): the exception verdict the gate also reads.
- [`../effects.md`](../effects.md): the index of the effects pages.
