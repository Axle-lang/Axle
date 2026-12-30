# `for … of` iterables and `double_await` — E0510 + E0517 / E0518

**What.** Two checks: what `for … of` may iterate (E0517 / E0518), and that a
`Future` handle is consumed at most once (E0510).

**Why.** Both reject at sema, with the span of the offending expression, a program
codegen would otherwise fail on with a spanless error.

**How to read it.** Iterables first (`range_check`, the range end, class
protocols), then `double_await`. Both are rows of `pipeline/checks_schedule.rs`.

| Question | Section |
|---|---|
| What can `for … of` walk? | [`range_check`](#range_checkrs--e0517--e0518-for-of--for-in-iterable) |
| How is a class iterated? | [class protocols](#how-does-for--of-iterate-a-class) |
| When is a second `await` refused? | [`double_await`](#double_await--e0510) |

## `range_check.rs` — E0517 / E0518 for-of / for-in iterable

The check is `crates/2-sema/axle_sema_passes/src/hir_checks/types/range_check.rs`.
`check_for_of_iterable` enforces two facts about a `for x of <expr>` /
`for x in <expr>` iterable, both with the iterable's own span:

- **E0517** — the iterable is none of a `Range<T>`, an array, or an iteration-protocol class.
  - A `Range`: `a..b` / `a..=b` lowers to a struct value through `axle_codegen_lowering::expr::range_value::range_binary`, so it passes.
  - An array: `hir_builder::stmt::loops::for_of_array` desugars `for (v of arr)` into `for ($for_index of 0..arr.length) { let v = arr[$for_index]; … }`, so the checker sees a `Range`.
  - A protocol class: it is written as a `while` (below), so the checker never sees a `for-of`.
  - A range held in a binding, a field or a call result: `hir_builder::stmt::loops::for_of_range_value` writes it as the counted loop over its bounds, so the checker sees a header `Range`.
- **E0518** — the iterable *is* a `Range<T>` but the element `T` is not an
  integer (e.g. a floating-point range `0.0..2.0`). The induction steps by
  1 and is carried in an integer register, so a non-integer range element
  has no valid lowering. Rejecting here turns what would be a codegen
  `into_int_value` panic into a pointed diagnostic.

```axle
for (i of 0..10) { ... }         // OK: iterable is Range<i32>
for (v of arr) { ... }           // OK: desugared to the counted loop above
for (x of list) { ... }          // OK when `list` declares a protocol (ArrayList does)
for (x of obj) { ... }           // E0517: none of a Range<T>, an array, a protocol
for (f of 0.0..2.0) { ... }      // E0518: Range element is not an integer
```

What reaches codegen as a `for-of` is a range — either written as one, or
desugared into one from an array — and an iteration protocol reaches it as a
`while`. Rejecting the rest at sema time gives the user a pointed diagnostic
with the iterable's span instead of a spanless `CodegenError::Unsupported`.

### The end of a written range is read once

The pre-check transform `hir_passes::loops::for_of_range_end` decides it, on the
row after `param_passing` and ahead of every check. When `end_is_fixed_during`
cannot prove the body leaves the end unchanged:

1. `hi` moves into an immutable `$for_range_end` local, declared ahead of the loop
   in a `Block` with it;
2. the range reads that local.

A shape that stays in place is the shape the bounds proofs and trip-count analyses
read.

**Why a pass and not a builder step.** One fact belongs to the whole function:
which bindings hand out their address
(`axle_sema_facts::place::addr_taken`, the aliasing floor LICM and CSE read). An
`&n` taken before the loop, or later inside an enclosing loop, lets a store
through a pointer or a call rewrite `n` with no write to its name.
`param_passing` runs first because the `&place` arguments it lends are part of
that set.

The contract of `end_is_fixed_during`: every end first requires that the body writes none of the names it reads (`HirExpr::binding_reads` against `HirBlock::binding_writes`). Past that:

| End shape | Stays in place when the body |
|---|---|
| a function of bindings (`HirExpr::is_function_of_bindings`): literal, constant, name, arithmetic, the length of an array held in a name | writes none of the names it reads; when the function hands out the address of one of them (`AddressTaken::is_read_by`), also stores through no pointer and runs no code it does not show (`MemoryEffects::may_rewrite_an_addressed_binding`) |
| a field read, or the length of an array held in a field (`HirExpr::is_relocatable_operand`) | also stores into no field, stores through no pointer, takes no address and runs no code it does not show — no call, constructor, release, task-runtime entry or base constructor, as `NodeEffect` and `HirStmtKind::side_effect` classify them (`MemoryEffects::may_rewrite_a_field`) |
| the same, reading an element (`HirExpr::reads_an_element`) | also stores into no element (`MemoryEffects::may_rewrite_an_element`) |
| any other shape (a call, a method result, a read through a pointer) | never: it is bound |

A store into an array element cannot change a field or a scalar binding, so an end over a body that fills an array stays in place; a store through a pointer can land on a field, an element or an addressed binding, so it refuses all three.

The loop an array `for-of` desugars into keeps its end `arr.length`: `for_of_array` stamps its index `LocalRole::ArrayWalkIndex`, and the pass leaves such a loop alone. Its element read follows the name `arr`, and the bound it was proven against must follow it too.

The start follows the end. When the end is bound, the start is bound first unless it is an integer literal, because evaluating the end may change what the start reads (a call that writes a global, a store through a pointer) and the two keep their written order.

**A bound end withdraws the elisions lowering drew from it.** Lowering stamps `xs[i]` under `for (i of 0..xs.length)` `Elided` (`SymbolicLengthGuard`), on the premise that the header reads `xs.length` again on every turn. An end `xs.length` is bound precisely when the body may change what `xs` names, and from then on `i` counts to the length of an `xs` the access may no longer read.

| `end_is_fixed_during(xs.length, body)` | The end | An `xs[i]` read or store in the body |
|---|---|---|
| `true` — the body leaves `xs` alone | stays in place | keeps the lowering proof |
| `false` — the body may rebind `xs`, by name or through its address | bound once | the proof is withdrawn: the access is `Checked` again |

One verdict decides both, so no second judge of "may the body change `xs`" exists. The withdrawal (`LengthPremise` in the pass) covers an access by its shape — index the induction, receiver the binding the end measures — and goes through `HirIndexExpr::withdraw_symbolic_length_proof` / `HirLValue::withdraw_index_symbolic_length_proof`, which put back only a `Lowering` / `SymbolicLengthGuard` stamp. It runs ahead of every analysis, so `relational`, `bounds_dom` and `loop_bounds_hoist` judge the access afresh against the bound end. An `xs[i]` proven by an inner `if (i < xs.length)` loses its elision too: a spurious withdrawal costs a guard, a missed one reads out of bounds.

The array walk needs none of this: its end is never bound, and its element read sits first in the body, right after the header has read `arr.length` from the `arr` that read indexes.

## How does `for … of` iterate a class?

A `for-of` over a class is lowered by two files under
`crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/loops/`:

- `for_of_protocol.rs` decides which protocol the type speaks;
- `for_of_iteration.rs` writes the loop;
- `synthetic.rs` declares the locals both this and the array desugar write.

**Recognition reads the methods the class declares, and their shapes**, through the method tables registered before any body is lowered.

- A loop written above the class it iterates still works.
- A same-named method of another shape (`next(self, k : i32)`), a `static` one, or one private to its class is not a protocol method.
- A method a class has only through a trait default body is not in its table, so it is not recognised.
- A trait-typed receiver, a `T | null`, and a weak handle are refused before recognition.
- A class declaring both protocols is an `Iterator`.

```text
Iterator   hasNext() : bool, next() : T
           while (it.hasNext()) { let x = it.next(); … }

Iterable   nextSlot(start : i64) : i64, elementAt(slot : i64) : T
           var $for_cursor : i64 = 0;
           while (true) {
               let $for_slot : i64 = it.nextSlot($for_cursor);
               if ($for_slot < 0) { break; }
               $for_cursor = $for_slot + 1;
               let x = it.elementAt($for_slot);
               …
           }
```

**The loop is written as AST and lowered through the door a written loop takes.**

- Element type, overload resolution, throws, narrowing and scoping are the hand-written loop's, so no rule here can disagree with it.
- Nothing new reaches codegen.
- A name list (`for ([a, b] of it)`) becomes the `let (a, b) = …` destructuring declaration.
- Only the iterable is HIR: it was lowered once to learn its type.

**Evaluating the iterable.**

- A path to a binding (`it`, `self.items`) is read where it is written, at each use. Binding it would move it out of the author's variable and `drop_insertion` would free it at the end of the loop.
- Anything else (a call, a `new`) is evaluated once into a `$for_iterator` binding, an ordinary owned local released on every exit from the loop.
- The array form asks the HIR-side question (`HirExpr::is_pure_leaf`); this form asks the AST-side one (`Expression::is_place_path`), because it re-lowers source and a field path is as re-readable there as a local.

**Why the names start with `$`.** The loop is AST and reaches its locals through an identifier lookup, which refuses a `__` name in user code. `$` cannot be spelled in source, `naming::SYNTHETIC_LOCAL_PREFIX` names it, and `naming::is_internal` recognises it. Both desugars use it.

**Why the cursor is in `rebound_names`.** The loop assigns its cursor, an assignment the function's pre-scan of the source never saw. The pre-scan (`rebound::rebound_names`) lists the cursor for every `for-of`; left out, the cursor's initial `0` would be recorded as the value it always holds.

**Why the slot loop re-searches every iteration.** The search runs before the read, in the same iteration, so a slot is validated against the collection as it stands at the read. Advancing ahead of the body would leave the next read pointing at whatever the body did in between. The price is one search call per element.

**Why a slot and not an iterator object.**

- An iterator object is one allocation per loop and one more class to keep in step with the collection's storage.
- The two integer-addressed methods put the cursor in the loop instead: the walk is a counter and two calls on the collection, with nothing allocated.

**`@vectorize`.** The loop is a `while` over method calls, which no vector directive applies to. A hint on it is refused (E0292, `vectorize_on_iteration_protocol`) rather than dropped.

The array desugar is gated on the type *saying* array
([`HirType::peel_array`]), which is narrower than "indexable" and
deliberately so: a local declared `T[]` and initialised from
`new T[n]` types as `T*`, the same type a single heap `T` has, so
accepting it would also accept `for (x of obj)` over one object. While
the type cannot tell the two apart, the `malloc` form keeps its E0517.

## `double_await` — E0510

Linear-use analysis on `Future<T>` handles: a handle is a one-shot
consumable and may be consumed **once**.

Two forms consume a handle. Both drain it through the same runtime door
(`axle_await`):

| Form | HIR node | Effect |
|---|---|---|
| `await f` | `HirExprKind::Await` (`hir_builder/expr/dispatch/concurrency.rs`) | Drains the handle |
| `await f.timeout(ms)` | `HirExprKind::AwaitTimeout` | Drains on the settle path; gives up the handle (`axle_coro_cancel`) when the deadline expires: the task runs on with nobody waiting |

The other handle verbs **peek** and consume nothing:

- `t.isAlive()` mints `HirExprKind::HandleIsAlive`, answered from the task table.
- The machine-lowering re-entry guard mints `HirExprKind::HandleIsDone`, also a peek.

`calls/intrinsics/task_methods.rs` mints the `isAlive()` peek and rejects
`join` on a future (E0719).

A second consumption, by either form, on the same binding reads the slot the
runtime already drained (undefined behaviour), so the check rejects it
statically.

```axle
fn fetch() : i32 {
    sleep(1);
    return 1;
}

fn main() : i32 {
    let f : Future<i32> = spawn fetch();
    let a = await f;                 // OK: first consumption
    let b = await f;                 // E0510: handle already consumed
    return a + b;
}
```

A *different* error, E0719, is the wrong consumption **verb**: `await` on
a `Thread` handle (which is consumed by blocking `.join()`) and `.join()`
on a `Future<T>` (which has no such verb) are both E0719 — caught on the
verb itself, before this check.

A third consuming form drains many handles at once: `Future::all(fs)` /
`await Future::all(fs)` (`HirExprKind::JoinCreate`) drains every element of `fs` when
it mints the join — each element of an array literal, or every element of an
array binding.

### What the walk names

`hir_checks/concurrency/double_await.rs` runs the shared walk
`hir_analyses/shared/handle_flow/` over every user function. The mechanism is
shared because three readers ask it a question: this check (E0510), `launch_check`
(E0769, through `handles_unread_at_exit`) and drop-insertion (the cancel of an
abandoned handle). Its four parts: `handles` (which bindings are tracked),
`flow` (the per-path state), `walk` (the `HirVisit` walker) and `summary` (what
a callee drains).

- **Bindings.** Every `Local` / `Param` typed `Future<T>`, or an array of
  them. A copy (`let g = f;`, `g = f;`) names the same handle as its source:
  the flow records `g` as a copy of `f`'s owner, so `await f; await g;` is
  E0510. Writing a binding a fresh value hands its old handle to the bindings
  that copied it.
- **Elements.** `fs[c]` at a constant index is its own slot; `await Future::all(fs)`
  drains the whole array, after which any element — constant index or not —
  is drained; `fs[i]` at a run-time index is refused only once the whole
  array is. Writing `fs[c] = …` refills that slot.
- **Calls.** `summary::param_consumption` reads, for every function but a
  machine, which parameters its own body drains on **every normal return**
  (a parameter the body rebinds is never claimed). A call to such a free
  function drains the handle passed in that position — outside any `try`
  only, since a callee raising inside one may be caught before it drained it.
  One level deep: a function that only passes its parameter on is not
  summarised, and the cost is a missed report, never a false one. A
  machine is not summarised: its body drains the parameter when the machine is
  driven, a point the caller's walk does not place.

A handle reached through a field, a call result or a collection is named by
no binding; consuming it twice is left to the runtime, which raises
`IllegalStateException` at the second (`axle_await` and `axle_coro_await`,
`concurrency/carrier/drive.rs`).


### Flow sensitivity

The verdict is **must**: the state at a point holds the slots drained on
**every** path reaching it, and E0510 fires only on a slot already in it.
Each arm of an `if` / `match` / ternary — and the right side of `&&` / `||` /
`??`, which runs on one path only — starts from the state before it, and the
join keeps what every arm drained, so `if c { await x } else { await x }` is
clean. A consumption reached on some paths only (`if c { await x; } await
x;`) is not refused: the paths may be correlated (`if c … if !c …`), which
the walk cannot see, and the runtime raises at the second.

A path that leaves — `return`, `throw`, `break`, `continue` — contributes
nothing to the join after its branch (`None` in `flow` is the unreached
point, the identity of the join): after `if c { return; } else { await x; }`
every continuing path drained `x`. A `break`'s state joins the loop's exit, a
`continue`'s the back edge; a `catch` starts from the state before its `try`.

A loop walks its body twice, the second time from the state its back edge
carries (the fall-through end joined with every `continue`), so a handle
drained on one iteration and consumed again on the next fires E0510 — in the
body, the condition, or a `for`'s `update`, all of which run every
iteration; a `for`'s `init` runs once, before. A body that always `break`s
has no back edge and no second iteration. The state after the loop joins the
paths leaving it: the condition failing (on entry, too — a `while` may run
zero times), and every `break`. The statement / expression matches are
enumerated with no wildcard, so a new loop or branch form cannot reach the
walker as straight-line code.

What the second pass must not do is read a **re-declaration** as a repeat:
the handle `let t : Future<i32> = spawn work(i)` names on the second
iteration is a new one, so a `VariableDecl` (and each `for … of` element
binding) clears its slot. A first declaration clears nothing, so the rule
cannot mask a genuine second `await` on a handle declared outside the body.

Samples: [`tests/samples/compile_pass/concurrency/loop_body_declares_fresh_future.axle`](/tests/samples/compile_pass/concurrency/loop_body_declares_fresh_future.axle)
is the shape the rule admits, and
[`tests/samples/compile_fail/concurrency/loop_awaits_handle_declared_outside.axle`](/tests/samples/compile_fail/concurrency/loop_awaits_handle_declared_outside.axle)
is the one it still refuses.
[`tests/samples/compile_pass/concurrency/await_once_per_handle_in_loops.axle`](/tests/samples/compile_pass/concurrency/await_once_per_handle_in_loops.axle)
holds the `break` and the `for … of` element. The copy, the draining call,
the element and the join are refused by
`tests/samples/compile_fail/concurrency/double_await_through_a_copy.axle`,
`tests/samples/compile_fail/concurrency/double_await_after_a_draining_call.axle`,
`tests/samples/compile_fail/concurrency/double_await_of_an_array_element.axle`
and `tests/samples/compile_fail/concurrency/future_all_twice.axle`.

## See also

- [`../typing/traits-and-generics/traits.md`](../typing/traits-and-generics/traits.md) — how a `: Iterator<i32>` clause binds the trait's parameter
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0510 detailed
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) — how codegen lowers `await`
- [`../transforms/machine-lowering.md`](../transforms/machine-lowering.md) — the
  transform that rewrites the bodies after this check

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A handle reached through a field, a call result or a collection | not named by any binding, so a second consumption is left to the runtime's `IllegalStateException` | `hir_analyses/shared/handle_flow/handles.rs`, tracking field and element places |
| A consumption reached on some paths only (`if c { await x; } await x;`) | not refused: the walk cannot see that the paths are correlated | `hir_analyses/shared/handle_flow/flow.rs` (a may-state beside the must-state) |
| A callee that only passes its parameter on | not summarised one level deeper; a missed report, never a false one | `hir_analyses/shared/handle_flow/summary.rs` (`param_consumption`) |
| A machine's parameter | not summarised: its body drains the handle when the machine is driven, a point the caller's walk does not place | `summary.rs`, reading the coroutine's drain point |
