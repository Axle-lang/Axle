# Catch and finally lowering — dispatch, the caught object, every exit from a try

**What.** How a `try … catch … finally` site is lowered: the dispatch chain that matches a pending exception to a clause, the release of the caught object, and the `finally` bodies that run on every path out of the construct.

**Why.** A catch decides who owns the thrown object and which exits must free it or run user code. Those choices are a question of their own, apart from how a throw reaches the frame that catches it.

**How.** The dispatch chain compares the thrown class id against the subclass closure of each clause. The handler owns the caught object while its binding is live, and every exit that abandons the handler releases it. Abrupt exits run the `finally` bodies they leave, innermost first.

## Catch dispatch

`try { stmts } catch e : X { handler }` lowers to a value-slot, a
class-slot, and a chain of `i32` compares. The expected class id of
each catch clause is resolved statically via
`HirType::peel_class_id` (the same predicate `thrown_class` is
stamped from), and the subclass closure cached on `HirProgram`
turns the per-class base-class lookup into an O(1) HashMap hit. A
multi-catch clause (`catch e : X | Y`) carries several types in
`HirCatchClause::exception_types`; the dispatch simply **unions** the
subclass closure of every member into one id-set before the compare
chain:

```
try.body:
  <stmts>
  br label %try.exit

try.dispatch:                        ; reached via in-scope throw or post-call poll
  %cls = load i32, ptr %class_slot
  %eq0 = icmp eq i32 %cls, <expected_id_0>
  br i1 %eq0, label %catch.0, label %try.dispatch.next.0

try.dispatch.next.0:
  %eq1 = icmp eq i32 %cls, <expected_id_1>
  br i1 %eq1, label %catch.1, label %try.rethrow

catch.0:
  %e = load ptr, ptr %value_slot
  <handler 0>
  br label %try.exit

catch.1:
  %e = load ptr, ptr %value_slot
  <handler 1>
  br label %try.exit

try.rethrow:                         ; no catch matched
  ; reload value + class, propagate to outer try-scope or hand
  ; the failure out of the frame (record + tag, or __axle_throw).
```

**The tail is not always there.** `HirTryCatchStmt::rethrow` is a sema verdict
(`Rethrow::Never` when every class that can reach the `try` is covered by one of
its clauses). Codegen then allocates no `try.rethrow` block, tests only the
clauses before the last, and enters the last one unconditionally; a `try` with a
single clause reads no class at all. Absent a verdict the default is `Possible`
and the chain is the one above — the asymmetric mistake is `Never`, which would
run a clause on an object of another class.

Subclass dispatch is wired through the closure: each catch arm
compares against `HirProgram::catch_closure(expected)` — `expected` plus
every transitive subclass — so `catch e : Base` matches `Base` and every
exception whose base chain reaches it.

### Catch-binding ownership (freeing the caught object)

