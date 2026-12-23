# Machine clone — a plain function a `spawn` can run without a stack

**What.** The second body the compiler writes for a plain function that is spawned and waits, and the timer that replaces a spawned `sleep`.

**Why.** A plain function waits by parking the stack it runs on. Spawned a hundred thousand times, that is a hundred thousand stacks. The same body, cut at its waits, needs only a frame.

**How.** Two rows of the pre-check table, both before any check. `native_launch` turns a spawned native into its suspend form. `machine_clone` copies each candidate into an `async fn` and points the launch at the copy.

## A second body for a spawned plain function

A plain function a `spawn` runs, whose frame form is `Machine`, gets a second
body: an `async fn` the compiler writes, named `f$machine`
(`naming::machine_clone_name`). The pass is
`hir_passes::machine_clone`, and it opens the pre-check table, ahead of every
check and every other transform but `native_launch`, only when code is emitted.

```
 natural body f                     clone f$machine (is_async)
 ┌──────────────────────┐           ┌──────────────────────────────┐
 │ sleep(ms);           │  ──cut──► │ await Async::sleep(ms);      │
 │ let a = g(x);        │           │ let a = await g$machine(x);  │
 │ return a + 1;        │           │ return a + 1;                │
 └──────────────────────┘           └──────────────────────────────┘
 called on a stack                  run by `spawn f(...)`
```

1. **Plan.** The roots are the functions a pooled `spawn` names by id. A root
   pulls in every free function its clone would await. A candidate whose
   awaited callee has no clone is struck, until none is struck (a greatest
   fixpoint).
2. **Cut.** The natural body is copied with fresh node ids. Each call that
   `call_wait` reads as awaitable becomes an `await`: of the callee's clone,
   typed `Future<T>`, or of the parking native's twin. A spawn's own call is
   left as it is.
3. **Retarget.** Each pooled `spawn` of a cloned function names the clone.
   The launch keeps its node and its runtime.

The clone is an ordinary `async fn` from then on: drop insertion, the async
checks and `async_lowering` treat it as they treat one written in the source.
The natural body is untouched, and a direct call keeps it. A `spawn` of the
clone is lowered as a `spawn` of any `async fn` is, on the backing
[`spawn-backing.md`](spawn-backing.md) picks.

What the plan declines keeps its stack, which costs memory and never
correctness:

| Declined | Why |
|---|---|
| a method, a native, `main`, an `async fn` | no slot for a second body, no body to copy, or already a machine |
| a body with an `async { }` block, an arena allocation or a function value that may carry an environment | an `async fn` rule a plain body never had to meet; the last is E0734's own reading (`closure_capture::refuses_as_async`) |
| every function, when a destructor may let another task run | the teardowns are inserted after this stage, so the frame form cannot see them yet |
| every function, when the suspension fact cannot be built | nothing to read the frame form from |

A diagnostic names a clone by its natural function
(`naming::natural_function_name`). A fault of the shared body found in both is
reported once.

## A spawned native is its suspend form

`spawn sleep(ms)` has no body to run. `hir_passes::native_launch` replaces the
launch by a call of the native's twin (`axle_common::abi::suspend_form`), which
returns the `Future` the source asked for: a timer row, with neither a stack nor
a machine. It runs before the clones are cut, only when code is emitted. A
native with no twin is E0710, asked of the same table.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A plain method | No clone: it has no slot for a second body, so its launch keeps a stack | `machine_clone::plan`, once a method can own a clone |
| A program where a destructor may let another task run | No function is cloned | The frame form read after the teardowns are inserted |

## See also

- [`spawn-backing.md`](spawn-backing.md) — the frame form read here, and the backing the clone ends on
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — what the clone becomes once cut
- [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md) — the pass that cuts it
- [`../stdlib/concurrent.md`](../stdlib/concurrent.md) — the natives that have a suspend form
- [`../sema/checks/unsupported-features.md`](../sema/checks/unsupported-features.md) — E0710, a native with none
