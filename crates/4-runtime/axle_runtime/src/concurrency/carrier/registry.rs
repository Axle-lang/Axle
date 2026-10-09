//! The carriers this process runs tasks on.
//!
//! A carrier is one OS thread running a task loop ([`crate::carrier`]). The
//! registry is the fact the per-thread tables cannot hold: which carriers
//! exist, which of them is the thread asking, and the inbox a completion for
//! any of them is delivered on. It is written **once**, at boot, before any
//! task is minted — the mirror image of [`crate::handle_bind`], which is
//! written at every minting and never after.
//!
//! # One writer, and the gate that keeps it one
//!
//! [`boot`] is the only writer, and it builds through a
//! [`PublishOnce`](crate::sync::PublishOnce) rather than a `OnceLock`. That is
//! not a style choice: a `OnceLock` names
//! `std::sys::sync::once::futex::Once::call`, an undefined symbol in the object
//! holding this crate's `extern "C"` entry points, which the linker follows
//! into `std` in every binary the compiler produces. The offload pool's gate
//! ([`crate::coro::offload::gate`]) is the same cell.
//!
//! Its gate is taken only while nothing is published. Every spawn asks for the
//! registry, and a lock taken on each of those asks would serialise the
//! carriers the pool exists to spread work across; so a published registry is
//! read through its pointer alone.
//!
//! A thread that is not a carrier never becomes one: [`peek_carrier`] answers
//! `None` for every thread the registry did not create. Such a thread still
//! lends what it spawns once the pool is up ([`Lender::OutsideThePool`]), and
//! takes nothing from it.
//!
//! # Boot: one thread, then its peers
//!
//! The pool is built on the first **frame-level** spawn — the first
//! `carrier::spawn::axle_task_spawn` from a thread that is not itself running
//! a task — because that is the first moment anything could be routed to a peer,
//! and a program that never spawns a task must not pay a thread for one. The
//! calling thread becomes carrier 0 and keeps whatever it was doing (in an
//! ordinary program, `main`); the rest are created as peers running the
//! [`PeerBody`] the first spawn hands in — the registry names no loop of its
//! own, so the loop can name the registry.
//!
//! A `Thread::run` body is never carrier 0 ([`mark_worker_thread`], the first
//! statement of the body): it ends with its body, and the tasks it had borrowed
//! and parked in its table end with it, leaving their owners awaiting a result no
//! thread will produce. A program whose first spawn happens on such a body gets
//! a pool with row 0 reserved and retired, the full count of peers beyond it, and
//! the worker as a thread outside the pool, lending what it spawns like `main`.
//! Any other thread that boots the pool is carrier 0, and if it ends its
//! teardown ([`crate::thread_teardown::run`]) retires its row and drops the
//! results still posted to it, so nothing is posted to an inbox no thread
//! drains.
//!
//! The peers run user code, so [`spawn_latch::mark_threads_spawned`] is latched **before**
//! the first one exists: from then on the stdlib's collection handles take the
//! locked path, which is what a peer touching them concurrently requires. A
//! platform that refuses every peer withdraws the latch and leaves a
//! one-carrier pool, reached by a different road.
//!
//! A unit test does not boot this pool at all unless it asks to
//! ([`distribution_enabled`]), so the runtime's own tests keep asserting on a
//! single thread's table. The distributed path is the one a compiled program
//! runs, and the corpus that holds it is the compile-AND-run one.
//!
//! # Publishing the table before anything can be routed through it
//!
//! The peers are created *before* the finished table is published, and the gate
//! is held across both — but the gate stops only a second builder, not a reader:
//! [`PublishOnce::get`](crate::sync::PublishOnce) answers `None` while the build
//! runs, without waiting. A peer that is already running reads the registry as
//! not built, and every question it asks answers as on a thread outside any
//! pool: no row of its own to mark, no peer to defer to, no inbox to post to.
//! That is safe because nothing can reach a peer through the table before it
//! is published: work is routed only through [`crate::injector::publish`], which
//! runs after `boot` returned, so a peer starts, finds nothing to take, and
//! parks. The one write a peer could lose there is its own retirement, when the
//! platform refuses its fault path before the table exists — its row would stay
//! counted as starting, which the deference rule reads as waiting. So a peer's
//! loop waits for the publication ([`wait_published`]) before it arms its fault
//! path: the wait is bounded by the build, which only creates threads.
//!
//! # Exit
//!
//! Nothing in production ends a peer: the pool is the program's, and process
//! exit reclaims it. The stop flag every peer's loop reads is raised by a test
//! alone, and a carrier whose loop ends — or never began — [`retire`]s, so no
//! peer leaves a task to it, then runs [`crate::thread_teardown::run`] on the
//! way out, like every other thread the runtime creates.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::carrier_deference::{AtomicPhase, CarrierPhase};
use crate::carrier_id::CarrierId;
use crate::host::cpu_count;
use crate::inbox::{self, CarrierInbox};
use crate::spawn_latch;
use crate::sync::PublishOnce;
use crate::thread_names;

