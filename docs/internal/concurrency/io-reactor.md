# IO reactor — non-blocking IO and offload workers

**What.** How IO and blocking calls are kept off the event-loop thread.

**Why.** A blocked event loop stalls every task on it, so a read that waits for a
peer must not hold the loop.

**How.** Descriptors that may wait are armed on a persistent poller, and calls that
block for an unbounded time run on offload workers.

The event loop integrates two classes of IO operation that do not block
the event-loop thread:

| Class | Backed by | Registration |
|---|---|---|
| **Reactor IO** | non-blocking socket + OS event queue (epoll / kqueue / IOCP) | `register_io` / `register_io_eager` |
| **Offload workers** | blocking syscall on a worker of the elastic offload pool | `register_offload` |

Both produce an awaitable `Future<T>` handle and raise errors on the
consuming thread at the `await`, so a failed operation surfaces as an
exception at the point the program waits for it.

> **Unverified:** that a failed socket wait is caught the same way from a
> machine as from a stack.
> `tests/samples/compile_pass/concurrency/read_ends_when_a_sibling_closes_the_socket.axle`
> pins the catch of an `IOException` raised by a parked `read`, but no sample
> pairs it with the wait a stack makes.

The two classes differ in what keeps them from blocking. A reactor operation
only needs its descriptor to become ready, so the loop watches the descriptor.
An offload operation has no descriptor to watch, so a worker thread runs it.

```text
 task on carrier C                    OS event queue (one per thread)
 -----------------                    --------------------------------
 await __pollRead(sock)
   register_io_eager ── WouldBlock ─► arm(key, fd)   oneshot
   park on the handle                       │
                                            │ socket becomes readable
 carrier idle                               ▼
   park_idle ──► wait_ready ◄────────── event(fd)
                    │ READY = [key]
                    ▼
 advance_io_round: remove_io ─► settle_io (try_complete)
                    │
        Some(r) ─► disarm_key, settle Done ─► wake the awaiter
        None    ─► rearm, reinsert as Io
```

---

## In the code

| Step | File | Entry point |
|---|---|---|
| Reactor IO row | `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs` | `register_io`, `register_io_eager` |
| Runtime side of the queue | `crates/4-runtime/axle_runtime/src/concurrency/coro/io_poller.rs` | `arm`, `rearm`, `wait_ready` |
| The queue itself | `crates/4-runtime/axle_reactor/` | `axle_reactor_*` |
| Settle one round | `crates/4-runtime/axle_runtime/src/concurrency/coro/scheduler/reactor_advance.rs` | `advance_io_round` |
| Close from another thread | `crates/4-runtime/axle_runtime/src/concurrency/coro/io_abandon.rs` | `axle_io_abandon_socket` |
| Offload workers | `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/` | `register_offload` |

## Reactor IO (`IoPollable`)

```rust
pub trait IoPollable: Send {
    fn interest(&self) -> PollInterest;          // fd + direction (read/write)
    fn try_complete(&mut self) -> Option<i64>;   // non-blocking attempt
}
```

### The persistent poller (`io_poller` → `axle_reactor`)

Readiness comes from the OS event queue via the `polling` crate (epoll on
Linux, kqueue on BSD/macOS, event ports on illumos, IOCP on Windows — one API,
no per-OS reactor code).

**The queue is a crate of its own**,
[`axle_reactor`](/crates/4-runtime/axle_reactor/README.md), which
`axle_runtime` reaches by C symbol rather than by a Rust dependency:

- `polling` reaches `std`, and the runtime's production code names no `std`
  entry point, so that an undefined `std` symbol never pulls the standard
  library's panic and backtrace machinery into every compiled program. Across a
  C boundary the queue is invisible to the runtime's dependency graph, and the
  archive weighs nothing in a program that names no `axle_reactor_*` symbol.
- The same seam makes the queue swappable: a hand-written epoll / kqueue / IOCP
  would change that crate and not one line of the runtime.

