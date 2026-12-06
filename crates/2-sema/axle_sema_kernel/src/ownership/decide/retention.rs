//! What a function keeps of an input, and its least fixpoint over a call
//! graph.
//!
//! The solve starts from "every function contains its inputs" and only ever
//! moves a verdict toward `Kept` or `Unread`: a function that hands its input to
//! a callee that parks it parks it too. Starting optimistic is what makes a
//! cycle in a base chain answer `Contained` — a pessimistic start would let two
//! functions justify each other's `Kept` with nothing parking anything.
//!
//! Verdicts only climb a three-step severity order whatever the walk answers
//! (a round keeps the worse of the old verdict and the new one, and the first
//! place an input was found kept), so each function moves at most twice and
//! the moving rounds fit the round cap. [`Unconverged`] is the cap's refusal
//! value: no walk can make the solve return it.

use std::collections::BTreeMap;

/// Where an input is kept when a function does not contain it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeptAt {
    /// Stored away into storage that outlives the call: a field, an element, a
    /// global or a container slot. The walks do not tell these apart, and no
    /// reader asks which.
    Field,
    /// Captured by a closure.
    Closure,
    /// Handed to a launched task.
    Launch,
    /// Returned to the caller.
    Returned,
    /// Carried by a raised exception.
    Thrown,
    /// Passed to a callee that keeps it.
    Callee,
    /// Reached a position the caller's walk does not model, which it reads as
    /// keeping the input rather than guess that it does not.
    Unmodelled,
}

/// What a function does with one of its inputs (receiver or argument).
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Retention {
    /// The input does not outlive the call.
    Contained,
    /// The input is kept somewhere that outlives the call.
    Kept {
        /// Where it is kept.
        at: KeptAt,
    },
    /// The function could not be read, so nothing is claimed about the input.
    Unread,
}

/// A function no solve has answered for claims nothing about its input.
impl Default for Retention {
    fn default() -> Self {
        Retention::Unread
    }
}

impl Retention {
    /// Position in the severity order a solve climbs: contained, unread, kept.
    fn severity(self) -> u8 {
        match self {
            Retention::Contained => 0,
            Retention::Unread => 1,
            Retention::Kept { .. } => 2,
        }
    }

    /// The worse of two verdicts; on a tie the first is kept, so the place an
    /// input was first found parked is the one reported.
    pub fn worst(self, other: Retention) -> Retention {
        match other.severity() > self.severity() {
            true => other,
            false => self,
        }
    }
}

/// The caller's reading of one function body.
///
/// The kernel runs the fixpoint; this is the only thing it asks of the caller.
pub trait CaptureWalk<F: Ord + Clone> {
    /// What `function` does with its input, given what the solve currently
    /// believes of every function (`current`), a function outside the solve
    /// answering [`Retention::Unread`].
    fn capture(&self, function: &F, current: &RetentionTable<F>) -> Retention;
}

/// A walk that kept changing verdicts past the round bound. Unreachable: every
/// round only climbs (see the module doc), so a caller may hold convergence as
/// an invariant.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unconverged {
    /// Rounds run before giving up.
    pub rounds: usize,
}

/// One [`Retention`] per function, solved as the least fixpoint of the severity climb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionTable<F: Ord> {
    verdicts: BTreeMap<F, Retention>,
}

impl<F: Ord + Clone> RetentionTable<F> {
    /// Solve `functions` under `walk`.
    pub fn solve<W: CaptureWalk<F>>(
        functions: impl IntoIterator<Item = F>,
        walk: &W,
    ) -> Result<Self, Unconverged> {
        let mut table = RetentionTable {
            verdicts: functions
                .into_iter()
                .map(|function| (function, Retention::Contained))
                .collect(),
        };
        let round_cap = table.verdicts.len().saturating_mul(2).saturating_add(2);
        for _ in 0..round_cap {
            if !table.run_round(walk) {
                return Ok(table);
            }
        }
        Err(Unconverged { rounds: round_cap })
    }

    /// What `function` does with its input; a function outside the solve is
    /// [`Retention::Unread`], which is a value rather than a guess.
    pub fn get(&self, function: &F) -> Retention {
        self.verdicts
            .get(function)
            .copied()
            .unwrap_or(Retention::Unread)
    }

    /// Every solved function and its verdict, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&F, Retention)> {
        self.verdicts
            .iter()
            .map(|(function, retention)| (function, *retention))
    }

    /// One pass over every function; `true` when a verdict moved.
    fn run_round<W: CaptureWalk<F>>(&mut self, walk: &W) -> bool {
        let functions: Vec<F> = self.verdicts.keys().cloned().collect();
        let mut moved = false;
        for function in functions {
            let before = self.get(&function);
            let after = before.worst(walk.capture(&function, self));
            if after != before {
                self.verdicts.insert(function, after);
                moved = true;
            }
        }
        moved
    }
}
