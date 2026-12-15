//! The decision journal's words for one attempt on a loop.
//!
//! Entry: the plan the engine returned, or the refusal it gave. Exit: a
//! [`Detail`] that is plain data until the journal asks for its words, so a run
//! that records nothing formats nothing — the same attempt is made by the
//! multiversion probe for every loop of every function.

use std::fmt;

use axle_sema_kernel::vectorize::{Plan, Tail};

/// What the plan decided about one loop, kept as numbers.
#[derive(Clone, Copy, Debug)]
pub(super) struct Account {
    /// Lanes in every vector of the loop.
    lanes: u32,
    /// How the iterations after the last full vector are covered.
    tail: Tail,
    /// Independent accumulators per reduction.
    accumulators: u32,
    /// Additions that fuse with their product.
    fusions: usize,
    /// Masks the vector loop computes.
    masks: usize,
}

impl Account {
    /// The account of `plan`.
    pub(super) fn of(plan: &Plan) -> Self {
        Self {
            lanes: plan.lanes,
            tail: plan.tail,
            accumulators: plan.accumulators,
            fusions: plan.fused.len(),
            masks: plan.masks_computed(),
        }
    }
}

impl fmt::Display for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let remainder = match self.tail {
            Tail::Empty => "no remainder",
            Tail::Scalar => "a scalar residual",
            Tail::Overlap(_) => "an overlapping final vector",
        };
        write!(
            f,
            "rewritten into a vector main loop of {} lanes with {remainder}",
            self.lanes
        )?;

        if self.accumulators > 1 {
            write!(
                f,
                ", its reduction split across {} accumulators",
                self.accumulators
            )?;
        }

        if self.fusions > 0 {
            f.write_str(", its multiply-adds fused")?;
        }

        match self.masks {
            0 => Ok(()),
            1 => f.write_str(", its conditions computed as 1 mask"),
            masks => write!(f, ", its conditions computed as {masks} masks"),
        }
    }
}

/// What the journal says of an attempt, worded only on demand.
#[derive(Clone, Copy, Debug)]
pub(super) enum Detail {
    /// The loop was rewritten as the account says.
    Rewritten(Account),
    /// The loop stayed scalar, for this reason.
    Refused(&'static str),
}

impl Detail {
    /// The words the journal files.
    pub(super) fn words(self) -> String {
        match self {
            Detail::Rewritten(account) => account.to_string(),
            Detail::Refused(reason) => reason.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_kernel::vectorize::OverlapEntry;

    use super::*;

    const LANES: u32 = 8;
    const MANY_MASKS: usize = 3;
    const SPLIT_ACCUMULATORS: u32 = 4;

    fn plain() -> Account {
        Account {
            lanes: LANES,
            tail: Tail::Scalar,
            accumulators: 1,
            fusions: 0,
            masks: 0,
        }
    }

    #[test]
    fn test_account_names_the_lanes_and_how_the_remainder_is_covered() {
        let covered = [
            (Tail::Empty, "no remainder"),
            (Tail::Scalar, "a scalar residual"),
            (
                Tail::Overlap(OverlapEntry::Always),
                "an overlapping final vector",
            ),
        ];
        for (tail, words) in covered {
            let account = Account { tail, ..plain() };
            assert_eq!(
                account.to_string(),
                format!("rewritten into a vector main loop of {LANES} lanes with {words}")
            );
        }
    }

    #[test]
    fn test_account_names_what_else_the_plan_decided() {
        let account = Account {
            accumulators: SPLIT_ACCUMULATORS,
            fusions: 1,
            ..plain()
        };
        let words = account.to_string();
        let expected = format!("split across {SPLIT_ACCUMULATORS} accumulators");
        assert!(words.contains(&expected), "{words}");
        assert!(words.contains("multiply-adds fused"), "{words}");
        assert!(!words.contains("mask"), "{words}");
    }

    #[test]
    fn test_account_counts_masks_in_the_singular_and_the_plural() {
        let one = Account {
            masks: 1,
            ..plain()
        }
        .to_string();
        let many = Account {
            masks: MANY_MASKS,
            ..plain()
        }
        .to_string();
        assert!(one.ends_with("computed as 1 mask"), "{one}");
        let expected = format!("computed as {MANY_MASKS} masks");
        assert!(many.ends_with(&expected), "{many}");
    }

    #[test]
    fn test_detail_a_refusal_is_its_own_words() {
        let reason = "a bound is not a literal";
        assert_eq!(Detail::Refused(reason).words(), reason);
        assert!(Detail::Rewritten(plain())
            .words()
            .starts_with("rewritten into"));
    }
}
