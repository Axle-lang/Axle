# Concurrency — the carrier pool and handle ownership

**What.** Which carriers exist, which one a handle belongs to, how the pool
boots, and what a `Thread::run` body or a carrier 0 that ends does to the tasks
it owns.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/carrier/` (`registry.rs`,
`load.rs`, `serve.rs`, `deference.rs`), `concurrency/task/handle_bind.rs`,
`concurrency/shard.rs`.

The registry is written once, at boot, and every later read is a load. A
handle's owner is decided when it is minted and travels in the handle's bits.

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/`) | Entry point |
|---|---|---|
| Where a spawn's task goes | `concurrency/carrier/registry.rs` | `lend_target` |
| Building the pool | `concurrency/carrier/registry.rs` | `Registry::build` |
| A peer's life | `concurrency/carrier/serve.rs` | `serve` |
| Load and phase of each row | `concurrency/carrier/load.rs`, `deference.rs` | `CarrierPhase`, `defers` |
| A handle's owner | `concurrency/task/handle_bind.rs` | `mint_handle`, `owner_of` |
| How many carriers | `host/cpu_count.rs` | `carrier_count` |

## On this page

- [`concurrency/carrier/registry.rs` — the carriers, and where a task runs](#concurrencycarrierregistryrs--the-carriers-and-where-a-task-runs)
  - [Ownership is decided at minting, and rides the handle](#ownership-is-decided-at-minting-and-rides-the-handle)
  - [The pool](#the-pool)
  - [Boot](#boot)
  - [A `Thread::run` body is never carrier 0](#a-threadrun-body-is-never-carrier-0)
  - [A carrier 0 that ends](#a-carrier-0-that-ends)

## `concurrency/carrier/registry.rs` — the carriers, and where a task runs

Files: `concurrency/carrier/id.rs`, `concurrency/carrier/registry.rs`,
`concurrency/carrier/load.rs`, `concurrency/carrier/serve.rs`,
`concurrency/carrier/deference.rs`,
`concurrency/task/handle_bind.rs`,
`concurrency/distribute/injector/`, `concurrency/distribute/loan.rs`, `concurrency/distribute/settle.rs`,
`concurrency/shard.rs`.

A program runs its tasks on **more than one carrier**. The registry is the one
process-global fact that makes that possible: which carriers exist, which of
them is the thread asking, and the inbox a completion for any of them arrives
on.

The registry is written once, at boot, and published through an atomic
pointer: every later read — on every spawn, wake and loan return — is a load,
never the boot gate's lock.

### Ownership is decided at minting, and rides the handle

`handle_bind::mint_handle` is **one function** because the sequence number and the owner must not come apart. A handle is a process-global monotone sequence number in its low `OWNER_SHIFT` bits — from 1; an overflow aborts rather than wrapping onto the `0` sentinel — and its owner's tag above them: zero for `Unbound`, a carrier's index plus one otherwise.

`owner_of` reads it back from the handle alone, from any thread, with no table and no lock, and nothing grows with the handles a process mints.

**Which carrier holds a borrowed block** is decided later, when the injector
hands it over, so it cannot ride the handle and is not kept at all: a waiter
names the inbox of the thread that parks it (`Waiter::Handle { handle, home }`),
and a block that has run never moves.

`HandleOwner`:

- `Carrier(id)`;
- `Unbound` — a handle minted by a thread that is not a carrier (`main` before
  a `spawn` booted the pool, a `Thread::run` body — never carrier 0). Its
  row stays on that thread. Its block leaves only as a loan, which records the
  thread's inbox as the result's home (`loan::lend`) and whose wakes reach the
  thread that parked it through the inbox its waiter names, like any task's.

The thread that mints a handle **owns its row**; the carrier that *executes* the
task is a **borrower**, and a borrower never touches a foreign table.

### The pool

`lend_target` is the boot point and the routing answer in one:

- a frame that is not itself a task, on a process that has (or can have) a peer,
  gets `Some(Lender::Carrier(id))` — this thread's own id, since the minting
  carrier owns the row;
- a frame that **is** a task answers `Some` the same way, whichever kind of frame
  asks: what the spawning frame awaits is a handle, and a wake carries the
  completion back across the pool, so a nested `spawn` waits for a peer to take
  its block like any other;
- a thread the registry did not create (`peek_carrier` answers `None`) gets
  `Some(Lender::OutsideThePool)`: its handle is minted unbound and its result
  comes home through the inbox the loan records. Filed locally instead, the task
  would run only when that thread happened to wait on something — never, if
  its body returned first;
- a process with no peer, a stopping pool and a carrier that has retired all
  answer `None`, and the spawn files locally. A runtime test build also answers
  `None` unless the test switches distribution on.

```text
spawn on a thread
   │ lend_target
   ├─ no peer / stopping / retired row ─► None ───────────────► file in own table
   ├─ thread is carrier N ─────────────► Carrier(N) ──────────► lend, row stays on N
   └─ thread is no carrier ────────────► OutsideThePool ──────► lend, handle Unbound
```

Each row of the registry also carries a **load** (`held`) and a **phase**
(`Starting`, `Waiting`, `Claimed`, `Busy`, `Retired`). Which carrier takes a
published task is decided from them, in
[`injector-and-loans.md`](injector-and-loans.md).

### Boot

Boot makes the calling thread carrier 0 — unless it is a `Thread::run` worker,
below — and creates the peers: `carrier_count()` carriers in all, the booting
one counted, each peer a thread of its own running the `PeerBody` the first
spawn hands in (`carrier::serve::serve`). The registry names no loop of its own,
because the loop calls back into it.

`carrier_count()` (`host/cpu_count.rs`) is the hardware thread count minus one,
kept between `MIN_CARRIER_COUNT` and `MAX_CARRIER_COUNT`. `AXLE_CARRIERS`
overrides it: a zero or unreadable value is ignored, a value above the cap is
clamped, and the floor does not apply to it.

The peers are created *before* the finished table is published, and that
window is harmless:

- the gate stops only a second builder; a peer already running reads the
  registry as not built (`PublishOnce::get` answers `None` without waiting), so
  every question it asks answers as on a thread outside any pool;
- nothing can be routed through the table until `injector::publish` runs, which
  is after boot returned — so a peer starts, finds nothing, and parks;
- the one write a peer could lose there is its own retirement, when the platform
  refuses its fault path before the table exists. So `serve` waits for the
  publication (`carrier_registry::wait_published`, which takes the builder's
  gate: the build holds it from before the first peer exists until it has
  published) before it arms the fault path, and the retirement lands in the
  published row. The wait is bounded by the build, which only creates threads,
  and answers at once when nobody is building.

The `THREADS_SPAWNED` latch is set before the first peer exists — peers run user
code — and withdrawn if the platform refused every one of them, which leaves a
one-carrier pool and the single-threaded fast paths intact.

The gate is a `sync::PublishOnce<Registry>` and not a `OnceLock`, for the reason every registry here is a plain `static`: `OnceLock` names `std::sys::sync::once::futex::Once::call`, an undefined symbol the linker follows into `std` in every program.

Its lock is taken only while nothing is published: every spawn asks for the registry, and a lock on each ask would serialise the carriers the pool exists to spread work across. Nothing ends a carrier in production; the stop flag every peer's loop reads is raised by a test alone (`Registry::request_shutdown`, compiled for tests).

### A `Thread::run` body is never carrier 0

The booting thread is whatever thread made the first frame-level spawn — and a `Thread::run` body ends with its body, taking with it the tasks it had borrowed and left parked in its table: their owners would await a result no thread produces.

So the body the OS-thread door launches marks its thread as a worker (`mark_worker_thread`, its first statement), and a pool booted from a worker reserves row 0 as `Retired` — `inbox_of` and `lend_target` refuse it, and no peer defers to it — and creates its full count of peers beyond it.

The worker is a thread outside the pool, lending what it spawns as `OutsideThePool`, like `main`.

### A carrier 0 that ends

Any other thread that boots the pool is carrier 0, and ends when its body does
(a foreign thread that spawned first, say). Its teardown:

1. retires its row first — before its task table is destroyed, so no peer
   defers to it, leaves it a task or posts it a result meanwhile;
2. once the table is gone, drops the results still queued for it
   (`loan::discard_unsettled`): the rows they were owed to went with the table.

A retired row is refused by `inbox_of`, so nothing is posted to an inbox no
thread drains, and by `lend_target`, so a spawn from such a thread's last
moments files locally.

A peer that looked the inbox up before the retirement still holds a share and
may post after that drain. The inbox's own drop discards whatever loans it
still holds, on whichever thread lets go of the last share. A thread outside
the pool that ends while a task it lent still runs is the same case: the loan's
home entry is a share of its inbox, the borrower posts into it, and the last
share's drop discards the loan.

What a retired carrier 0 cannot do is re-home the borrowed tasks parked in its
table: a block that has run cannot migrate, so those are dropped with the
table.



## See also

- [`carrier-loop.md`](carrier-loop.md): the loop each carrier runs.
- [`injector-and-loans.md`](injector-and-loans.md): the queue a task crosses on, and the loan home a borrowed task returns to.
- [`threads-and-locks.md`](threads-and-locks.md): the OS thread a `Thread::run` body runs on, and the teardown order.
- [`../concurrency.md`](../concurrency.md): the index.
