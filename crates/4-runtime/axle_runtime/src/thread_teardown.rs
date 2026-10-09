//! What a runtime-spawned thread hands back before it ends.
//!
//! Every per-thread cache in this runtime is reached through a
//! [`LazySlot`](crate::lazy_slot::LazySlot) holding a **raw pointer**,
//! never a value with drop glue. That is not a style choice: a
//! thread-local whose value must be dropped makes the compiler emit a TLS
//! teardown callback, the PE's TLS directory references it, and the
//! linker therefore treats it as a root `/OPT:REF` cannot discard. It
//! reaches std's TLS teardown, the panic hook, the backtrace printer and
//! the symbol demangler — in every binary the compiler produces,
//! including one whose `main` is `return 0`.
//!
//! So the teardown is explicit, and this is where it is collected. [`run`]
//! is called at the end of the body of every thread the runtime spawns — an
//! OS thread ([`crate::thread::axle_thread_spawn`]), a peer carrier (its
//! `serve` body), an offload pool worker — the last point at which that
//! thread's slots are still reachable.
//!
//! The **main thread never calls it**, deliberately. Process exit reclaims
//! the same memory, nothing runs afterwards that could observe the
//! difference, and calling it would mean deciding where "the end of main"
//! is for a program that may leave through any of several exits.
//!
//! Each participant's own `teardown` is idempotent and skips a slot the
//! thread never populated, so a second call — or a call on a thread that
//! cached nothing — does nothing. A thread that keeps working afterwards
//! gets fresh caches, not dangling ones.
//!
//! # What this does not cover
//!
//! A thread the runtime did not create never reaches [`run`], and it can
//! populate the same slots: a callback the host calls back on, a native shim
//! that spawns its own worker, an embedding application's thread that calls
//! into Axle. Each such thread that ends leaks what it cached — an arena, a
//! frame pool, a poller (**and its OS descriptor**), a handoff inbox, and the
//! blocks its recyclers hold.
//!
//! The main thread's exemption above does not extend to these, and the
//! difference is that it is one thread: a host that calls in from a fresh
//! thread per event leaks once per event, unbounded. The exit is a teardown
//! hooked to the FFI entry path, which needs a per-thread first-call marker —
//! and a marker with drop glue is the TLS callback this whole arrangement
//! exists to keep out of the binary. Until an entry-path hook exists that
//! does not reintroduce it, an embedder that spawns its own threads and calls
//! into Axle from them is outside what this module reclaims.

use crate::exception::payload;
use crate::{
    arena, carrier_registry, coro_scheduler, frame_pool, inbox, io_poller, loan, os_sleep,
    shared_cache, stack, string_cache, thread,
};

/// Hand back every per-thread cache of the calling thread.
///
/// The order runs one way: whatever can still run user code goes first, and a
/// participant that releases *into* another's cache goes before that cache.
///
/// - **The carrier row before anything.** A thread that is a carrier — a peer,
///   or a booting thread that is not a `Thread::run` worker — retires its row
///   before its table is destroyed, so no peer defers to it, leaves it a task or
///   posts it a result while that happens. On any other thread it does nothing.
/// - **The task registry next.** A parked task's block releases its arena as
///   it drops, running its registered destructors — user code, which may throw
///   natively, drop a socket or allocate into the recyclers. Every cache below
///   must outlive it, or what it filled is leaked.
/// - **The live arena's finalizers right after**, for the same reason. The
///   arena's memory itself goes later, once nothing can run against it.
/// - The exception message buffer returns its block to the **string
///   recycler**, so the two block recyclers come last, or they would retain
///   again on the way out.
pub(crate) fn run() {
    carrier_registry::retire();
    thread::teardown();
    // `arena::teardown` below finds this list drained.
    arena::axle_arena_run_finalizers_to(0);
    // Releases into the string recycler, so it goes before it.
    payload::teardown();
    // The reactor: its event queue holds an OS descriptor, and the ready
    // set is what the queue fills.
    coro_scheduler::teardown();
    io_poller::teardown();
    // Results peers posted here, owed to rows that went with the table; each
    // carries a capture only its drop frees. Read off the inbox, so first.
    loan::discard_unsettled();
    // Idle task stacks are mappings: forgetting a pointer would leave it reserved.
    stack::pool::teardown();
    // Safe while a job still runs: the `Arc` it holds keeps the inbox alive.
    inbox::teardown();
    // The alternate signal stack the fault path runs on: no task of this
    // thread runs any more, so no fault can need it.
    stack::grow::disarm_fault_stack();
    // A kernel object per thread on Windows; nothing above sleeps after this.
    os_sleep::teardown();
    arena::teardown();
    frame_pool::teardown();
    // The size-classed recyclers: the depth cap bounds what one live thread
    // retains, this bounds what a program's dead threads retain.
    shared_cache::teardown();
    string_cache::teardown();
}