/// What each carrier's row says about its load and phase, and the decisions read
/// from it: which carrier a publish wakes, whether one steps aside.
#[path = "load.rs"]
mod load;

pub(crate) use load::{
    a_peer_may_take, defers_to_peer, give_up_claim, note_finished, note_taken, retire,
    waiting_for_work, wake_a_taker,
};

/// How many carriers the pool boots.
///
/// Asked of the machine rather than written here — see [`cpu_count`]. The
/// registry is the pool's only reader: nothing else in the runtime, and no
/// compiler phase, ever names a carrier count.
fn carrier_count() -> usize {
    cpu_count::carrier_count()
}

/// The loop a peer carrier's thread runs, given the id and inbox the registry
/// built for it and the pool's stop request.
///
/// Handed to the registry rather than named by it: the loop calls back into the
/// registry ([`bind_current_thread`], [`retire`]), and a registry that named the
/// loop would be a cycle of two modules.
pub(crate) type PeerBody = fn(CarrierId, Arc<CarrierInbox>, &'static AtomicBool);

/// One carrier: which it is, the inbox a completion for it arrives on, and how
/// loaded it is.
///
/// One cache line per row: each carrier writes its own `held` and `phase` on
/// every take and finish while every publisher scans all rows, so rows sharing a
/// line would make each carrier's writes invalidate its neighbours' reads.
#[repr(align(64))]
pub(crate) struct CarrierHandle {
    /// This carrier's id, which is its index in the registry's table.
    id: CarrierId,
    /// The inbox this carrier drains. The same `Arc` the carrier's own
    /// thread-local holds — a kick posted here is a kick the carrier sees.
    inbox: Arc<CarrierInbox>,
    /// Tasks whose block this carrier holds and that have not finished —
    /// running, runnable or parked. Written only by the carrier itself; read by
    /// its peers to decide which of them takes a published task.
    held: AtomicUsize,
    /// Where this carrier is in its life: waiting on the injector for work, busy,
    /// or gone.
    phase: AtomicPhase,
}

impl CarrierHandle {
    /// A row whose carrier starts out in `phase`.
    ///
    /// A peer starts as [`CarrierPhase::Starting`], which the deference rule
    /// counts as waiting — see there for why — and the booting carrier, which is
    /// running the spawn, as [`CarrierPhase::Busy`].
    fn new(id: CarrierId, inbox: Arc<CarrierInbox>, phase: CarrierPhase) -> Self {
        Self {
            id,
            inbox,
            held: AtomicUsize::new(0),
            phase: AtomicPhase::new(phase),
        }
    }

    /// Row 0 for the thread that boots the pool: its own inbox — the one it
    /// already has, or a fresh one it adopts — and the thread bound to the row.
    ///
    /// The inbox must be the thread's own: a kick posted to an inbox this thread
    /// never drains is a wake nobody receives.
    fn booting_row() -> Self {
        let inbox = match inbox::with_existing_inbox(Arc::clone) {
            Some(existing) => existing,
            None => inbox::install(Arc::new(CarrierInbox::new())),
        };
        // The booting thread is spawning, so its thread-locals are live.
        bind_current_thread(CarrierId::new(0));
        Self::new(CarrierId::new(0), inbox, CarrierPhase::Busy)
    }

    /// Row 0 when the booting thread must not be a carrier: it holds the index
    /// every id is read against, and is retired from the start so nothing is
    /// posted to an inbox no thread drains.
    fn reserved_row() -> Self {
        Self::new(
            CarrierId::new(0),
            Arc::new(CarrierInbox::new()),
            CarrierPhase::Retired,
        )
    }
}

/// The process-global pool: the carriers that exist, and whether they are
/// stopping.
pub(crate) struct Registry {
    carriers: Box<[CarrierHandle]>,
    /// Read by every carrier's loop; `false` for the life of the process unless
    /// a test raises it to end the loops deterministically.
    stopping: &'static AtomicBool,
}

/// The process's pool, built by the first frame-level spawn and read without a
/// lock by every one after it.
static REGISTRY: PublishOnce<Registry> = PublishOnce::new();

thread_local! {
    /// Which carrier this thread is. `None` on every thread the registry did
    /// not create — including the `main` thread of a program that never booted
    /// a pool. A plain cell, because it is written once per thread by that
    /// thread alone.
    static CARRIER: core::cell::Cell<Option<CarrierId>> = const { core::cell::Cell::new(None) };

    /// Whether this thread is a `Thread::run` body, which ends with its body and
    /// so must not become carrier 0. A plain cell, written once by the thread.
    static WORKER: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Record that this thread is a `Thread::run` worker: the first statement of its
/// body, before any spawn could boot a pool from it.
pub(crate) fn mark_worker_thread() {
    let _ = WORKER.try_with(|flag| flag.set(true));
}

fn is_worker_thread() -> bool {
    WORKER.try_with(core::cell::Cell::get).unwrap_or(false)
}

/// Return once the build in progress has published the registry.
///
/// A peer is created by the build, before it publishes: a peer that retires
/// without waiting finds no table to write to and its row stays `Starting`,
/// which the deference rule reads as waiting. Returns at once when nothing is
/// building. The wait is bounded by the build, which only creates threads.
pub(crate) fn wait_published() {
    let _ = wait_published_in(&REGISTRY);
}

/// [`wait_published`] on a given cell, answering what it found, so a test reads
/// the wait on a registry of its own.
fn wait_published_in(cell: &PublishOnce<Registry>) -> Option<&'static Registry> {
    cell.wait_published()
}

/// Which carrier this thread is, without booting anything.
///
/// The peek [`crate::handle_bind::HandleOwner::current`] is built on: a thread
/// that is not a carrier must not become one by minting a handle, and a program
/// that never spawns a task must not get a pool because something asked who it
/// was.
pub(crate) fn peek_carrier() -> Option<CarrierId> {
    CARRIER.try_with(core::cell::Cell::get).ok().flatten()
}

/// The registry if it has been built, without building it.
fn started() -> Option<&'static Registry> {
    REGISTRY.get()
}

