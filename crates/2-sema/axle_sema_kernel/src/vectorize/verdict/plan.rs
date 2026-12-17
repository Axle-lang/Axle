//! What the engine hands back: the target it plans against, the plan, and the
//! verdict that is one or the other.
//!
//! Entry: [`Target`] is what the caller knows of the machine and the function's
//! float contract; [`decide`] turns a checked loop into a [`Plan`]. Exit: a
//! plan names every choice the caller then transcribes — lane count, remainder
//! strategy, accumulator count, fused operations, guards owed — so the caller
//! derives none of them again.

use super::floor::TripEvidence;
use super::refusal::Refusal;
use crate::vectorize::description::{BufferId, ExprId, Loop, Residual, Start, Trip};
use crate::vectorize::legality::check::Facts;
use crate::vectorize::legality::mask::Masks;

/// Whether `a * b + c` may round once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contraction {
    /// The target has a fused unit and the function's float contract licenses it.
    Fuse,
    /// Every product and sum rounds on its own.
    Keep,
}

/// Whether a float reduction may be split into per-lane partial results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reassociation {
    /// The function opted into it.
    Allowed,
    /// The scalar order of float additions is the answer.
    Forbidden,
}

/// What the caller knows of the machine and of the function being rewritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The widest vector register the code is planned for, in bits.
    pub widest_register_bits: u32,
    /// The narrowest register worth a vector loop, in bits.
    pub narrowest_register_bits: u32,
    /// The fewest iterations a constant trip count may have.
    pub min_trip_count: u64,
    /// The most independent accumulators one reduction is split across.
    pub max_accumulators: u32,
    /// Whether a multiply and an add may fuse.
    pub contraction: Contraction,
    /// Whether a float reduction may be reassociated.
    pub reassociation: Reassociation,
}

/// An addition whose product operand fuses into one rounding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FusedMultiplyAdd {
    /// The addition node.
    pub add: ExprId,
    /// The multiplication feeding it.
    pub product: ExprId,
    /// The other operand of the addition.
    pub addend: ExprId,
}

/// How the iterations after the last full vector are covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    /// There are none: the trip count is a literal multiple of the lane count.
    Empty,
    /// The original scalar loop runs them.
    Scalar,
    /// One more vector, ending at the last iteration, replays some of them.
    Overlap(OverlapEntry),
}

/// When the overlapping final vector may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlapEntry {
    /// The trip count is a literal at least one vector long.
    Always,
    /// Only when a full vector ran first; otherwise the scalar loop covers it.
    WhenRoom,
}

/// Whether a single-vector loop follows the interleaved one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
    /// The interleaved loop may leave whole vectors to cover.
    Needed,
    /// It covers every whole vector.
    Unneeded,
}

/// A guarded access whose guard the vector loop restates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwedAccess {
    /// The buffer.
    pub buffer: BufferId,
    /// Elements one iteration advances the access: 1 for a plain element, the
    /// record width for a member of an interleaved record.
    pub stride: u32,
    /// The access's offset from the induction, or the member it reads of its
    /// record.
    pub offset: i64,
}

impl OwedAccess {
    /// Elements one access reads from the index it names.
    ///
    /// A plain element reads itself. A record member is loaded as one
    /// record-wide vector, so its guard must reach the last element of the
    /// record: `stride - member` elements. A member outside its record is
    /// answered the whole record, the widest read a member can make.
    ///
    /// A zero stride cannot be described, since the access shape refuses it, but
    /// the fields are public: an access always reads at least itself, so a zero
    /// stride is answered the one element rather than a guard that covers none.
    pub fn elements_read(self) -> u32 {
        match self.stride {
            0 | 1 => 1,
            record => match u32::try_from(self.offset) {
                Ok(member) if member < record => record - member,
                Ok(_) | Err(_) => record,
            },
        }
    }
}

/// What the engine proves about the addition that forms the index of a lane
/// access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexWrap {
    /// The signed sum cannot overflow.
    NoSignedWrap,
    /// Neither the signed nor the unsigned sum can overflow.
    NoWrap,
}

/// A plain-element access whose lane index is known not to wrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExactIndex {
    /// The buffer.
    pub buffer: BufferId,
    /// The access's offset from the induction.
    pub offset: i64,
    /// What is proven about the sum.
    pub wrap: IndexWrap,
}