#[cfg(test)]
mod tests {
    use crate::handle_bind::{mint_handle, HandleOwner};
    use crate::string_cache;

    #[test]
    fn test_run_on_a_thread_that_cached_nothing_does_nothing() {
        // The ordinary case: a worker that neither spawned, awaited, nor
        // allocated. It must not fault on a slot it never populated.
        std::thread::spawn(super::run)
            .join()
            .expect("teardown must not panic on an untouched thread");
    }

    #[test]
    fn test_run_is_idempotent() {
        std::thread::spawn(|| {
            super::run();
            super::run();
        })
        .join()
        .expect("a second teardown must find every slot already empty");
    }

    /// A thread that keeps working after a teardown gets fresh caches
    /// rather than dangling ones — the property that makes calling `run`
    /// at the end of a body safe even if the body is not quite over.
    #[test]
    fn test_a_thread_still_works_after_its_teardown() {
        std::thread::spawn(|| {
            super::run();
            let handle = mint_handle(HandleOwner::current());
            assert!(handle > 0);
            super::run();
        })
        .join()
        .expect("the thread completes after being torn down and used again");
    }

    /// The live arena's destructors are user code and may arm IO, so they run
    /// while the reactor's queue still holds what they can see. Run after the
    /// reactor teardown, the finalizer would find an empty queue.
    #[test]
    fn test_run_executes_live_arena_finalizers_before_the_reactor_teardown() {
        use std::cell::Cell;
        use std::net::{TcpListener, TcpStream};

        use crate::arena;
        use crate::coro::PollInterest;
        use crate::io_poller::{self, Armed};

        thread_local! {
            static SAW_ARMED: Cell<bool> = const { Cell::new(false) };
        }
        extern "C" fn observe(_object: *mut u8) {
            SAW_ARMED.with(|saw| saw.set(io_poller::has_armed()));
        }

        std::thread::spawn(|| {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback listener");
            let port = listener.local_addr().expect("the address").port();
            let client = TcpStream::connect(("127.0.0.1", port)).expect("the connection");
            #[cfg(unix)]
            let socket = std::os::fd::AsRawFd::as_raw_fd(&client);
            #[cfg(not(unix))]
            let socket = std::os::windows::io::AsRawSocket::as_raw_socket(&client);
            let interest = PollInterest {
                socket,
                write: false,
            };
            assert_eq!(io_poller::arm(0xF_0001, interest), Armed::Watching);

            let mut object = 0u8;
            arena::axle_arena_push_finalizer(&mut object, observe);
            super::run();

            assert!(
                SAW_ARMED.with(Cell::get),
                "the finalizer ran after the reactor was torn down"
            );
        })
        .join()
        .expect("the thread-end path completes");
    }

    /// A thread that ends does not carry its retained blocks out of the
    /// program. Without the recycler calls in `run` the class still holds
    /// them and nothing else in the crate notices.
    #[test]
    fn test_run_drains_the_block_recyclers() {
        std::thread::spawn(|| {
            let total = 8 + 7 + 1;
            // SAFETY: every buffer is taken and returned here, and none is
            // referenced after its free.
            unsafe {
                let blocks: Vec<*mut u8> = (0..4)
                    .map(|_| string_cache::axle_string_pool_alloc(total))
                    .collect();
                for b in &blocks {
                    assert!(!b.is_null());
                    string_cache::axle_string_pool_free(*b, total);
                }
            }
            assert!(
                string_cache::retained_blocks() > 0,
                "the pool must be holding something for the drain to observe"
            );
            super::run();
            assert_eq!(
                string_cache::retained_blocks(),
                0,
                "a thread that ends hands its retained blocks back"
            );
        })
        .join()
        .expect("the thread completes");
    }
}
