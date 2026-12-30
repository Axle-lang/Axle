# Launch checks — what a launch may hand across

**What.** `launch_check`, the rules every `spawn`, `Thread::run` and `await` answers
to: what may ride the handle, and what the handle may outlive.

**Why.** A task runs on another carrier and may outlive the function that launched
it. A value with no transport, or a borrow the launching frame releases, is a
crash far from the launch.

**How.** The check reads facts other passes stamped. It judges any body: no rule
here asks whether the function waits, or where.

```text
 spawn f(a, b)
   │
   ├── f's result rides the i64 slot? ─────────── no ──► E0729
   ├── a or b holds a Future<T>, at any depth? ── yes ─► E0729
   └── the task borrows a local this frame keeps?
          ├── its handle leaves the frame ─────────────► E0769
          └── some path out never reads the handle ────► E0769
```

| Sub-module | Judges |
|---|---|
| `handle_transport` | E0729: the result type (`HirType::is_handle_portable`), and a `Future<T>` inside a launch operand |
| `lent_launch` | E0769: a handle that outlives a value its task borrows |
| `frame_form_journal` | nothing: it files each waiting function's frame form in the decision journal |
| `kept_stack` | nothing: the one wording of why a function keeps a stack, shared with `machine_clone` |

The code is `crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/launch_check.rs` and
the folder beside it; `launch_check::check` is the entry point.

Guard: the unit tests of `launch_check/tests.rs` and `launch_check/lent_launch.rs`.

The full statement of both codes, with their samples, is in
[`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md).

## Why it runs after drop insertion

E0769 asks whether the frame keeps and releases the value its task borrows. The
releases are statements `drop_insertion` writes, so the check runs after it.

## Whose argument it is

The handover stamp says who releases an argument beside the target. The check also asks what the
target declared:

| The argument | Stamp | The task borrows it |
|---|---|---|
| taken over by the worker | `Transferred`, `CoOwned`, `Abandoned` | no |
| for a parameter the target declares `own` | `Lent`: the target releases it, not the worker | no: the frame gave it up |
| any other | `Lent` | yes |

## A graph that cannot be built

The frame forms come from `axle_sema_facts::call::suspending::derive`, a fixpoint
over the call graph. When the graph cannot be built the journal stays empty and
no code is raised: no verdict of this check rests on it, and the machine clone
keeps every stack without it.

## See also

- [`../../concurrency/spawn-backing.md`](../../concurrency/spawn-backing.md): the frame form the journal files.
- [`machine-lowering.md`](machine-lowering.md): the transform that runs after these checks.
- [`machine-frame-arguments.md`](machine-frame-arguments.md): who releases the arguments of a launch.
- [`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md): E0729 and E0769, with their samples.