**`io_poller` is therefore the runtime's side of that boundary**: the reactor's
`extern "C"` declarations, the `Armed` verdict, the handle widening, the Rust
wrappers that map a task's `i64` key onto those entries, and the two C entries
the stdlib socket seam reaches instead of the reactor (below). The state behind
the boundary — the persistent `Poller`, the reusable event buffer, the count of
live registrations, the waiter index — is `thread_local!`, one reactor per
event-loop thread, matching the per-thread `TaskTable`
([`handle-space.md`](handle-space.md)).

**One registration per descriptor.** A pending IO's fd is registered
**oneshot**, and the queue holds one registration per descriptor beside an
index of which keys are armed on which.

| Entry | Runs | When |
|---|---|---|
| `arm(id, interest)` | `poller.add(fd, read(id) / write(id))`, or a join | the first op parks on the fd |
| `rearm(id, interest)` | `poller.modify(...)` | a oneshot fired on an op that did not complete (`WouldBlock`) |
| `disarm_key(key, socket)` | a narrowing `poller.modify`; `poller.delete(fd)` for the last key | one op settled (`Done`) or was cancelled (`axle_coro_cancel`) |
| `disarm(socket)` | `poller.delete(fd)` | a handle abandoned as a whole |
| `forget_dropped(socket)` | nothing on the platform: the queue already dropped it | after a re-point the queue refused |
| `is_armed(key)` | a lookup | before the round files an outcome back |
| `wait_ready(timeout, out)` | `poller.wait` | the idle park |

#### `arm` — a second waiter joins, and the interest is the union

The platform keeps a **single word of user data per registration**, so that
word carries the key the registration was opened with: the descriptor's
identity, which no later arm moves.

A second op arming the *same* fd joins the descriptor's set of armed keys — a
second waiter, not a re-point. A descriptor carries **one registration and one
interest**, so that interest is the **union** of the directions its keys ask
for; a join bringing a direction no key of the set asked for widens the
registration with `poller.modify`.

The join re-points even when the interest is unchanged: the platform is the
only authority on whether the descriptor is still open, and its refusal is what
`settle_unwatchable` (`coro/io.rs`) reads to settle the waiters a descriptor
closed under them stranded. What the index saves is the
`add`-then-`EEXIST`-then-`rearm` round trip, not the call.

**Readiness fans out**: a ready descriptor yields **every** key armed on it, not
only the one the word holds. Readiness is the only thing that re-attempts a
pending `Io`, so a waiter no event names is one no round can advance.

- Two tasks awaiting one socket (two `accept` on a listener, two
  `read` on a connection) are each told when it is ready.
- A `read` and a `write` sharing a connection do not steal each
  other's wake — which an interest taken from one direction alone would do: a
  read-only registration never names the writer, and a write-only one names a
  socket that is writable at every wait.

#### `rearm` — the word is the descriptor's, and a stranger key is refused

The word it writes is the descriptor's own — the key its registration carries,
not the id being re-armed. The kernel hands that word back as the only thing
naming which descriptor fired, and only a key the queue's index resolves can be
turned back into the waiters behind it.

A key the set does not hold is **refused** (`Unwatched`), exactly as an
unregistered descriptor is. A re-arm is only ever the turn of a waiter that
armed, and a stranger key naming the descriptor would have to evict a live
sibling's place to fit — and a sibling that loses its wake is one no round can
advance.

The interest it writes is the set's union, each key keeping the direction it
armed with. The direction the caller passes is carried for the seam's shape and
ignored, since the caller re-arms its own op while the registration covers
every waiter on the descriptor.

#### `disarm_key` — the per-waiter release

The op's key leaves the descriptor's set and the siblings stay armed. The
platform release and the count are the descriptor's, so neither happens here:
the registration is still live, and its word still resolves to the waiters left
on it.

What does happen is the interest narrowing, by `poller.modify`, to what those
siblings ask for: `key` took its direction with it, and an interest left as
wide as it was keeps naming a descriptor that is permanently ready.

The **last** key of a descriptor is the exception: it runs the
`poller.delete(fd)` and brings the count down.

