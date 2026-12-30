# Concurrency — the injector, loans and the origin of a borrowed task

**What.** How a task crosses to a peer carrier, how a publish wakes the one
carrier it is for, how a borrowed task's result returns to its owner, and what
keeps a borrowed task's origin across a park.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/`,
`distribute/loan.rs`, `distribute/settle.rs`, and `carrier/step.rs` (`next_task`).

A task is placed once, so where it is first taken decides where it runs for its
life. The owner of a handle keeps its row; the carrier that runs the task is a
borrower and never touches a foreign table.

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/concurrency/`) | Entry point |
|---|---|---|
| Publish, take, reclaim | `distribute/injector/route.rs` | `publish`, `take`, `reclaim`, `withdraw` |
| Picking the carrier to wake | `carrier/load.rs`, `carrier/deference.rs` | `wake_a_taker`, `defers` |
| Sending a task out | `distribute/loan.rs` | `lend`, `take_back` |
| Sending the result home | `distribute/loan.rs`, `inbox/messages.rs` | `post_completed`, `settle_round`, `Loan` |

## On this page

  - [The injector (`distribute/injector/`)](#the-injector-distributeinjector)
  - [The loan (`distribute/loan.rs`)](#the-loan-distributeloanrs)
  - [Why a marker row and not a hole](#why-a-marker-row-and-not-a-hole)
  - [What keeps the origin across a park](#what-keeps-the-origin-across-a-park)
  - [What a unit test sees](#what-a-unit-test-sees)

### The injector (`distribute/injector/`)

Where a task crosses: a `Mutex<Queues>` whose queue holds `InjectedTask`s. Each
one is the work (`SendTask`) and the owner of its row, a carrier or
`HandleOwner::Unbound` for a thread outside the pool. Every carrier may take an unbound task and none
may reclaim it. The injector has no condvar, because nobody sleeps on the queue.

Beside the lock sits `queued`, the queue's length written under the lock after every push and removal and read without it, so a step that would find the queue empty — `take`, `reclaim`, the owner's own reclaim deadline — skips the lock every carrier contends on. It is a hint, and only the take paths read it: a stale zero costs one step's look, which the next step makes up for.

The look a carrier takes before it parks, `has_work_for_me`, always takes the lock, since that look is what keeps a publish from being missed.

#### What crosses: a block or a frame

| `SendTask` | The launch | Why it may change thread |
|---|---|---|
| `Block(SendBlock)` | a `spawn` with a stack | nothing has switched into the stack |
| `Frame(SendFrame)` | a `spawn` with no stack | nothing has resumed the machine: it holds no arena mark, no reactor registration and no timer |

Publish, take, the awaiter's take-back and the reclaim are one code for both.
Once run, either belongs to the carrier that took it. A taker files a frame as
a machine of its own table, with the origin that says whose row the handle is
(`CoroOrigin::Spawned`). Its body starts when that carrier's loop first resumes
it, never at the launch.

#### The per-owner count

A second piece of state rides that same lock: `owned`, one row per owner
holding how many of the queued tasks it published, dropped once it reaches
zero. It is read only to skip a look that could not have matched — a carrier's
`reclaim`, the deadline `own_reclaim_in` puts on its park, a take whose queue
holds nothing but its own entries — so its whole value is that those three do
not walk a queue the answer was never in, and a count that disagreed with the
queue would cost a look its long way round, never a task.

#### A publish wakes one carrier, the one the task is for

An idle carrier takes the one idle park every thread takes
(`coro_scheduler::park_idle`). That park waits on its **own inbox** — or on its
event queue when an fd is armed, which a nudge of the inbox also ends — and,
around it, marks the carrier as waiting for work (`park_for_work`).

After the push, `publish` calls `carrier_registry::wake_a_taker`: the least
loaded carrier waiting for work (`carrier_deference::least_loaded_taker`) is
**claimed** — its phase moves from `Starting` / `Waiting` to `Claimed` by
compare-and-swap — and its inbox nudged.

```text
publish(task, owner O)
  │  push onto the queue (queue lock)
  ▼
wake_a_taker(skip O)
  │  least_loaded_taker: Starting | Waiting, lowest held
  │  CAS Starting|Waiting → Claimed, then nudge its inbox
  ▼
carrier C wakes ─► next_task()
                     ├─ a task of its own table ─► pass_on_claim, run it
                     └─ else take()
                          ├─ only C's own entries ──► nothing to take
                          ├─ a less loaded peer ────► defer, wake a taker
                          └─ take it; more left ────► wake_a_taker first
