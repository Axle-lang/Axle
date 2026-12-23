//! Which carrier a published task is for: the one a publish wakes, and the one a
//! loaded carrier leaves it to.
//!
//! Pure decisions over a snapshot of the pool, so the rules are testable without
//! booting one: [`crate::carrier_registry`] gathers the loads and asks
//! [`least_loaded_taker`] (whom to wake) and [`defers`] (whether to step aside).
//! The two read the same order — fewest unfinished tasks among the carriers
//! waiting for work — so the carrier a publish wakes is the one every other
//! carrier defers to.
//!
//! # One wake per publish, never the same carrier twice
//!
//! A carrier a publish wakes is **claimed** first ([`AtomicPhase::claim`]): it
//! leaves the phases a pick reads until it has looked at the queue, so the next
//! publish of a burst picks another carrier rather than nudging the same one
//! again — a nudge is a flag, and ten of them before the carrier runs are one
//! wake. A claimed carrier that finds nothing returns to waiting at its next
//! park, so a claim is never lost.
//!
//! A claim lasts only as long as the carrier is on its way to the queue. One
//! that runs a task of its own first gives the claim up
//! ([`AtomicPhase::spend_claim`]) and passes the wake on: a claimed carrier
//! attracts deference and holds back its owner's reclaim, and one busy with
//! its own task for as long as that task runs would do both for nothing.
//!
//! # Why deference cannot strand a task
//!
//! The peer that attracts deference is one *waiting for work*, or one a publish
//! already woke and that is on its way to the queue, so it is a carrier that
//! will look at the task. Among those the least loaded one never defers — the
//! comparison is strict — and a carrier that defers wakes a waiting one, while a
//! woken one that takes a task passes the wake on for any left behind, so
//! somebody always takes it. The task's owner is never one of them: it may not
//! take its own task.
//!
//! A carrier whose loop has ended holds nothing and waits for nothing, so
//! without a phase of its own it would read as the least loaded waiting peer for
//! ever: [`CarrierPhase::Retired`] is what takes it out of the count.

use core::sync::atomic::{AtomicU8, Ordering};

use crate::carrier_id::CarrierId;

/// Where a carrier is in its life, as far as the deference rule reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CarrierPhase {
    /// Created, its thread not yet in its loop. Idle by construction, so counted
    /// as waiting: the burst a boot-time spawn begins is published before the
    /// thread has reached the injector, and counted busy the peer would be passed
    /// over and the first to arrive would take the whole burst.
    Starting,
    /// Parked on its inbox waiting for work: a publish that picks it wakes it.
    Waiting,
    /// Picked by a publish and nudged, not yet back at the queue. Not a
    /// candidate for a pick: a burst of publishes would otherwise all nudge
    /// this one carrier while its peers slept.
    Claimed,
    /// Running, or parked on a door of its own a publish does not reach.
    Busy,
    /// Its loop has ended, or never began. It takes nothing, and never will.
    Retired,
}

impl CarrierPhase {
    /// Whether a publish may pick a carrier in this phase to wake.
    fn takes_a_published_task(self) -> bool {
        match self {
            CarrierPhase::Starting | CarrierPhase::Waiting => true,
            CarrierPhase::Claimed | CarrierPhase::Busy | CarrierPhase::Retired => false,
        }
    }

    /// Whether a loaded carrier may step aside for one in this phase: a
    /// candidate, or one a publish already woke and that is on its way to the
    /// queue. The claimed one counts here though a pick skips it: a burst
    /// claims every idle carrier, and a carrier whose task just parked must not
    /// read that as nobody to leave the next task to — the claimed peer takes
    /// one, and passes the wake on for the rest.
    fn attracts_deference(self) -> bool {
        match self {
            CarrierPhase::Starting | CarrierPhase::Waiting | CarrierPhase::Claimed => true,
            CarrierPhase::Busy | CarrierPhase::Retired => false,
        }
    }

    /// The stored word of [`Self::Starting`].
    const STARTING_BITS: u8 = 0;
    /// The stored word of [`Self::Waiting`].
    const WAITING_BITS: u8 = 1;
    /// The stored word of [`Self::Claimed`].
    const CLAIMED_BITS: u8 = 2;
    /// The stored word of [`Self::Busy`].
    const BUSY_BITS: u8 = 3;
    /// The stored word of [`Self::Retired`].
    const RETIRED_BITS: u8 = 4;

