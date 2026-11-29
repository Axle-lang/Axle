# axle_reactor

The IO readiness reactor: the async event loop's *"which pending IO is ready?"*,
answered by the operating system's own event queue.

**Layer L3.** Depends on `polling` and nothing else in the workspace.

## Why this is a crate and not a module of `axle_runtime`

Two reasons, and the second is the deciding one.

**A staticlib bundles one object per crate, and the linker includes objects.**
Same argument [`axle_tls`](../../5-stdlib/axle_tls/README.md) makes: a program
that names no `axle_reactor_*` symbol links none of this.

**And it would be `axle_runtime`'s one path into the half of `std` a program
must not carry.** The runtime keeps out of every compiled Axle program the `std`
modules that link the panic hook, the DWARF backtrace reader and the symbol
demangler — none of which a stripped binary can use — and an
`axle_internal_lint` rule holds that line. `polling` reaches them, so in the
runtime's dependency graph it would put them back. Reached across a C boundary
instead, by symbol, it is invisible to that graph, and `axle_runtime`'s object
leaves no `std` symbol undefined on its account.

The same boundary makes the queue **swappable**. Replacing `polling` with a
hand-written epoll / kqueue / IOCP changes this crate and not one line of the
runtime — and that replacement is what would keep the reactor itself off
`std`.

## The C surface

Called from `axle_runtime::io_poller` alone, which declares these. The stdlib
socket seam reaches a registration through the runtime's
`axle_io_release_socket` / `axle_io_abandon_socket`, never through this
surface: a registration belongs to the carrier that armed it, and a socket can
be dropped or closed from any thread. Dropping the `Sock` that owns a
descriptor releases the whole registration before the handle is closed — the
stdlib calls `axle_io_release_socket`, and the runtime runs
`axle_reactor_disarm` on the dropping thread's queue — since a closed handle's
number can be handed to a new descriptor at once.

Handles cross as `i64` on both platforms, so the runtime's declarations need no
`cfg`.

| Symbol | Answers |
|---|---|
| `axle_reactor_arm(key, socket, writable)` | `1` watching, `0` nothing watches it |
| `axle_reactor_rearm(key, socket, writable)` | as `arm`; `key` must be armed on `socket` — a re-arm is the turn of the waiter that armed, and a stranger key is refused (`0`) so it cannot evict a sibling's wake (`writable` is ignored) |
| `axle_reactor_disarm(socket)` | — (idempotent) |
| `axle_reactor_disarm_key(key, socket)` | — (idempotent) |
| `axle_reactor_forget_dropped(socket, out, cap)` | how many keys the descriptor still held; the keys are written and the registration forgotten only when `cap` holds them all (a null `out`, or a `cap` below the count, counts without dropping) |
| `axle_reactor_has_armed()` | non-zero while a registration is live |
| `axle_reactor_is_armed(key)` | `1` while the queue holds a registration for `key` |
| `axle_reactor_wait(timeout_nanos, out, cap)` | how many ready keys were written; keys a previous wait had no room for come first, a wait that served any does not park, and one wait never writes a key twice (a sibling's release re-arms the spent oneshot, so the poll after the served keys can name one of them again) |
| `axle_reactor_notifier()` | a counted handle another thread ends this thread's `wait` with; null when the thread has no queue |
| `axle_reactor_notify(notifier)` | — (ends the wait in progress, or the next one) |
| `axle_reactor_notifier_release(notifier)` | — (gives the handle back) |
| `axle_reactor_teardown()` | — |

A descriptor carries the **set** of keys armed on it: `arm` joins a second key
to a live registration rather than re-pointing it, a ready descriptor yields
every key in the set, `disarm_key` releases one of them and `disarm` the whole
descriptor. The registration — and the live count — comes down with the last
key.

One descriptor is one registration *and one interest*, which is the **union** of
the directions its keys ask for: a join bringing a direction no key of the set
asked for widens the registration, and a key leaving takes its own direction
with it and narrows what is left. An interest taken from one direction alone
leaves the other's waiter unnamed — and readiness is the only thing that ever
attempts a pending operation, so that waiter would park for good. A read-only
registration never names a writer, and a write-only one names a socket that is
writable at every wait.

**Every answer is total.** Nothing here panics, raises or unwinds: a panic
crossing a C boundary is undefined behaviour, and the operating system's
refusals — no descriptor for a queue, a handle it will not accept — are answers
the caller must be able to act on. A refusal is `0`, and the caller settles the
future rather than parking it on a notification that cannot come.

## Layout

```
src/lib.rs        the C surface, and why the crate exists
src/queue.rs      the reactor: one event queue per event-loop thread, and the
                  index of which keys are armed on which descriptor
src/ids.rs        `ReadyKey` and `SocketHandle`: the two `i64`s the C boundary
                  carries, kept apart inside the crate
src/poller.rs     this thread's event queue: opened on first use, shared with
                  the one other thread that may wake a wait on it
src/waiters.rs    which keys are armed on which descriptor, the direction each
                  asked for, and why a descriptor outlives the waiter that
                  opened it
src/platform.rs   the one per-OS line — a raw handle, borrowed as a source
src/slot.rs       a thread-local with no drop glue, and why that matters
```

`slot.rs` mirrors `axle_runtime::lazy_slot` deliberately rather than importing
it: depending on the runtime as a Rust crate is exactly the edge this crate
exists to not have.

## Building

Built as part of the archive set the compiler links:

```bash
cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor
```

The set is declared once, in `axle_common::abi::libraries`, and
`tools/watchdogs/check_staticlib_set_is_complete.sh` holds every build line that
assembles it to the whole set.

## License

Part of the Axle Runtime Library: `AGPL-3.0-only WITH AdditionRef-Axle-Runtime-Exception`. A program the Axle compiler builds
may be released under any license; see
[`LICENSE-RUNTIME-EXCEPTION`](../../../LICENSE-RUNTIME-EXCEPTION).
