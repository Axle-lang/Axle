//! The turn cap of a loop's cycle, and the verdict of walking it: a fixpoint
//! over a loop header that either settles or is refused as a value.
//!
//! Three ownership walks iterate a loop's body until the state at its header
//! stops changing. A cap that cut the ascent short and kept the state it
//! reached would hand a **may**-analysis a truncated ascent, which
//! under-approximates what it joins up; the door instead answers
//! [`CycleVerdict::Unsettled`] and gives the caller back the entry state it
//! started from, so the refusal is the caller's to act on and nothing was
//! changed by it.
//!
//! The cap is not a guess: [`TurnBound::for_ascent`] takes the number of strict
//! steps the header state can climb, argued by the caller from the lattice's
//! height and the size of the body, so a settled run never meets it and a
//! refusal means the argument was wrong, not that the loop was long.

use super::iterate_to_fixpoint;

/// Turns the walk spends past the last change: the one that finds nothing moved.
const CONFIRMING_TURNS: u32 = 1;

/// The most turns a loop cycle may be walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnBound {
    turns: u32,
}

impl TurnBound {
    /// A bound for a header state that climbs at most `ascent_steps` strict
    /// steps: each turn that is not the last changes it, and one more turn
    /// confirms it. Saturating, so an enormous count still yields a bound.
    pub fn for_ascent(ascent_steps: usize) -> Self {
        let steps = u32::try_from(ascent_steps).unwrap_or(u32::MAX);
        TurnBound {
            turns: steps.saturating_add(CONFIRMING_TURNS),
        }
    }

    /// The number of turns the bound allows.
    pub fn turns(self) -> u32 {
        self.turns
    }
}

/// A walk that ran out of turns before its header state stopped changing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsettled<S> {
    /// The state the walk started from, untouched: what a refusal falls back to.
    pub entry: S,
    /// The state the last turn reached. A truncated ascent, never a fixpoint:
    /// it is there to be named in a refusal, not to be read as an answer.
    pub last: S,
    /// How many turns were walked.
    pub turns: u32,
}

/// What walking a loop cycle came to.
#[must_use = "an unsettled cycle is a refusal; dropping it keeps a truncated ascent"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CycleVerdict<S> {
    /// A turn left the header state unchanged: this is the fixpoint.
    Settled(S),
    /// The bound was exhausted first.
    Unsettled(Unsettled<S>),
}

/// Walks `step` from `entry` until the header state stops changing, at most
/// `bound` turns.
///
/// Total: every input has an answer. A step that never settles is
/// [`CycleVerdict::Unsettled`], and that answer carries the unmodified `entry`.
/// `step` may have side effects (diagnostics); it runs once per turn walked.
pub fn settle_loop_cycle<S, F>(entry: S, bound: TurnBound, step: F) -> CycleVerdict<S>
where
    S: PartialEq + Clone,
    F: FnMut(&S) -> S,
{
    let kept = entry.clone();
    let run = iterate_to_fixpoint(entry, bound.turns(), step);
    let turns = run.iterations;
    match run.converged {
        true => CycleVerdict::Settled(run.widened()),
        false => CycleVerdict::Unsettled(Unsettled {
            entry: kept,
            last: run.widened(),
            turns,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CEILING: u32 = 3;

    /// Climbs one step per turn up to `CEILING`, then stays.
    fn climb(state: &u32) -> u32 {
        (*state + 1).min(CEILING)
    }

    #[test]
    fn test_settle_loop_cycle_an_ascent_within_the_bound_settles() {
        let verdict = settle_loop_cycle(0, TurnBound::for_ascent(CEILING as usize), climb);
        assert_eq!(verdict, CycleVerdict::Settled(CEILING));
    }

    #[test]
    fn test_settle_loop_cycle_an_ascent_past_the_bound_is_refused() {
        let verdict = settle_loop_cycle(0, TurnBound::for_ascent(1), climb);
        assert_eq!(
            verdict,
            CycleVerdict::Unsettled(Unsettled {
                entry: 0,
                last: 2,
                turns: 2,
            })
        );
    }

    #[test]
    fn test_settle_loop_cycle_a_step_that_never_settles_is_refused_with_its_entry() {
        let mut walked = 0;
        let verdict = settle_loop_cycle(7_u32, TurnBound::for_ascent(4), |state| {
            walked += 1;
            state + 1
        });
        match verdict {
            CycleVerdict::Unsettled(unsettled) => {
                assert_eq!(unsettled.entry, 7, "the refusal hands the input back whole");
                assert_eq!(unsettled.turns, walked);
            }
            CycleVerdict::Settled(state) => panic!("settled at {state}"),
        }
    }

    #[test]
    fn test_settle_loop_cycle_a_state_that_is_already_stable_takes_one_turn() {
        let mut walked = 0;
        let verdict = settle_loop_cycle(CEILING, TurnBound::for_ascent(0), |state| {
            walked += 1;
            climb(state)
        });
        assert_eq!(verdict, CycleVerdict::Settled(CEILING));
        assert_eq!(walked, 1);
    }

    #[test]
    fn test_turn_bound_saturates_instead_of_wrapping() {
        assert_eq!(TurnBound::for_ascent(usize::MAX).turns(), u32::MAX);
    }
}