/// The registry, building the pool on the first call — its peers running
/// `peer_body`.
fn boot(peer_body: PeerBody) -> &'static Registry {
    REGISTRY.get_or_build(|| Registry::build(peer_body))
}

impl Registry {
    /// Build the pool: this thread becomes carrier 0, its peers are created,
    /// and the table they share is returned.
    ///
    /// A task migrates **at most once, and only before it has run**. That is
    /// what the rest of the runtime is built on, and a pool of any width keeps
    /// it: `TASKS` stays thread-local and lock-free, the arena travels with the
    /// context rather than being shared, and `unsafe impl Send for SendBlock`
    /// holds because no block is ever switched after it has executed. Taking a
    /// **parked** task back — the work-stealing a narrower pool would want —
    /// breaks all three at once: it is the second switch, and the block it
    /// hands over has already run on the first.
    ///
    /// A `Thread::run` worker is never carrier 0: it ends with its body, taking
    /// the tasks parked in its table with it. Its row is reserved and born
    /// retired, and the pool gets its full count of peers beyond it.
    fn build(peer_body: PeerBody) -> &'static Registry {
        let worker = is_worker_thread();
        let stopping: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        // Read here, once, and never again: the pool is built once per process
        // and is never resized, which is what lets every carrier below take its
        // size from the same figure.
        let count = carrier_count();
        let mut carriers = Vec::with_capacity(count + 1);
        let peers_end = if worker { count + 1 } else { count };
        carriers.push(if worker {
            CarrierHandle::reserved_row()
        } else {
            CarrierHandle::booting_row()
        });
        // Announced before the first peer exists, and withdrawn only when none
        // ever did: see the module header.
        let announced = spawn_latch::mark_threads_spawned();
        for index in 1..peers_end {
            let id = CarrierId::new(index as u32);
            let peer_inbox = Arc::new(CarrierInbox::new());
            let for_thread = Arc::clone(&peer_inbox);
            match crate::os_thread::spawn(thread_names::CARRIER, move || {
                peer_body(id, for_thread, stopping)
            }) {
                Some(handle) => {
                    // Detached: a carrier is the program's, and nothing joins
                    // one.
                    drop(handle);
                    carriers.push(CarrierHandle::new(id, peer_inbox, CarrierPhase::Starting));
                }
                // The platform refused this peer. The carriers already created
                // stay — they are running — and the pool is simply smaller.
                None => break,
            }
        }
        if carriers.len() == 1 {
            spawn_latch::retract_threads_spawned(announced);
        }
        Box::leak(Box::new(Registry {
            carriers: carriers.into(),
            stopping,
        }))
    }

    /// The inbox a completion for `id` is delivered on — `None` once the carrier
    /// has retired, because nothing drains a retired carrier's inbox and a
    /// result queued there would sit in it for the rest of the process.
    fn inbox_of(&self, id: CarrierId) -> Option<Arc<CarrierInbox>> {
        self.serving(id).map(|carrier| Arc::clone(&carrier.inbox))
    }

    /// `id`'s row, while its carrier has not retired.
    ///
    /// The slot is the id, and the row has to say so: a table whose position
    /// disagreed with the id it files would post a completion to the wrong
    /// carrier. A mismatch is answered `None` rather than asserted on — a
    /// dropped result in a state that cannot arise is a leak, which is the
    /// direction [`crate::loan`] already runs.
    fn serving(&self, id: CarrierId) -> Option<&CarrierHandle> {
        self.carriers
            .get(id.index())
            .filter(|carrier| carrier.id == id && carrier.phase.load() != CarrierPhase::Retired)
    }

    /// Raise the stop flag every peer's loop reads, and wake each one on its
    /// inbox so it reads it. Production never stops the pool — its carriers
    /// idle and process exit reclaims them — so this is a test's door to a
    /// loop's exit.
    #[cfg(test)]
    fn request_shutdown(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        for carrier in self.carriers.iter() {
            carrier.inbox.nudge();
        }
    }

    /// Whether a peer carrier exists for this carrier to lend a task to.
    fn has_peer(&self) -> bool {
        self.carriers.len() > 1
    }
}

