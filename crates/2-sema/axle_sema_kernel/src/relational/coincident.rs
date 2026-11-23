//! The refusal every transfer shares when its result is stored over its own
//! operand (`i = 2·i + 1`, `i = (i - 1) / 2`).
//!
//! The edges such a transfer would store relate the new value to the old one
//! under a single key: a self-edge, and a negative one (`x − x ≤ −1`) makes the
//! store contradictory, which then proves every bound. The check is written once
//! here, and each transfer converts the refusal into its own verdict.

use crate::relational::{Gate, ScaleOutcome};

/// The result key and the operand key of a transfer are the same key.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CoincidentKeys;

impl CoincidentKeys {
    /// `Ok` when `target` and `operand` are different keys, which is the only
    /// case where a difference between them says anything.
    pub fn check(target: u32, operand: u32) -> Result<(), CoincidentKeys> {
        match target == operand {
            true => Err(CoincidentKeys),
            false => Ok(()),
        }
    }
}

impl From<CoincidentKeys> for Gate {
    fn from(CoincidentKeys: CoincidentKeys) -> Gate {
        Gate::TargetIsOperand
    }
}

impl From<CoincidentKeys> for ScaleOutcome {
    fn from(CoincidentKeys: CoincidentKeys) -> ScaleOutcome {
        ScaleOutcome::TargetIsOperand
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: u32 = 3;
    const OTHER: u32 = 4;

    #[test]
    fn test_check_of_distinct_keys_is_ok() {
        assert_eq!(CoincidentKeys::check(KEY, OTHER), Ok(()));
    }

    #[test]
    fn test_check_of_one_key_twice_refuses_and_converts_to_each_verdict() {
        let refusal = CoincidentKeys::check(KEY, KEY).expect_err("one key is not two");
        assert_eq!(Gate::from(refusal), Gate::TargetIsOperand);
        assert_eq!(ScaleOutcome::from(refusal), ScaleOutcome::TargetIsOperand);
    }
}