#### `disarm` — the descriptor-level release

Every key it held leaves at once, `poller.delete(fd)` runs unconditionally, and
the armed count — kept per descriptor — comes down once. A settled or cancelled
op releases through `disarm_key` instead.

The **socket seam** drives it, from `Sock::drop`, through the runtime's
`axle_io_release_socket` rather than a declaration of its own:

- the registration is dropped before the descriptor is closed, because the
  handle is an integer a concurrent open can be handed the moment `close`
  releases it;
- the release is the dropping thread's queue alone — a pending IO future holds
  its own share of the `Sock`, so the last drop happens on the carrier that
  settles that future, after its key left that carrier's queue;
- a future neither awaited nor cancelled settles nothing and keeps its key
  armed until then, and this is the release that covers its close.

`io_poller::disarm` is the contract tests' spelling of the same release,
compiled for tests alone.

#### `forget_dropped` — a registration the queue dropped on its own

`disarm` cannot count this case: the delete it would key its decrement on fails
for the same reason the re-point did. The queue dropped the descriptor
**whole**, so every key still armed on it is unwatched too: the entry point
hands them back and the runtime settles each rather than leaving it pending.

The hand-back is **all or nothing**. A null `out`, or a `cap` below the count,
answers the count and drops nothing, so the caller sizes its buffer from that
count and calls again; a partial write that dropped the registration would lose
the keys it had no room for.

#### `is_armed` — asked before an outcome is filed back

Whether this thread's queue still holds a registration for `key`. An event
names a descriptor the queue holds, so a key it dropped is one no later round
can be told about.

#### `wait_ready` — the ready keys, each once

`poller.wait`, then append the keys armed on the descriptors the OS reports
**ready**: O(ready), never a rescan of every pending fd.

- **Overflow is set aside, not dropped.** One ready descriptor contributes each
  of its keys, so the keys handed back can outnumber the events that named
  them. The batch the runtime asks for is the room a wait has; a key that room
  does not reach is **set aside**, since the event that named its descriptor
  is already consumed and no later event would name it again.
- **Set-aside keys come first.** The next `wait_ready` serves them first,
  skipping any that settled in the meantime, and a wait that served any polls
  the queue with a zero timeout instead of parking: those keys are the round's
  work already in hand.
- **A key is handed back once per wait.** That poll can name a served key a
  second time — a sibling's `disarm_key` narrows the interest with a
  `poller.modify`, which re-arms the spent oneshot over a byte still unread. An
  event key already among the keys served from the set-aside list is skipped,
  or the caller would attempt one future twice.

### A close from another thread (`io_abandon`)

**Only the carrier that armed a pending IO future may drop its registration or
settle it**: the future lives in that carrier's task table, its key on that
carrier's queue. A `close()` runs wherever the program calls it, so it does
neither.

1. The stdlib seam calls `axle_io_abandon_socket` when another holder still
   shares the descriptor.
2. The runtime posts the socket to every event-loop thread's mailbox
   (`coro/io_abandon.rs`, a child of `io_poller`) and ends each thread's wait
   through its notifier.
3. A thread's next `wait_ready` takes its own keys for that socket off a
   per-thread socket → keys index, drops its registration and answers those keys
   as ready first, without blocking.
4. The round attempts each future, which finds its socket closed and settles with
   the raise its awaiter catches.

The index exists because the reactor answers a descriptor's keys only once it has
dropped the registration itself, which here it has not.

A mailbox is minted at a thread's first watched arm (the queue, and so a
notifier, exists from then on). The process-wide list holds it weakly, so a
thread's teardown retires its entry. A close does not know which threads armed
its socket, so it posts to all of them; a thread that armed nothing drops the
notice.

**A close posted before a thread has a mailbox is not lost.** A thread's
mailbox exists from its first watched arm, so a sibling closing the socket
while that thread sits between a future's last look at the socket and its
first arm posts to no mailbox of its, and the future would park on a readiness
a closed socket never reports.