    /// What a word no phase encodes reads as: the phase that attracts no
    /// deference and takes no publish, the direction that cannot strand a task.
    const UNKNOWN_BITS_READ_AS: CarrierPhase = CarrierPhase::Retired;

    const fn to_bits(self) -> u8 {
        match self {
            CarrierPhase::Starting => Self::STARTING_BITS,
            CarrierPhase::Waiting => Self::WAITING_BITS,
            CarrierPhase::Claimed => Self::CLAIMED_BITS,
            CarrierPhase::Busy => Self::BUSY_BITS,
            CarrierPhase::Retired => Self::RETIRED_BITS,
        }
    }

    /// Total: a word outside the five tags reads as [`Self::UNKNOWN_BITS_READ_AS`].
    const fn from_bits(bits: u8) -> Self {
        match bits {
            Self::STARTING_BITS => CarrierPhase::Starting,
            Self::WAITING_BITS => CarrierPhase::Waiting,
            Self::CLAIMED_BITS => CarrierPhase::Claimed,
            Self::BUSY_BITS => CarrierPhase::Busy,
            Self::RETIRED_BITS => CarrierPhase::Retired,
            _unknown => Self::UNKNOWN_BITS_READ_AS,
        }
    }
}

/// A carrier's [`CarrierPhase`], written by its own thread and read by its
/// peers. `Retired` is final: no later write leaves it.
pub(crate) struct AtomicPhase(AtomicU8);

impl AtomicPhase {
    /// A cell holding `phase`.
    pub(crate) const fn new(phase: CarrierPhase) -> Self {
        Self(AtomicU8::new(phase.to_bits()))
    }

    /// The phase now. A hint for a placement decision, so `Relaxed`: the
    /// injector's lock is what orders a wake against a wait.
    pub(crate) fn load(&self) -> CarrierPhase {
        CarrierPhase::from_bits(self.0.load(Ordering::Relaxed))
    }

    /// Move to `phase`, unless the carrier has retired.
    pub(crate) fn enter(&self, phase: CarrierPhase) {
        let unless_retired = |bits: u8| {
            (CarrierPhase::from_bits(bits) != CarrierPhase::Retired).then_some(phase.to_bits())
        };
        // An `Err` is a retired carrier declining the move, which is the answer
        // and not a fault.
        let _ = self
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, unless_retired);
    }

    /// Claim a carrier a publish is about to wake: `true` when it was still a
    /// candidate and is now [`CarrierPhase::Claimed`], `false` when another
    /// publisher claimed it first or it stopped waiting — the caller then
    /// picks again.
    #[must_use = "a lost claim means the caller must pick another carrier"]
    pub(crate) fn claim(&self) -> bool {
        let if_candidate = |bits: u8| {
            CarrierPhase::from_bits(bits)
                .takes_a_published_task()
                .then_some(CarrierPhase::Claimed.to_bits())
        };
        self.0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, if_candidate)
            .is_ok()
    }

    /// Leave [`CarrierPhase::Waiting`] for [`CarrierPhase::Busy`]; any other
    /// phase is kept. A claim in particular outlives the wait it ended: it is
    /// given up when the carrier takes a task, runs one of its own
    /// ([`Self::spend_claim`]), or waits again.
    pub(crate) fn stop_waiting(&self) {
        let _ = self.0.compare_exchange(
            CarrierPhase::Waiting.to_bits(),
            CarrierPhase::Busy.to_bits(),
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    /// Leave [`CarrierPhase::Claimed`] for [`CarrierPhase::Busy`]; any other
    /// phase is kept. `true` when there was a claim to give up — the caller then
    /// owes the publish it was claimed for another wake.
    ///
    /// Asked on every switch into a task of the carrier's own, and almost never
    /// claimed, so a plain load decides before the exchange takes the line. The
    /// load adds no case the exchange did not have: a claim it misses landed
    /// after it, which the exchange would have missed by landing a moment later,
    /// and the claim is then spent by the carrier's next take or next wait.
    pub(crate) fn spend_claim(&self) -> bool {
        self.load() == CarrierPhase::Claimed
            && self
                .0
                .compare_exchange(
                    CarrierPhase::Claimed.to_bits(),
                    CarrierPhase::Busy.to_bits(),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_ok()
    }

    /// End this carrier's part in the pool for good.
    pub(crate) fn retire(&self) {
        self.0
            .store(CarrierPhase::Retired.to_bits(), Ordering::Relaxed);
    }
}

/// One peer's load, as far as the deference rule reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PeerLoad {
    /// Which carrier this is.
    pub(crate) id: CarrierId,
    /// Where it is in its life.
    pub(crate) phase: CarrierPhase,
    /// Unfinished tasks whose block it holds.
    pub(crate) held: usize,
}

impl PeerLoad {
    /// How many tasks this carrier can take before it holds as many as `mine`.
    fn room_below(&self, mine: usize) -> usize {
        match self.phase.attracts_deference() {
            true => mine.saturating_sub(self.held),
            false => 0,
        }
    }
}

/// The published tasks a carrier may take: one at least.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Backlog {
    /// The owner of the oldest one, which may not take it.
    pub(crate) owner: CarrierId,
    pub(crate) takeable: usize,
}