/// The guards the vector loop owes.
///
/// Each reaches the end of the whole range, not of the span the vectors cover:
/// the scalar remainder would trap on the same element, so the check can only
/// move the abort earlier, and it is stated over the range's own bound — a term
/// a later bounds analysis can relate to a buffer's length, which the aligned
/// end of the vector span is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guards {
    /// The induction's first value; meaningful when `accesses` is not empty.
    pub start: i64,
    /// The accesses, each once.
    pub accesses: Vec<OwedAccess>,
}

/// Every choice a vectorised loop is built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Lanes in every vector of the loop; the widest lane fills the register.
    pub lanes: u32,
    /// How the remainder is covered.
    pub tail: Tail,
    /// Independent accumulators per reduction; 1 when nothing is interleaved.
    pub accumulators: u32,
    /// Whether a single-vector loop follows the interleaved one.
    pub cleanup: Cleanup,
    /// The additions that fuse.
    pub fused: Vec<FusedMultiplyAdd>,
    /// The guards to restate.
    pub guards: Guards,
    /// The plain-element accesses whose lane index does not wrap.
    pub exact: Vec<ExactIndex>,
    /// Which nodes hold a mask: the caller builds those as masks, not as
    /// values of their lane. Read through [`Plan::is_mask`] and
    /// [`Plan::masks_computed`].
    masks: Masks,
}

impl Plan {
    /// Whether the node `id` holds a mask; `false` for an id that names
    /// nothing.
    #[must_use]
    pub fn is_mask(&self, id: ExprId) -> bool {
        self.masks.holds(id)
    }

    /// How many masks the vector loop computes: one per comparison, join and
    /// negation. A read of a named mask computes nothing.
    #[must_use]
    pub fn masks_computed(&self) -> usize {
        self.masks.computed()
    }

    /// What is proven about the index of the access at `offset` of `buffer`;
    /// `None` when nothing is, and the sum keeps the language's wrapping.
    pub fn index_wrap(&self, buffer: BufferId, offset: i64) -> Option<IndexWrap> {
        self.exact
            .iter()
            .find(|exact| exact.buffer == buffer && exact.offset == offset)
            .map(|exact| exact.wrap)
    }

    /// The fused form of the addition `add`, when it fuses.
    pub fn fusion_of(&self, add: ExprId) -> Option<&FusedMultiplyAdd> {
        self.fused.iter().find(|fusion| fusion.add == add)
    }

    /// Iterations one trip of the interleaved loop covers.
    pub fn chunk(&self) -> u64 {
        chunk_iterations(self.lanes, self.accumulators)
    }
}

/// The engine's answer: build this, or leave the loop as it is.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The loop vectorises as planned.
    Vectorise(Plan),
    /// The loop stays scalar, for this reason.
    Refuse(Refusal),
}

/// The plan for a loop whose checks passed.
pub(in crate::vectorize) fn decide(
    loop_: &Loop,
    target: &Target,
    facts: Facts,
) -> Result<Plan, Refusal> {
    if facts.widest_lane_bits == 0 {
        return Err(Refusal::MalformedDescription);
    }

    let trip = loop_.trip;
    let lanes = trip
        .widest_lanes(target, facts.widest_lane_bits)
        .ok_or(Refusal::TripCountBelowVectorFloor)?;
    let start = facts.guard_start(loop_.start)?;
    let tail = trip.tail_after(lanes, facts.replay_in(loop_));

    let accumulators = match facts.reduces {
        true => trip.accumulators_filled(lanes, target.max_accumulators),
        false => 1,
    };

    let exact = facts
        .covered
        .iter()
        .filter_map(|covered| {
            loop_.index_wrap_at(covered.offset).map(|wrap| ExactIndex {
                buffer: covered.buffer,
                offset: covered.offset,
                wrap,
            })
        })
        .collect();
    Ok(Plan {
        lanes,
        tail,
        accumulators,
        cleanup: trip.cleanup_after(lanes, accumulators),
        fused: facts.fused,
        guards: Guards {
            start,
            accesses: facts.owed,
        },
        exact,
        masks: facts.masks,
    })
}

/// Iterations one trip of a loop of `accumulators` chains of `lanes` covers.
fn chunk_iterations(lanes: u32, accumulators: u32) -> u64 {
    u64::from(lanes) * u64::from(accumulators)
}