/// The carrier that owns `id`'s row — the inbox a result of its task is posted
/// to. `None` when the registry was never built, which is the answer a carrier
/// that has nothing out on loan never asks for.
pub(crate) fn inbox_of(id: CarrierId) -> Option<Arc<CarrierInbox>> {
    started().and_then(|registry| registry.inbox_of(id))
}

/// Whom a task spawned from this thread should be lent as the owner of, if it
/// is lent at all — `None` files it in this thread's own table.
///
/// `Some` whenever there is a peer to run it, whichever kind of frame asks. A
/// spawn from inside a task distributes like any other: what the spawning frame
/// awaits is a handle, and a handle is resolved from whichever carrier holds
/// the row — the await parks on the handle, and the loan
/// ([`crate::loan::post_completed`]) carries the completion back across the pool.
///
/// The block goes to the injector with this thread as its owner, and
/// [`crate::injector::take`] hands it to any carrier but that one. So a nested
/// spawn waits for a peer to take it — unless its awaiter takes it back first
/// ([`crate::loan::take_back`]).
///
/// A thread the registry did not create — a `Thread::run` body once the pool
/// is up — is lent as [`Lender::OutsideThePool`]: it has no row in the pool,
/// so its result comes home through the inbox the loan records. Filing locally
/// instead would leave the task to run only when that body happened to wait on
/// something, and never if it returned first.
///
/// This is also the boot point — the first spawn from a frame is the first
/// moment a pool is worth having — and `peer_body` is the loop its peers run.
pub(crate) fn lend_target(peer_body: PeerBody) -> Option<Lender> {
    if !distribution_enabled() {
        return None;
    }
    let registry = boot(peer_body);
    if !registry.has_peer() || registry.stopping.load(Ordering::Relaxed) {
        return None;
    }
    match peek_carrier() {
        // The minting carrier owns the row. A carrier that retired files
        // locally: no result would be posted back to it.
        Some(me) => registry
            .serving(me)
            .is_some()
            .then_some(Lender::Carrier(me)),
        None => Some(Lender::OutsideThePool),
    }
}