/// Whether the carrier `me`, holding `mine` unfinished tasks, should leave the
/// next task of `backlog` to a lighter peer: together they have room for all of
/// it. A longer backlog holds a share of `me`'s, and stepping aside for each
/// task would drain it one wake at a time.
///
/// A task migrates once, before it runs, so where a task that parks for the life
/// of the program lands is where it stays. A carrier whose task parked at once is
/// free again and would take the next task of the same burst, piling a team onto
/// a few carriers whose parts then run one after the other. A carrier that is
/// busy or retired counts for nothing, so a task is never left waiting for one; a
/// carrier holding nothing has nothing to spread away from.
pub(crate) fn defers(
    mine: usize,
    me: CarrierId,
    backlog: Backlog,
    peers: impl Iterator<Item = PeerLoad>,
) -> bool {
    let room: usize = peers
        .filter(|peer| peer.id != me && peer.id != backlog.owner)
        .map(|peer| peer.room_below(mine))
        .sum();
    room >= backlog.takeable
}

/// The carrier to wake for a published task: of those waiting for work and not
/// in `skip`, the one holding the fewest unfinished tasks — `None` when none is
/// waiting, which leaves the task to the first carrier whose loop comes round
/// to the injector.
///
/// One carrier, not every waiting one: a wake that reached them all would have
/// each take the injector's lock to find the task gone, for every task.
pub(crate) fn least_loaded_taker(
    skip: &[CarrierId],
    peers: impl Iterator<Item = PeerLoad>,
) -> Option<CarrierId> {
    peers
        .filter(|peer| peer.phase.takes_a_published_task() && !skip.contains(&peer.id))
        .min_by_key(|peer| peer.held)
        .map(|peer| peer.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One task of an owner no test pool has a row for.
    const ONE_TASK: Backlog = backlog_of(1);

    const fn backlog_of(takeable: usize) -> Backlog {
        Backlog {
            owner: CarrierId::new(99),
            takeable,
        }
    }

    fn peer(id: u32, phase: CarrierPhase, held: usize) -> PeerLoad {
        PeerLoad {
            id: CarrierId::new(id),
            phase,
            held,
        }
    }

    #[test]
    fn test_phase_bits_round_trip_and_unknown_words_read_as_retired() {
        let phases = [
            CarrierPhase::Starting,
            CarrierPhase::Waiting,
            CarrierPhase::Claimed,
            CarrierPhase::Busy,
            CarrierPhase::Retired,
        ];
        for phase in phases {
            assert_eq!(CarrierPhase::from_bits(phase.to_bits()), phase);
        }
        for unknown in [CarrierPhase::RETIRED_BITS + 1, u8::MAX] {
            let read = CarrierPhase::from_bits(unknown);
            assert_eq!(read, CarrierPhase::UNKNOWN_BITS_READ_AS);
            assert!(!read.takes_a_published_task() && !read.attracts_deference());
        }
    }

    #[test]
    fn test_defers_to_a_waiting_peer_holding_fewer() {
        let peers = [peer(1, CarrierPhase::Waiting, 0)];
        assert!(defers(2, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    #[test]
    fn test_defers_to_a_starting_peer_holding_fewer() {
        let peers = [peer(1, CarrierPhase::Starting, 0)];
        assert!(defers(2, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    #[test]
    fn test_defers_least_loaded_waiting_carrier_does_not_defer() {
        let peers = [
            peer(0, CarrierPhase::Waiting, 1),
            peer(2, CarrierPhase::Waiting, 3),
        ];
        assert!(
            !defers(1, CarrierId::new(1), ONE_TASK, peers.into_iter()),
            "nobody waiting holds fewer than the least loaded, so it takes the task"
        );
    }

    #[test]
    fn test_defers_a_tie_does_not_defer() {
        let peers = [peer(1, CarrierPhase::Waiting, 2)];
        assert!(!defers(2, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    #[test]
    fn test_defers_a_busy_peer_attracts_no_deference() {
        let peers = [peer(1, CarrierPhase::Busy, 0)];
        assert!(!defers(3, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    /// A carrier whose loop ended holds nothing, so on load alone it is the best
    /// place to leave a task — and a task left to it is never run.
    #[test]
    fn test_defers_a_retired_peer_attracts_no_deference() {
        let peers = [peer(1, CarrierPhase::Retired, 0)];
        assert!(!defers(3, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    #[test]
    fn test_defers_a_carrier_holding_nothing_takes_the_task() {
        let peers = [peer(1, CarrierPhase::Waiting, 0)];
        assert!(!defers(0, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    #[test]
    fn test_defers_ignores_itself_among_the_peers() {
        let peers = [peer(0, CarrierPhase::Waiting, 0)];
        assert!(!defers(2, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    #[test]
    fn test_least_loaded_taker_picks_the_waiting_carrier_holding_fewest() {
        let peers = [
            peer(1, CarrierPhase::Waiting, 2),
            peer(2, CarrierPhase::Busy, 0),
            peer(3, CarrierPhase::Waiting, 1),
            peer(4, CarrierPhase::Retired, 0),
        ];
        assert_eq!(
            least_loaded_taker(&[], peers.into_iter()),
            Some(CarrierId::new(3))
        );
    }

    /// The owner of a task never takes it, and a carrier that steps aside is not
    /// the one to wake for it.
    #[test]
    fn test_least_loaded_taker_skips_the_carriers_it_is_told_to() {
        let peers = [
            peer(0, CarrierPhase::Waiting, 0),
            peer(1, CarrierPhase::Starting, 1),
        ];
        assert_eq!(
            least_loaded_taker(&[CarrierId::new(0)], peers.into_iter()),
            Some(CarrierId::new(1))
        );
        assert_eq!(
            least_loaded_taker(&[CarrierId::new(0), CarrierId::new(1)], peers.into_iter()),
            None
        );
    }

    /// The owner of a task may not take it, so it is no peer to defer to.
    #[test]
    fn test_defers_never_to_the_tasks_owner() {
        let peers = [peer(1, CarrierPhase::Waiting, 0)];
        assert!(!defers(
            2,
            CarrierId::new(0),
            Backlog {
                owner: CarrierId::new(1),
                takeable: 1,
            },
            peers.into_iter()
        ));
    }

    /// A team no larger than the lighter carriers spreads over them, one each.
    #[test]
    fn test_defers_a_team_the_lighter_carriers_can_take() {
        let peers = [
            peer(1, CarrierPhase::Waiting, 0),
            peer(2, CarrierPhase::Claimed, 0),
        ];
        assert!(defers(
            1,
            CarrierId::new(0),
            backlog_of(2),
            peers.into_iter()
        ));
    }

    /// More queued than the lighter carriers have room for: this carrier's
    /// share is in there, so it takes a task rather than wake a peer for each.
    #[test]
    fn test_defers_not_when_the_backlog_outgrows_the_lighter_carriers() {
        let peers = [
            peer(1, CarrierPhase::Waiting, 0),
            peer(2, CarrierPhase::Claimed, 0),
        ];
        assert!(!defers(
            1,
            CarrierId::new(0),
            backlog_of(3),
            peers.into_iter()
        ));
        assert!(
            defers(2, CarrierId::new(0), backlog_of(3), peers.into_iter()),
            "having taken its share, it leaves the rest to them"
        );
    }

    /// A claimed carrier is on its way to one task: a publish does not pick it
    /// again, but a loaded carrier still leaves it the next one.
    #[test]
    fn test_a_claimed_carrier_is_not_picked_but_is_deferred_to() {
        let peers = [peer(1, CarrierPhase::Claimed, 0)];
        assert_eq!(least_loaded_taker(&[], peers.into_iter()), None);
        assert!(defers(2, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    /// Two publishers racing for one waiting carrier: exactly one claims it.
    #[test]
    fn test_claim_succeeds_once_until_the_carrier_waits_again() {
        let cell = AtomicPhase::new(CarrierPhase::Waiting);
        assert!(cell.claim(), "a waiting carrier is claimed");
        assert!(!cell.claim(), "a claimed carrier is not claimed twice");
        cell.enter(CarrierPhase::Waiting);
        assert!(cell.claim(), "back at its park, it is a candidate again");
        cell.retire();
        assert!(!cell.claim(), "a retired carrier is never claimed");
    }

    #[test]
    fn test_stop_waiting_keeps_a_claim_until_the_task_is_taken() {
        let cell = AtomicPhase::new(CarrierPhase::Waiting);
        cell.stop_waiting();
        assert_eq!(cell.load(), CarrierPhase::Busy, "a plain wait ends busy");
        cell.enter(CarrierPhase::Waiting);
        assert!(cell.claim());
        cell.stop_waiting();
        assert_eq!(
            cell.load(),
            CarrierPhase::Claimed,
            "a claimed carrier is still owed its task when its wait ends"
        );
        cell.retire();
        cell.stop_waiting();
        assert_eq!(cell.load(), CarrierPhase::Retired);
    }

    /// A claimed carrier that runs a task of its own gives the claim up: from
    /// then on it neither attracts deference nor counts as a peer that may still
    /// take a published task, for as long as its own task runs.
    #[test]
    fn test_spend_claim_leaves_a_claimed_carrier_busy() {
        let cell = AtomicPhase::new(CarrierPhase::Waiting);
        assert!(cell.claim());
        assert!(cell.spend_claim(), "a claim was there to give up");
        assert_eq!(cell.load(), CarrierPhase::Busy);
        assert!(
            !cell.load().attracts_deference(),
            "a carrier running its own task must not be left the next task"
        );
        let peers = [peer(1, cell.load(), 0)];
        assert!(!defers(2, CarrierId::new(0), ONE_TASK, peers.into_iter()));
    }

    /// Only a claim is spent: a waiting carrier stays a candidate, and a
    /// retired one stays retired.
    #[test]
    fn test_spend_claim_without_a_claim_changes_nothing() {
        let waiting = AtomicPhase::new(CarrierPhase::Waiting);
        assert!(!waiting.spend_claim());
        assert_eq!(waiting.load(), CarrierPhase::Waiting);
        let retired = AtomicPhase::new(CarrierPhase::Retired);
        assert!(!retired.spend_claim());
        assert_eq!(retired.load(), CarrierPhase::Retired);
    }

    #[test]
    fn test_phase_survives_its_encoding() {
        for phase in [
            CarrierPhase::Starting,
            CarrierPhase::Waiting,
            CarrierPhase::Claimed,
            CarrierPhase::Busy,
            CarrierPhase::Retired,
        ] {
            assert_eq!(CarrierPhase::from_bits(phase.to_bits()), phase);
        }
    }

    #[test]
    fn test_phase_an_unknown_encoding_reads_as_retired() {
        assert_eq!(CarrierPhase::from_bits(u8::MAX), CarrierPhase::Retired);
    }

    #[test]
    fn test_phase_cell_follows_its_carrier_until_it_retires() {
        let cell = AtomicPhase::new(CarrierPhase::Starting);
        cell.enter(CarrierPhase::Waiting);
        assert_eq!(cell.load(), CarrierPhase::Waiting);
        cell.enter(CarrierPhase::Busy);
        assert_eq!(cell.load(), CarrierPhase::Busy);
        cell.retire();
        cell.enter(CarrierPhase::Waiting);
        assert_eq!(
            cell.load(),
            CarrierPhase::Retired,
            "a retired carrier came back into the count"
        );
    }
}
