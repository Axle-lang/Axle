# axle_reactor

The IO readiness reactor: the async event loop's *"which pending IO is ready?"*,
answered by the operating system's own event queue.

**Layer L3.** Depends on `polling` and nothing else in the workspace.

## Why this is a crate and not a module of `axle_runtime`

Two reasons, and the second is the one that made it move.

**A staticlib bundles one object per crate, and the linker includes objects.**
Same argument [`axle_tls`](../../5-stdlib/axle_tls/README.md) makes: a program
that names no `axle_reactor_*` symbol links none of this.

**And it is the whole of `axle_runtime`'s dependency on `std`.** The runtime is
being taken to `#![no_std]` so a compiled Axle program carries no Rust standard
library — no panic hook, no DWARF backtrace reader, no symbol demangler, none of
which a stripped binary can use. `polling` reaches `std`, so as long as it sat
in the runtime's dependency graph the runtime could never get there. Reached
across a C boundary instead, by symbol, it is invisible to that graph:
`axle_runtime`'s object now leaves **zero** `std` symbols undefined.

The same boundary makes the queue **swappable**. Replacing `polling` with a
hand-written epoll / kqueue / IOCP changes this crate and not one line of the
runtime — which is the point, because that replacement is what would let the
reactor be `no_std` too.

## The C surface

Called from `axle_runtime::io_poller`, which declares these and nothing else.
Handles cross as `i64` on both platforms, so the runtime's declarations need no
`cfg`.

| Symbol | Answers |
|---|---|
| `axle_reactor_arm(key, socket, writable)` | `1` watching, `0` nothing watches it |
| `axle_reactor_rearm(key, socket, writable)` | as `arm` |
| `axle_reactor_disarm(socket)` | — (idempotent) |
| `axle_reactor_forget_dropped(socket)` | — |
| `axle_reactor_has_armed()` | non-zero while a registration is live |
| `axle_reactor_wait(timeout_nanos, out, cap)` | how many ready keys were written |
| `axle_reactor_teardown()` | — |

**Every answer is total.** Nothing here panics, raises or unwinds: a panic
crossing a C boundary is undefined behaviour, and the operating system's
refusals — no descriptor for a queue, a handle it will not accept — are answers
the caller must be able to act on. A refusal is `0`, and the caller settles the
future rather than parking it on a notification that cannot come.

## Layout

```
src/lib.rs        the C surface, and why the crate exists
src/queue.rs      the reactor: one event queue per event-loop thread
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