/// The thread that lends a task, as the pool sees it — what the handle's
/// owner tag is minted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lender {
    /// A carrier of the pool, which owns the row and is posted the result
    /// through its registry row.
    Carrier(CarrierId),
    /// A thread the registry did not create: no row here, so no tag either.
    OutsideThePool,
}

/// Whether a frame-level spawn is handed to a peer carrier.
///
/// Production always does; a unit test only when it asks (`test_override`). The
/// runtime's own tests assert on the driving thread's table, and a peer that
/// took the spawn first would run it where the assertion cannot see.
#[cfg(not(test))]
fn distribution_enabled() -> bool {
    true
}

/// The test build of [`distribution_enabled`]: off unless forced.
#[cfg(test)]
fn distribution_enabled() -> bool {
    test_override::get().unwrap_or(false)
}

/// Record that this thread is carrier `id`, so [`peek_carrier`] answers it.
///
/// Called as a carrier thread's first statement, when its thread-locals are
/// live and the write lands; a thread past its TLS teardown binds nothing.
pub(crate) fn bind_current_thread(id: CarrierId) {
    let _ = CARRIER.try_with(|slot| slot.set(Some(id)));
}

/// Per-thread switch for [`distribution_enabled`], on the shape
/// [`crate::spawn_latch::test_override`] established: a thread-local, so one test
/// asks for the distributed path without deciding it for a concurrently running
/// neighbour.
#[cfg(test)]
pub(crate) mod test_override {
    use core::cell::Cell;