The thrown object is `libc::malloc`'d at the `throw` site, and who owns it is
decided by which lowering the throw took: the native path releases it at the
throw (see [`exceptions.md`](exceptions.md#throw)), and every other path hands the pointer to the runtime, where the
`catch` clause that binds it is its one owner. On a handler's **normal-completion**
edge (`dispatch.rs::emit_catch_handlers`) codegen emits
`axle_exception_free(e)` — without it every `throw` would leak its object,
caught or not. The free is gated on two facts, both read off the HIR
(CONV-001):

- `HirCatchClause::binding_owned` — stamped by `hir_builder`'s try/catch
  lowering via `axle_hir::query::value_escapes_block`: `true` only when the caught
  pointer does **not** escape the handler (it is read only to reach its own
  fields, never aliased into storage that outlives the catch, never captured
  by a closure/`spawn`). When it may escape, the object is deliberately
  **leaked** — a leak, never a dangling alias.
- the handler block is still **live** — the normal-completion free runs only
  while the body fell through.

Every exit that **abandons** the handler without passing the object on releases
it, not only the normal-completion edge. While the body is lowered, a
`binding_owned` handler pushes a `CaughtExceptionOwner` (its `value_slot` /
frame field) onto `ScopeStacks::caught_exception_owners`; the exits sweep that
stack, innermost first:

- the **clean-exit chain** (`return`, tail expression) — floor `0`;
- the **`break` / `continue`** unwind — floor is the enclosing `LoopContext`'s
  `caught_exception_depth`, so a transfer that stays *inside* the handler leaves
  the object alone;
- a **`throw` / raising call that leaves the handler** — a fresh
  `throw Other()`, or a call that raises from the handler body. A throw routed
  to an enclosing `try` sweeps against that `TryScope`'s
  `caught_exception_depth` (so a `try` nested inside the handler does not release
  the enclosing handler's object, which its own later exit still owns); a throw
  that leaves the frame sweeps at floor `0` through
  `ctx::cleanup::steps::emit`.

A **rethrow** (`throw e`) is the one throw edge with no owner on the stack: the
bare read makes the binding escape, so sema stamps `binding_owned = false` and
nothing was pushed — the rethrow re-stashes the pointer instead of freeing it.
The `try.rethrow` tail (no arm matched) therefore never frees the propagating
object either; it releases, at floor `0`, only the caught objects of handlers it
is leaving.

The pointer is reloaded from `value_slot` (sync) or the coroutine-frame field
(async, where the per-invocation alloca does not survive a suspension), the
same storage `bind_caught_exception` (`exceptions/caught_object.rs`) wrote. `axle_exception_free` skips the
per-thread native placeholder, so a cross-call stdlib exception (whose
`value_slot` holds the placeholder, not a heap object) is a no-op.

### Who owns the message

The object owns the `message` buffer it holds, and `free_exception` releases it
before the object. The synthesised destructor releases the slot too, so an
exception that is never thrown — a local the program drops — frees its message:
the acquisition pass decided the copy at the `new` site, so the object is the
slot's single holder whichever constructor wrote it. That is sound only because
every buffer reaching the field is one nobody else owns, which sema guarantees
at the sites (`hir_passes::string_acquire`, with `ExceptionMessages` naming the
field and the constructor parameters that reach it):

- an argument at a message position of `new E(..)` / `super(..)` is handed over
  bare when it is a literal (immortal: the release skips the static tag), a
  concatenation, a call proven to mint an owned `string`, or a dying name;
  anything else is wrapped in `__string_clone`. A position is a message position
  when the constructor stores that parameter, read exactly once and never
  written, into field 0 or forwards it to a base constructor's message position.
  An unresolved constructor or base reads as taking every `string` position;
- a store into the field from anything but such a parameter is copied the same
  way;
- a **view** of the field dies with the object, so a view that outlives the
  handler is copied: returned (`getMessage()` is `return self.message`, so its
  caller owns a copy), assigned, or passed to a parameter or constructor that
  keeps it. A local initialised from a read is a view too — a `string | null`
  binding as much as a `string` one, the nullable lift changing the slot's
  shape rather than where the buffer came from — and is copied where it leaves.
  The copy is made at each leaf of the leaving value, so a view in a ternary
  branch, a block tail or an array element is found as well.
- the field is named by two read shapes, and both are views: `e.message`, and
  `e?.message`, the same read behind the null guard. The guarded read is copied
  only where the receiver cannot be null, because the clone maps a null source
  to the empty string rather than to `null`; on a nullable receiver the guard's
  `null` has to survive, so that read is left alone.

Two positions a reader asks about have no copy to make. A **closure capture**
cannot hold a view: capturing a `string`, a nullable one or an exception is
E0731, so the capture set never reaches this decision. An **array element** is
not a separate position either — a `string[]` literal lowers to one
header-bearing heap buffer plus one `arr[i] = e` store per element
(`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/array_buf_binding.rs`), and
those stores are assignments, which the rule above covers. A `super(e.message)`
is a message position of the base constructor, so it takes the `new E(..)` rule.

A native (placeholder) exception is the other owner of its message: the
thread's `MsgBuf` recycles it, and the free skips the placeholder as a whole.

**The un-caught / abandoned cases are freed on the runtime side**, under the
same single-owner rule:

- `Async::all` discards every non-first child exception (`crates/4-runtime/axle_runtime/src/concurrency/coro/join.rs`);
- a cancelled resolved-with-exception future (`axle_coro_cancel`);
- the unhandled handoff (`axle_unhandled_exception`, before `exit(1)`).

Each releases the object through `free_exception` /
`StashedException::discard`, keyed on a native capture vs a heap object, so the
placeholder is never freed and a re-stashed (propagated) exception never is.

**Throws raised inside a nested function call are caught too.** The callee
stashes the exception in the thread-local slot; the post-call
`axle_has_exception` poll detects it and branches to the enclosing try's
dispatch chain, where the same id-set compare runs. The only requirement is
that the thrown value's class id be statically known at the throw site
(stamped on `thrown_class`); a non-class throw carries `None` and matches no
arm.

## `finally`

`try { B } catch … finally { F }` runs `F` on **every** path out of
the construct. Codegen splits those paths in two:

- **Normal completion** — the try-body fall-through and each catch
  handler's fall-through branch to one shared `try.finally` block (in
  place of `try.exit`); it runs `F`, then branches to `try.exit`.
- **Abrupt / rethrow** — the no-catch rethrow tail runs `F` inline
  (the pending exception is held in the slots, so it survives) then
  propagates; and every `return` / `break` / `continue` / a `throw`
  escaping a *catch* body runs `F` inline via
  `ProgramCodegen::emit_finallies_above_depth` before the transfer.

The active `finally` bodies live on `ScopeStacks`' `finally_stack`
(cloned from the HIR — the scope stacks are `'ctx`-only). `TryScope` and
`LoopContext` each snapshot the stack depth so an abrupt exit runs
only the `finally` of the constructs it actually leaves. The walk is the
core's `unwinding::Pending`, shared with the cleanup, owned-FFI-string and
caught-object sweeps: those three copy the entries above their floor and
release them newest first whatever the block looks like, while the `finally`
walk is the one with `Termination::StopWhen(current_block_is_terminated)`, so
it stops at the first body that ends the block.

The helper
detaches the frames it runs (restoring them after) so a `return` /
`throw` *inside* `F` cannot re-enter the same frame — this bounds
recursion on `try { return } finally { return }` and gives the
**supersede** rule: once `F` exits abruptly the block is terminated
and the original transfer is dropped.

A `throw` inside `F` is **not** covered by the enclosing try's own
catches (it runs outside the protected region) — sema's
`exception_check` walks the finally body only after popping that try's
catch frame, so an uncaught checked throw there is **E0005**.

### What a `finally` withholds, and where the release is owed

**What is withheld.**

- A raising site releases the owned locals `drop_insertion` stamped on its
  unwind edge, bounded at the floor `drop_insertion::unwind::unwind_reach` gives it.
- A `try` carrying a `finally` receives **every** class: the `finally` runs on
  the way out and may read a binding declared before the `try`. The site's
  floor is that `try` body's first scope, so the owned locals declared
  *before* the `try` (scopes `[0..floor)`) are **withheld** on its unwind
  edge. They are cut into one level per enclosing `try`, innermost first: the
  scopes opened before that `try` and after the one around it. No level
  overlaps the site's own list or another level. A site no `try` receives has
  floor `0`, releases every scope itself, and withholds nothing.
- On the path where no clause of a `try` accepts the class and the exception
  leaves it, that `try`'s level is released by the **exit release** (below),
  after its `finally`.
  `crates/6-tools/axle_cli/tests/integration/unwind_floor_reach.rs` pins it
  with an mmap-tier buffer, so a floor that moved faults inside the `finally`
  rather than quietly reading freed storage, and counts the one release.

**Why the release cannot ride the entry edge.**

- Releasing on the entry edge, the shape the floor was chosen against, frees
  the buffer before the `finally` that reads it has run.
- The release rides the edge *into* the dispatch chain, and the `finally` of
  the `try` being left runs at the rethrow block that chain ends in, so the
  buffer is freed under the `finally` that goes on to read it.
- The release must run **after** the `finally`, on the frame-exit path.

**Why one shared block cannot carry it.**

- The only point after the `finally` is the shared `try.rethrow` block
  (`exceptions/dispatch.rs::emit_rethrow_tail`).
- Every raising site of the `try` body enters it, directly or through a nested
  `try`'s rethrow, with no site identity left in it.
- The set owed there is **per-site**: a site nested in an inner `try` whose
  `finally` receives is stamped at that inner floor, a site directly in the
  body at the outer one, and the two withheld sets differ.

**Three shapes, and what each costs.**

- **Duplicate the dispatch chain and the `finally` per site.**
  - Each raising site gets its own rethrow: its `finally`, its withheld
    release, its propagation.
  - Plain CFG, no new ABI.
  - The `finally` (arbitrary user code) is emitted once per raising site and
    the chain once per site: a body with N raising sites and C clauses writes
    O(N·(C+1)) blocks where the shared chain writes O(C).
- **A selector at the rethrow.**
  - A selector slot beside each `try`'s value/class slots: each raising site
    stores its own index before branching into the dispatch chain, and the
    rethrow, after the `finally`, switches on it (`selector == k → %site_k`,
    any other value rejoining), with `%site_k` running that site's withheld
    release before rejoining.
  - One slot, one store per site, one block per site, one case per site per
    rethrow. It is a kernel `TagSwitch`, the region every other n-way tag
    branch uses.
  - It reuses the single `finally` emission and the shared chain, and is the
    shape that fits this codegen. **This is the one built.**
- **The existing routing.** None affords it: the release has to follow the
  `finally`, and nothing after the `finally` knows the site.

**The exit release is built** (`exceptions/exit_release.rs`). Its input is sema's
and lives in `hir_passes::memory::drop_insertion`: the **withheld levels**.

- They are the owned locals in the scopes below the site's floor, one
  `WithheldLevel` per enclosing `try`, innermost first, which only the walker
  that holds the scope entries can build
  (`unwind_withheld::withheld_unwind_decs`); codegen re-deriving them would be
  the fact-derivation the pipeline forbids.
- A level is replayed at the rethrow tail of its own `try`. Its locals were
  declared before that `try`, on the way to the site, so they are defined on
  the path that reaches that tail; that `try`'s clauses and `finally` are the
  last code able to read them.
- They are stamped on a call site as `UnwindCleanups::withheld` and handed to
  codegen as `UnwindReplay::withheld`, beside the `[floor..]` list the site
  replays on its own edge.
- A `throw` statement carries them as `HirThrowStmt::withheld`
  (`unwind_withheld::withheld_throw_decs`). Its `[floor..]` releases are
  ordinary statements ahead of the `throw`, so the payload holds the withheld
  half alone, minus every binding the thrown value reads.
- A body that is an `async fn` stamps none: its locals become coroutine-frame
  fields afterwards.

**How it runs.**

- Every `try` scope owns an `exit_release_slot` beside its value and class slots,
  and `PendingException` carries the selector, so no route into a scope can leave
  the previous exception's selector behind. A call site or a `throw` that
  registers withheld levels stores its function-unique `ExitReleaseId`; a site
  with nothing withheld stores `0`.
- A site's levels must number the `try` scopes open around it. A count that
  differs is an internal error (`EXIT_RELEASE_LEVELS_OUT_OF_STEP`): replayed one
  scope off, a level would release a local a handler still reads.
- The releases registered by the sites routed into a scope are kept in
  `ScopeStacks`, one list per open `try`.
- Every rethrow tail is a `try` being left. After the `finally` bodies it has
  just run, each registered site gives up the level of that `try`
  (`ExitRelease::leave_try`, collected by `OwedAtTry::leaving_try`), and
  `ProgramCodegen::emit_exit_release` switches on the selector over the sites
  that owe something there and replays the
  matching level.
- Then the exception goes on: to the enclosing `try`, with its selector and
  what its sites still owe, or out of the frame when no scope is left.
- The case blocks of that switch are named by the site's selector
  (`labels::ll_try_exit_release_site(selector)`), not by list position, so the
  IR reads the same whichever scope adopted the list.

**When the release is owed.**

- A level is owed only on the path where the exception **leaves that `try`**.
  A rethrow that routes into an enclosing `try` replays the inner level and
  keeps the outer ones: the enclosing handler reads below the outer floor, and
  those locals are still live.
- A call and a `throw` statement carry the list. Any other raising node (an
  allocation, an `await`) registers nothing, so its exception past a `finally`
  still leaves what the `try` was entered with unreleased.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The exit release for the locals a `try` withholds (a selector slot per `try`, one store per raising site, a switch at the rethrow that runs each site's withheld release after the `finally`) | built for a call and a `throw` statement in a synchronous body; open for an allocation, an `await`, an `async fn`, and a local declared inside the outermost `try`, all of which leak when the exception leaves the frame | the withheld list stamped by `walker_ops::stamp_throwing_calls` for the other raising shapes, read by `exceptions/exit_release.rs` |
| A caught object whose binding may escape the handler (`binding_owned = false`) is leaked by design, since no owner takes it | deliberate leak, not a release path; a handler that hands the object on needs an owner transfer | the escape verdict `axle_hir::query::value_escapes_block` would have to name the new owner before `axle_exception_free` could run on that edge |

## See also

- [`exceptions.md`](exceptions.md) — the transport and the `throw` lowering that feed a dispatch chain.
- [`unwind-edges.md`](unwind-edges.md) — the edge a poll takes into a try scope, which hands the exception to the chain above.
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw`, which decides which calls a dispatch chain must poll for.