So a close also leaves a **closed mark** on the
socket, held process-wide until the last owner's `axle_io_release_socket`
retires it with the notices. The close marks and reads the mailbox list in one
critical section of the registry lock; a new mailbox registers and reads the
marks of the sockets its thread has keys on in another, posting any it finds
to itself — so whichever comes second sees the other.

A thread whose mailbox
already existed needs no such look: between a future's last look at its socket
and its arm the thread never waits, so the post is still in its mailbox when
the key is noted. A count of the marks lets the retirement skip the lock when
there are none.

**A notice names a descriptor, not a number.** The mailbox carries the socket's
number, and the operating system hands a closed number to the next open.

A
notice still sitting in a busy thread's mailbox when that happens would drop the
registration of the healthy socket that took the number and answer its keys as
closed — an `IOException` on a socket nobody closed. So `axle_io_release_socket`,
which the last owner's `Sock::drop` runs before `close(2)` gives the number back,
deletes every notice naming the socket from every mailbox, and its closed mark
(`purge_retired`).

Nothing is lost by it: a parked IO future holds its own share of the socket, so
the last drop happens only once no thread has a key left on the descriptor, and
a notice about the next socket on that number is posted by a `close()` of *that*
socket, after the purge. A count of the notices pending in every mailbox lets
the purge skip the walk when there are none, which is the common drop.

A wait reads its mailbox's "has posts" flag before taking the mailbox lock. The
flag is written under that lock, by the poster before its notify, so a read
that misses a fresh post is followed by a wait the notify ends, and the next
round's read is ordered after the post.

The two C entries are named in `axle_common::abi::io_symbol`, so the stdlib's
`extern` block and the runtime's definitions answer to one spelling.

Each is a thin widening over the matching `axle_reactor_*` entry point; the
`poller.*` call named beside it is what that entry point runs on the far side.
Handles cross the boundary as `i64` on both platforms — a reinterpretation, not
a value conversion — so the declarations need no `cfg` and the reactor casts
straight back to the platform's own type.

### Registration

- **`register_io(io)`** — insert as `TaskEntry::Io` and `arm` its fd; the
  reactor attempts it once the poller reports it ready.
- **`register_io_eager(io)`** — attempt once **inline** before registering;
  an already-ready socket becomes `Done` immediately (zero scheduler rounds,
  no poller registration). Only a `WouldBlock` falls back to an armed `Io`.

### Scheduler round

Each round, `coro_scheduler::advance_io_round` (`coro/scheduler/reactor_advance.rs`) drains the thread-local `READY`
set the last park filled (empty ⇒ no-op, the common case during a progress
burst) and, for each ready handle:
1. `remove_io(id)` from the table (one `with_tasks` borrow; a stale id —
   settled/cancelled since the park — is skipped).
2. `settle_io` runs `try_complete` **outside** the table borrow, so the
   completion syscall and the `epoll_ctl` re-arm do not serialise behind it:

   | Outcome | Action |
   |---|---|
   | `Some(result)` | `disarm_key(id, fd)`, settle `Done` (wakes waiters); siblings stay armed |
   | `None` (spurious or partial) | `rearm(fd)`, reinsert as `Io` |
   | re-arm refused (`Armed::Unwatched`) | the queue dropped the descriptor: `forget_dropped(fd)` hands back every key it held, each settled `Done` |

3. A second `with_tasks` borrow takes the forgotten keys out of the table. They
   are settled `Done` outside that borrow, one raise-and-capture pair per key.
4. A third `with_tasks` borrow files every outcome of the round at once. A pending
   `Io` whose key the queue does not watch (`is_armed`) is settled `Done` with a
   raise of its own instead of being filed back.

Why those two rules:

- **One raise per key.** `capture_done` drains the thread's exception slot on
  every call. A shared raise would be claimed by the first key and leave siblings
  with a plain success: a null `string` for a `read`, a silent "all written" for a
  `write`.
