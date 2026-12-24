# Machine clone — a plain function a `spawn` can run without a stack

**What.** The second body the compiler writes for a plain function that is spawned and waits, and the timer that replaces a spawned `sleep`.

**Why.** A plain function waits by parking the stack it runs on. Spawned a hundred thousand times, that is a hundred thousand stacks. The same body, cut at its waits, needs only a frame.

**How.** Two rows of the pre-check table, both before any check. `native_launch` turns a spawned native into its suspend form. `machine_clone` copies each candidate into a machine and points the launch at the copy.

## A second body for a spawned plain function

A plain function or a class's method a `spawn` runs, whose frame form is
`Machine`, gets a second
body: a machine the compiler writes, named `f$machine`
(`naming::machine_clone_name`). The pass is
`hir_passes::machine_clone`, and it opens the pre-check table, ahead of every
check and every other transform but `native_launch`, only when code is emitted.

```
 natural body f                     clone f$machine           
 ┌──────────────────────┐           ┌──────────────────────────────┐
 │ sleep(ms);           │  ──cut──► │ await __timer(ms);           │
 │ let a = g(x);        │           │ let a = await g$machine(x);  │
 │ return a + 1;        │           │ return a + 1;                │
 └──────────────────────┘           └──────────────────────────────┘
 called on a stack                  run by `spawn f(...)`
```

1. **Plan.** The roots are the functions and methods a pooled `spawn` names. A
   root pulls in every body its clone would await. A candidate whose
   awaited callee has no clone is struck, until none is struck (a greatest
   fixpoint).
2. **Cut.** The natural body is copied with fresh node ids. Each call that
   `expression_wait` reads as awaitable becomes an `await`: of the callee's clone,
   typed `Future<T>`, or of the parking native's twin. A spawn's own call is
   left as it is.
3. **Retarget.** Each pooled `spawn` of a cloned function names the clone.
   The launch keeps its node and its runtime.

The clone carries `MachineForm::Unlowered`, which only this pass sets. Drop
insertion reads it to release by the frame, and `machine_lowering` cuts it.
The natural body is untouched, and a direct call keeps it. A `spawn` of the
clone runs on the backing [`spawn-backing.md`](spawn-backing.md) picks.

What the plan declines keeps its stack, which costs memory and never
correctness:

| Declined | Why |
|---|---|
| a native, `main` | no body to copy, or never spawned |
| a value type's method (`suspending::cut_refusal`) | its receiver is an address in the calling frame, gone at the first wait |
| a function whose result no handle carries, a nullable or a function value (`HirType::is_handle_portable`) | a machine's result travels in a handle slot |
| a body with an arena allocation, or a function value that may carry an environment | the arena resets at every exit and a suspension is one; the environment would have to live in the frame (`closure_capture::holds_an_environment`) |
| a body that may release an object whose destructor lets another task run | the teardowns are inserted after this stage, so the frame form cannot see them yet |
| every function, when the suspension fact cannot be built | nothing to read the frame form from |

The destructor row is read off types (`machine_clone::waiting_teardowns`). A
function that names a type may release a value of it, and with it what the value
holds: fields, payloads, subclasses, the declarers of a trait. The reach starts
at each destructor that waits and climbs to the types and functions naming its
class, then to their callers. A program with no such destructor builds nothing.

A method's clone takes no slot in its class. It keeps the method's kind, so its
body still reads `self`, and a call reaches it by function id with the receiver
as its first argument.

A diagnostic names a clone by its natural function
(`naming::natural_function_name`). A fault of the shared body found in both is
reported once.

## What the journal says

Each function the plan judged files one line under the subject `machine clone`
(`machine_clone/journal.rs`). `CloneRefusal` is the list of reasons:

| Reason | The line reads |
|---|---|
| `KeepsAStack` | the frame form's own reason, in the same words |
| `CannotBeAwaited` | the kind of call no `await` can stand in for |
| `NoBodyToCopy` | it has no body of its own to copy |
| `ReleaseMayWait` | it may release an object whose destructor waits |
| `HoldsScopedStorage` | it holds an arena or a closure's environment |
| `AwaitsAFunctionWithoutOne` | it calls a function that keeps its stack, by name |

Guard: `machine_clone/journal_tests.rs`, one program per reason.

## A spawned native is its suspend form

`spawn sleep(ms)` has no body to run. `hir_passes::native_launch` replaces the
launch by a call of the native's twin (`axle_common::abi::suspend_form`), which
returns the `Future` the source asked for: a timer row, with neither a stack nor
a machine. It runs before the clones are cut, only when code is emitted. A
native with no twin is E0710, asked of the same table.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A value type's method | No clone: its launch keeps a stack | `suspending::cut_refusal`, once the receiver travels by value in the frame |
| A body that names a class whose destructor waits, and never releases one | No clone: the type is all the plan sees | The frame form read after the teardowns are inserted |

## See also

- [`spawn-backing.md`](spawn-backing.md) — the frame form read here, and the backing the clone ends on
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — what the clone becomes once cut
- [`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md) — the pass that cuts it
- [`../stdlib/concurrent.md`](../stdlib/concurrent.md) — the natives that have a suspend form
- [`../sema/checks/unsupported-features.md`](../sema/checks/unsupported-features.md) — E0710, a native with none