    thread_local! {
        static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    pub(crate) fn get() -> Option<bool> {
        FORCED.with(Cell::get)
    }

    /// Pin [`super::distribution_enabled`] to `value` on this thread, restoring
    /// the previous answer on drop.
    pub(crate) struct Guard(Option<bool>);

    pub(crate) fn force(value: bool) -> Guard {
        let prev = FORCED.with(|c| c.replace(Some(value)));
        Guard(prev)
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            FORCED.with(|c| c.set(self.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread no carrier was created on is not a carrier, which is what makes
    /// "file it locally" the answer for every thread the registry does not own.
    /// Every test thread is such a thread: only a peer loop binds one.
    #[test]
    fn test_a_thread_nothing_created_is_not_a_carrier() {
        assert_eq!(peek_carrier(), None);
    }

    /// A retired row is not revived by the move a wait guard makes when it drops.
    #[test]
    fn test_a_retired_row_is_not_revived_by_a_later_move() {
        let row = CarrierHandle::new(
            CarrierId::new(1),
            Arc::new(CarrierInbox::new()),
            CarrierPhase::Starting,
        );
        row.phase.enter(CarrierPhase::Waiting);
        row.phase.retire();
        row.phase.enter(CarrierPhase::Busy);
        assert_eq!(row.phase.load(), CarrierPhase::Retired);
    }

    /// Nothing asks the pool to stop, so no carrier's loop ends on a request.
    #[test]
    fn test_the_pool_is_not_stopping_unless_asked() {
        assert!(!started().is_some_and(|registry| registry.stopping.load(Ordering::Relaxed)));
    }

    /// A registry of `rows` carriers, all waiting, built without a thread.
    fn a_registry(rows: u32) -> &'static Registry {
        let carriers: Vec<CarrierHandle> = (0..rows)
            .map(|index| {
                CarrierHandle::new(
                    CarrierId::new(index),
                    Arc::new(CarrierInbox::new()),
                    CarrierPhase::Waiting,
                )
            })
            .collect();
        Box::leak(Box::new(Registry {
            carriers: carriers.into(),
            stopping: Box::leak(Box::new(AtomicBool::new(false))),
        }))
    }

    /// A retired carrier's inbox is drained by no thread, so nothing is posted
    /// to it: a result queued there would stay for the life of the process.
    #[test]
    fn test_a_retired_carrier_is_posted_nothing() {
        let registry = a_registry(2);
        let gone = registry.carriers.first().expect("the registry has row 0");
        gone.phase.retire();
        assert!(registry.inbox_of(CarrierId::new(0)).is_none());
        assert!(
            registry.inbox_of(CarrierId::new(1)).is_some(),
            "a serving carrier is still posted to"
        );
    }

    fn quiet_peer(_: CarrierId, _: Arc<CarrierInbox>, _: &'static AtomicBool) {}

    /// A `Thread::run` worker that boots the pool is not carrier 0: it ends with
    /// its body and would take the tasks parked in its table with it. Its row is
    /// reserved retired and the peers all stand beyond it.
    #[test]
    fn test_a_worker_thread_that_boots_the_pool_is_never_carrier_zero() {
        let built = std::thread::spawn(|| {
            mark_worker_thread();
            let registry = Registry::build(quiet_peer);
            let reserved = registry.carriers.first().map(|row| row.phase.load());
            (
                peek_carrier(),
                reserved,
                registry.inbox_of(CarrierId::new(0)).is_some(),
                registry.carriers.len() > 1,
            )
        })
        .join()
        .expect("the booting worker completes");
        assert_eq!(built.0, None, "the worker was bound as a carrier");
        assert_eq!(built.1, Some(CarrierPhase::Retired));
        assert!(!built.2, "a completion could be posted to the worker");
        assert!(built.3, "the pool has no peer beyond the reserved row");
    }

    /// A thread that is no worker and boots the pool is carrier 0, as before.
    #[test]
    fn test_a_thread_that_is_no_worker_boots_as_carrier_zero() {
        let built = std::thread::spawn(|| {
            let registry = Registry::build(quiet_peer);
            let own = registry.carriers.first().map(|row| row.phase.load());
            (peek_carrier(), own)
        })
        .join()
        .expect("the booting thread completes");
        assert_eq!(built.0, Some(CarrierId::new(0)));
        assert_eq!(built.1, Some(CarrierPhase::Busy));
    }

    static BUILDING: PublishOnce<Registry> = PublishOnce::new();
    static PEER_RETIRED: AtomicBool = AtomicBool::new(false);

    /// A peer that retires as the first thing it does — the platform refused its
    /// fault path — once the build has published, as `serve` does.
    fn retiring_peer(id: CarrierId, _: Arc<CarrierInbox>, _: &'static AtomicBool) {
        if let Some(registry) = wait_published_in(&BUILDING) {
            if let Some(row) = registry.carriers.get(id.index()) {
                row.phase.retire();
                PEER_RETIRED.store(true, Ordering::SeqCst);
            }
        }
    }

    /// A peer retiring before the build published still finds its row: waiting
    /// for the publication is what makes the retirement land.
    #[test]
    fn test_a_peer_retiring_before_publication_is_retired_in_the_published_row() {
        let registry = std::thread::spawn(|| {
            mark_worker_thread();
            BUILDING.get_or_build(|| Registry::build(retiring_peer))
        })
        .join()
        .expect("the builder completes");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !PEER_RETIRED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(
            PEER_RETIRED.load(Ordering::SeqCst),
            "no peer saw the registry"
        );
        let retired = registry
            .carriers
            .iter()
            .skip(1)
            .filter(|row| row.phase.load() == CarrierPhase::Retired)
            .count();
        assert!(retired > 0, "the retirement landed in no row");
    }

    /// A stop request reaches every carrier: the flag is up, and each inbox
    /// carries the nudge that ends a park, so no loop sleeps through it.
    #[test]
    fn test_request_shutdown_raises_the_flag_and_wakes_every_carrier() {
        let registry = a_registry(2);
        registry.request_shutdown();
        assert!(registry.stopping.load(Ordering::Relaxed));
        for carrier in registry.carriers.iter() {
            let mut parked = false;
            carrier.inbox.park_in_reactor(|| parked = true);
            assert!(
                !parked,
                "a carrier asked to stop parked as if nothing had arrived"
            );
        }
    }
}