- **`is_armed` before filing back.** Only readiness attempts a pending `Io`, and
  an event names a descriptor the queue holds. A dropped key filed back would park
  for good. Asking the queue, rather than tracking how a key left, also catches a
  sibling whose re-arm succeeded.

`settle_io` is the single attempt→entry transition, shared with
`register_io_eager`'s fast path, and it wraps `try_complete` in
`catch_unwind`: in an unwinding profile (the test build), a stray panic in
stdlib-native poll code becomes a settled `IllegalStateException` instead of
unwinding across the `extern "C"` boundary. The shipped archives are built
with `-Cpanic=immediate-abort`, where no panic is caught: it ends the process.
The wrapper is a property of the profile, not a promise to a compiled program.

What an ended operation brought back may belong to nobody: a deadline can pass
between the round that settled the row and the `await` that would take it. Each
kind of wait says how its result is released, and the row carries the answer:

| The row is settled by | The release comes from | Example |
|---|---|---|
| `settle_io` | `IoPollable::unclaimed`, nothing by default | a parked `accept` closes the connection |
| a look of `register_wait` | `FutureWord::UNCLAIMED` of the look's type | a `read` counted by a worker frees its text |
| `insert_settled` of an offload | the `OffloadOutcome` constructor the job used | `ok_string` |

A native that hands out a handle answers `Handed<T>`, whose word knows the `T`
behind it; a bare `i64` is a number and releases nothing.

No drain-all, no per-round rescan: the round touches only the fds that fired.

### Park (idle)

When a full round makes no progress, `park_idle` / `park_idle_until`
(`coro/idle_park.rs`) computes the timeout (nearest timer, capped by
`MAX_PARK`); the timeout is the distance between two `os_time::Monotonic`
readings. Then the first state that holds picks the park:

The first state that holds picks the door, in this order (`ParkSignals::door`):

| State | `ParkDoor` | Blocks in |
|---|---|---|
| `io_poller::has_armed()` | `EventQueue` | `io_poller::wait_ready`: one `epoll_pwait` / `kevent` / `GetQueuedCompletionStatus` that returns only the ready handles into `READY` |
| work owed to this thread's inbox (`inbox::has_outstanding`) | `Inbox` | the inbox |
| a broadcast offload outstanding (`offload::has_pending`) | `OffloadCompletion` | the pool's completion condvar |
| a carrier of the pool (`carrier_registry::peek_carrier`) | `Inbox` | the inbox, which a publish nudges |
| none of the above | `PollTick` | `os_sleep::sleep_at_least(timeout)` |

`sleep_at_least` rounds a sub-millisecond wait up: the platform sleep is
millisecond-granular, and rounding down would turn this park into a busy loop.

**The reactor logic is OS-agnostic.** The per-OS code of `axle_reactor` is
confined to `platform.rs`: three pairs (`add`, `modify`, `delete`), each with a
`#[cfg(unix)]` and a `#[cfg(windows)]` arm, that take the raw handle as a
source the queue accepts. The runtime's own side of the
seam has none: the `RawSocketHandle` alias (a Unix `RawFd`, a Windows `SOCKET`
as `u64`, `coro/io.rs`) widens to the boundary's `i64`, and no `cfg` reaches
`coro/io_poller.rs`.

**An inbox post ends the wait.** While a thread is blocked in that call,
anything posted to its inbox — a release of a primitive a frame waits on, a
kick, a loan's result, a carried wake, the end of an OS thread it filed — ends
the wait. The inbox holds a clone of the queue's `Arc<Poller>` for the length
of the park (`axle_reactor_notifier` / `axle_reactor_notify` /
`axle_reactor_notifier_release`), and every producer notifies it. A notify sent
before the wait begins makes it return at once, so the window between the
inbox's last look and the block is closed.

**Every idle park in the runtime is this one**, which is what makes an armed fd
reachable from every loop:

- the frame that drives the loop (`drive_until_consumed`, in
  `carrier/drive.rs`);
- a wait inside a primitive;
- a peer carrier's own loop (`carrier::serve::serve`).