impl Trip {
    /// The widest lane count, from the widest register down, this trip count
    /// fills.
    ///
    /// Taking the widest register unconditionally would lose loops: twelve
    /// iterations fill eight 32-bit lanes but not sixteen, so a wide host would
    /// refuse what a narrow one vectorises.
    fn widest_lanes(self, target: &Target, widest_lane_bits: u32) -> Option<u32> {
        let mut bits = target.widest_register_bits;

        loop {
            let lanes = bits / widest_lane_bits;
            if lanes >= 2 && self.pays_for(lanes, target.min_trip_count) {
                return Some(lanes);
            }

            if bits <= target.narrowest_register_bits {
                return None;
            }
            bits /= 2;
        }
    }

    /// A constant trip count below the floor, or below one vector, costs more
    /// in the vector loop and its remainder than it saves; a runtime one is
    /// always worth trying, since the remainder absorbs a small count.
    fn pays_for(self, lanes: u32, floor: u64) -> bool {
        match self {
            Trip::Runtime => true,
            Trip::Constant(count) => {
                !TripEvidence::Exact(count).is_below_floor(floor) && count >= u64::from(lanes)
            }
        }
    }

    /// What runs the iterations the vector loop leaves.
    fn tail_after(self, lanes: u32, replay: Replay) -> Tail {
        let entry = match self {
            Trip::Constant(count) if count > 0 && count % u64::from(lanes) == 0 => {
                return Tail::Empty;
            }
            Trip::Constant(_) => OverlapEntry::Always,
            Trip::Runtime => OverlapEntry::WhenRoom,
        };

        match replay {
            Replay::Allowed => Tail::Overlap(entry),
            Replay::Forbidden => Tail::Scalar,
        }
    }

    /// The most accumulators, a power of two no greater than `most`, that this
    /// trip count still fills.
    fn accumulators_filled(self, lanes: u32, most: u32) -> u32 {
        let mut accumulators = most.max(1);
        while accumulators > 1 && !self.fills_chunk(lanes, accumulators) {
            accumulators /= 2;
        }
        accumulators
    }

    fn fills_chunk(self, lanes: u32, accumulators: u32) -> bool {
        match self {
            Trip::Runtime => true,
            Trip::Constant(count) => count >= chunk_iterations(lanes, accumulators),
        }
    }

    /// Whether a one-vector loop must run what the interleaved loop leaves.
    fn cleanup_after(self, lanes: u32, accumulators: u32) -> Cleanup {
        if accumulators <= 1 {
            return Cleanup::Unneeded;
        }

        match self {
            Trip::Constant(count) if count % chunk_iterations(lanes, accumulators) == 0 => {
                Cleanup::Unneeded
            }
            Trip::Constant(_) | Trip::Runtime => Cleanup::Needed,
        }
    }
}

impl Facts {
    /// The literal start the guards are written against.
    ///
    /// A guard bounds the span from above, so every guarded index must already
    /// be non-negative at the first iteration: the start is a literal and no
    /// offset takes it below zero.
    fn guard_start(&self, start: Start) -> Result<i64, Refusal> {
        if self.owed.is_empty() {
            return Ok(0);
        }

        let Start::Literal(first) = start else {
            return Err(Refusal::StartNotNonNegativeLiteral);
        };

        let lowest = self.owed.iter().map(|owed| owed.offset).min().unwrap_or(0);
        match first.checked_add(lowest) {
            Some(index) if first >= 0 && index >= 0 => Ok(first),
            Some(_) | None => Err(Refusal::StartNotNonNegativeLiteral),
        }
    }

    /// Replaying iterations of `loop_` is sound only when running one twice
    /// leaves the same state: the body stores and reduces nothing it also
    /// reads.
    fn replay_in(&self, loop_: &Loop) -> Replay {
        let stores_what_it_reads = self.stored.iter().any(|stored| {
            self.loaded
                .iter()
                .any(|loaded| loop_.may_alias(*stored, *loaded))
        });
        let sound =
            loop_.residual == Residual::MayOverlap && !self.reduces && !stores_what_it_reads;
        match sound {
            true => Replay::Allowed,
            false => Replay::Forbidden,
        }
    }
}

/// Whether the final vector may replay iterations the vectors before it ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Replay {
    /// Running an iteration twice leaves the same state.
    Allowed,
    /// Each iteration must run exactly once.
    Forbidden,
}