```

**The claim is what makes a burst spread.** A nudge is a flag: ten of them
before the carrier runs are one wake, so without the claim every publish of a
`spawn` loop would pick the same carrier while the others slept.

- A claim another publisher won first sends the pick to the next candidate.
- A claimed carrier that finds nothing becomes a candidate again at its next
  park.
- The claim outlives the end of the wait (`AtomicPhase::stop_waiting` leaves
  `Claimed` alone).

**Where a claim is spent** — one of two places:

| The claimed carrier… | What spends the claim |
|---|---|
| takes a task off the queue | `carrier_registry::note_taken` raises its load and moves it to `Busy` together, under the queue's lock |
| runs a task of its own table first | `carrier::step::next_task` calls `injector::pass_on_claim`, which spends it (`AtomicPhase::spend_claim`, `Claimed` → `Busy`) and wakes another taker for the queued task, skipping this carrier and the task's owner |

The second row exists because the claim was for a publish the carrier turned
away from. A carrier read as busy and empty-handed on its way to the
queue is one its peers do not defer to, and a burst's next task goes to a
carrier that already holds one; a claim left standing over a carrier busy with
its own work would hold the published task for nobody.

`spend_claim` is asked on every switch into a task of the carrier's own and
almost never finds a claim, so a plain load decides before the
compare-and-swap takes the line. The load adds no case: a claim landing after
it is one the exchange would have missed a moment later too, and the carrier's
next take or next wait spends it.

**Nothing else is woken.** A `notify_all` on a shared condvar would have every
idle carrier take the queue's lock to find the task gone, once per task.

#### A taker passes the wake on

`take` that leaves another takeable task behind calls `wake_a_taker` for it
before running its own. A burst longer than the carriers a publisher could
claim, or a claim that was lost, is carried by the takers themselves.

#### `take` skips a task this carrier owns

The owner is the thread that just woke up looking for work, so an owner that
could take back its own publish would win that race every time, and the
distribution would be a name for code that never runs concurrently. The owner
waits for the result its `await` is for instead.

**The awaiter's take-back** is the exception, and it is not a race the owner wins by looking: an `await` on the very handle a still-queued task carries removes that one task under the queue's lock (`injector::withdraw`), so a peer either took it first or never sees it, and a peer a publish claimed for it finds the queue without it and waits again, as after a reclaim.

The awaiter would otherwise sit idle until a peer arrived. Tasks nobody awaits yet are untouched, so a burst still spreads.

**The reclaim.** The owner takes the task back after `RECLAIM_AFTER` only when
no peer may still take it (`carrier_registry::a_peer_may_take`: none waiting,
starting or claimed), so a peer slower to boot than the grace does not lose its
task to the owner.

While a peer may still take it, the owner's park lasts at least one more
`RECLAIM_AFTER` (`reclaim_wait`) rather than ending at a reclaim already due:
that reclaim would be refused at once, and the owner would spin for as long as
the peer took to arrive. The peer that takes the task posts its result to the
owner's inbox, which ends the park sooner.

#### No publish is missed by a parking carrier

A carrier marks itself waiting before its last look at the queue
(`injector::has_work_for_me`); the publisher reads the marks after its push;
both happen around the queue's lock. Either the look sees the task, or the
publisher sees the mark and nudges the inbox, whose park tests the nudge under
the inbox's own lock.

The park keeps the `MAX_PARK` ceiling regardless, so a mistake in that ordering
is a late wake rather than a hung carrier.

#### A carrier leaves a task to a less loaded waiting peer

A task is placed once, so where it is taken decides where it runs for life.
`take` asks `carrier_deference::defers`, which holds when all three are true:

- this carrier holds unfinished tasks (`CarrierHandle::held`);
- another carrier — neither this one nor the task's owner — will look at the
  queue and holds strictly fewer: one waiting for work (`CarrierHandle::phase`:
  `Waiting`, or `Starting` before its thread has reached its loop), or one a
  publish already claimed and that is on its way there (`Claimed`);
- those lighter carriers have room for **every** task this one could take
  (`Backlog::takeable`) before one of them holds as many as it does.

The third condition keeps a long burst moving. Stepping aside costs a wake, so
a carrier that did it for each task of a queue longer than its peers' room would
drain that queue one wake at a time. Past that length some of the queue is its
own share, and it takes a task instead. A team no larger than the lighter
carriers still spreads one part each.

A claimed carrier counts though no pick chooses it: a burst claims every idle
carrier, and a carrier whose task just parked must not read that as nobody to
leave the next task to. A carrier that defers wakes a taker
(`wake_a_taker`, with itself and the task's owner skipped).

No deference goes to a peer that is busy or **retired**. A carrier
whose loop ended — or whose platform refused the fault path, so it never began —
calls `carrier_registry::retire` on every exit of `serve`, before its thread's
teardown. `Retired` is final; without it the row would read as the least loaded
idle carrier for ever, and every loaded peer would defer to a thread that takes
nothing.

The phase is one atomic byte decoded over named tags; a word no tag names reads
as `Retired` (`CarrierPhase::UNKNOWN_BITS_READ_AS`), the phase that attracts no
deference and takes no publish, so a corrupt word can strand nothing.

**A takeable task is always taken by somebody**: the least loaded waiting
carrier never defers, and the owner of a task is never picked for it.

### The loan (`distribute/loan.rs`)

The return half, one channel with one variant. The message type, `Loan`, is
declared by the inbox that carries it (`inbox/messages.rs`); `loan.rs` posts it
(`post_completed`) and settles it (`loan::settle_round`), and names the inbox
rather than being named by it.

| A borrowed task that… | Owes its owner |
|---|---|
| **returns** | `Loan { handle, result, exception, result_drop }` to the owner's inbox; the owner's next `settle_round` files the same `Done` row a local finish would have written, with the release its spawn named |
| **parks** | nothing — see `concurrency/distribute/settle.rs` |

The exception travels because it must: it was captured on the borrower's thread, whose slot dies before the owner can read it. The release travels because the block it was stamped on stays with the borrower, and the owner may have abandoned the handle meanwhile.

A loan whose owner cannot be found is discarded rather than guessed at: the loan's own `discard` releases the result through that release pair, where a misdelivered one could be a use-after-free.

**The owner's inbox** is found two ways. A carrier's comes from the registry,
by the owner tag the handle carries. A thread outside the pool has no row
there, so `lend` records its inbox in a sharded home table keyed by handle,
and the one post that answers the loan takes the entry out — or the awaiter's
take-back does, before the task runs. The table holds one entry per such loan
in flight.

**A peek reads a posted result.** `isAlive` runs no step, so a loan whose
result is posted and not yet filed would read alive for as long as the frame
only peeked; `axle_task_is_alive` answers an `OnLoan` row from the inbox's queue
(`CarrierInbox::holds_completion`), which the drain and the peek both reach on
the owner's own thread.

### Why a marker row and not a hole

A handle absent from its owner's table is indistinguishable from one that never
existed, so the owner's own `await` would raise `IllegalStateException` at a task
running perfectly well, and `isAlive` would report a live task as gone.
`TaskEntry::OnLoan` is that marker: every non-owning reader answers "not settled
yet" for the length of the loan.

### What keeps the origin across a park

A borrowed task enters the borrower's own table every time it is requeued after
a park, and from there it is indistinguishable from one of the borrower's own —
same `Box`, same handle, same queue.

So the origin is asked for again at the take (`carrier::step::next_task` →
`loan_origin`), from the handle's owner tag, which names the carrier that minted
it — or, for an unbound handle, from the home table, which holds it exactly
while it is a thread's loan (`loan::is_lent_by_a_thread`): a `Done` row written
on a borrower's table would answer a consume nobody issued while the owner
waited on a row that would never come.

A machine keeps its origin in its own row (`CoroTask::origin`), since it is
never taken out of the table: `coro/settlement.rs` reads it when the machine
ends, and posts a borrowed one's result home.

### What a unit test sees

A test binary does not distribute unless a test asks to
(`carrier_registry::distribution_enabled`, a thread-local override on the shape
`spawn_latch::test_override` established): the runtime's own tests drive the loop
from one thread and assert on what that thread's table then holds, and a peer
taking the task first would leave the assertion looking at a table the task has
left.

The distributed path is what a compiled program runs, and the corpus that holds
it is the compile-AND-run one.



## See also

- [`carrier-registry.md`](carrier-registry.md): the owner tag a handle carries and the registry the injector routes through.
- [`carrier-loop.md`](carrier-loop.md): the step that calls `take` and `settle_round`.
- [`waits-and-parking.md`](waits-and-parking.md): the wake a parked borrowed task receives from its home inbox.
- [`../concurrency.md`](../concurrency.md): the index.