A carrier parks here whenever an fd is armed, marked as waiting for work: a
parked IO task's readiness is reported into this thread's `READY` and nowhere
else, and a publish that picks the carrier still reaches it, since the nudge on
its inbox fires the queue's notifier.

### Where the platform is

Not in the connect. `connect.rs` (`native/net/`) starts a non-blocking connect
and registers **one** IO operation on every platform, watched for writability;
the verdict is then the socket's own `SO_ERROR`, because a refused connection
reports through the same readiness a successful one does.

Starting the connect
and reading the verdict are both the stdlib's socket seam
(`native/net/sys/sys_unix/`, `native/net/sys/sys_windows/`), which is where
the per-OS spelling lives and the only place it does.

A launched `connect` to a **hostname** resolves and connects on an offload
worker, above that seam and platform-neutral, because a name lookup blocks for
as long as a resolver takes and must not run on the event-loop thread. What
distinguishes the two is a numeric-only lookup, which refuses a name outright
and so cannot reach the network — the literal test and the address it needs
are one call rather than a parser beside a resolver.

---

## Offload workers (`OffloadOutcome`)

```rust
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64
```

Dispatches the job to the elastic worker pool draining a shared job queue —
`OFFLOAD_POOL_SIZE` workers kept for good, one more started when a job finds
none idle, up to `OFFLOAD_POOL_MAX`, and a grown worker idle for `IDLE_RETIRE`
leaving — and registers
`TaskEntry::Offload(Arc<OffloadSlot>)` — the slot the assigned worker
publishes the job's `OffloadOutcome` into. The scheduler polls
`slot.is_finished()` each round (passive readiness, no fd). On completion,
`try_consume` takes the outcome from the slot and raises the error outcome on
the consuming thread if `error.is_some()`.

Used for: the operations with no readiness fd, DNS resolution (`net/dns.rs`)
and a **hostname** connect (`net/connect.rs`) among them. The
stdlib's *blocking* natives reach the same pool through the other door: their
helper in `native/net/blocking.rs` calls the runtime's
`blocker::hand_off_blocking`, which files a `TaskEntry::Handoff` row and settles
on the submitting carrier's inbox rather than on this process-wide completion.

### Error propagation

`OffloadOutcome::err(class, message)` carries the exception class + message
string because the offload thread's own exception slot dies with its TLS.
The consuming `await` calls `crate::marshal::raise(&class, &message)` so the
error surfaces normally on the event-loop thread.

---

## `string` ownership across awaits

An `AxleString` returned from an offload worker crosses the thread boundary
as an `i64` (via `AxleString::into_raw_i64`). The string is heap-allocated
by the worker thread and owned by the `i64` payload; the awaiting thread
receives it as a normal `string` value and frees it at scope exit.

---

## See also

- [`event-loop.md`](event-loop.md) — event loop and scheduler
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — a coroutine waiting on an IO row, from creation to teardown
- [`handle-space.md`](handle-space.md) — `TaskEntry::Io` and `TaskEntry::Offload`
- `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs` — `IoPollable`, `register_io*`
- `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/` — `OffloadOutcome`, `register_offload`
- `crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs` — the socket seam
- `crates/5-stdlib/axle_stdlib/native/net/connect.rs` — every way a `Socket`
  reaches a peer; a launched `connect` to a literal is the one the reactor drives
- `crates/5-stdlib/axle_stdlib/native/net/socket_wait.rs` — `Socket.read` / `write`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Interrupting a running offload job | A cancelled offload future releases its result through the slot's `Drop`, but the worker stays inside its blocking syscall until the kernel returns. | A per-platform cancellable call in the stdlib natives, below `register_offload`. |
| Moving a registration between carriers | A registration belongs to the carrier that armed it; only a close or abandon is posted across carriers. | `io_poller` and `coro/io_abandon.rs`, carrying the key in the mailbox notice. |
| Equivalence of a catch in a machine and on a stack | The catch of a parked `read` is pinned by a sample; no sample compares it with the wait a stack makes. | A sample pair in `tests/samples/` comparing the two. |
