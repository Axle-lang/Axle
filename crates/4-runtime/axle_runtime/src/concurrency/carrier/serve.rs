//! The body of a peer carrier: take work from the injector and run it.
//!
//! Entry: [`serve`] is the [`PeerBody`](crate::carrier_registry::PeerBody) the
//! first spawn hands the registry, run on each peer thread with the inbox the
//! registry built for it. Exit: it retires the carrier from the pool and returns
//! after the thread's own teardown — when the pool is asked to stop, or at once
//! when the platform refused the fault path.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::carrier_id::CarrierId;
use crate::inbox::{self, CarrierInbox};
use crate::{carrier, carrier_registry, coro_scheduler, thread_teardown};

/// A peer carrier's body: take work from the injector and run it, until the
/// pool stops.
///
/// The loop is [`carrier::run_step`] — the same step the booting carrier's frame
/// drives, so a borrowed task is settled by the same code that settles a task of
/// its own — and [`coro_scheduler::park_idle`] when a step advanced nothing: the
/// one idle park every thread takes, which for a carrier waits where its own
/// wakes arrive and marks it as waiting for work, so a publish can pick it.
///
/// The fault path is armed first, and a platform that refuses it ends this
/// carrier before it takes anything: a task that outgrew its stack on an
/// unarmed thread would take the platform's default action rather than grow.
/// The carrier retires on that path too, or peers would keep leaving tasks to a
/// row nothing serves.
pub(crate) fn serve(id: CarrierId, inbox: Arc<CarrierInbox>, stopping: &'static AtomicBool) {
    // The registry holds this same `Arc`, so the kick a peer's borrower posts
    // lands in the queue this thread drains.
    let _installed = inbox::install(inbox);
    // The thread's first statement: its thread-locals are live.
    carrier_registry::bind_current_thread(id);
    // This thread was created by the build that has not published the table yet;
    // a retirement written before it would land nowhere.
    carrier_registry::wait_published();
    if !carrier::arm_once() {
        carrier_registry::retire();
        thread_teardown::run();
        return;
    }
    while !stopping.load(Ordering::Relaxed) {
        if !carrier::run_step() {
            coro_scheduler::park_idle();
        }
    }
    carrier_registry::retire();
    thread_teardown::run();
}
