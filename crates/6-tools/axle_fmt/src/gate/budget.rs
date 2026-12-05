//! The cost a format request may spend.
//!
//! An editor formats on every save and must not hang on a generated
//! multi-megabyte file; the budget turns "too big" and "too slow" into
//! refusals the caller can show instead of a stalled thread.
//!
//! Entry: the request's source and the clock. Exit: `Ok` while inside the
//! budget, [`BudgetExceeded`] once outside. The deadline is checked between
//! pipeline stages, never inside one, so a stage that has started finishes.

use std::fmt::{self, Display, Formatter};
use std::time::Instant;

/// Largest source, in bytes, a default budget accepts.
pub const DEFAULT_MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

/// What one format request may spend.
#[derive(Debug, Clone, Copy)]
pub struct FormatBudget {
    /// Largest source the request accepts, in bytes.
    pub max_source_bytes: usize,
    /// When the request must have finished; `None` is no time limit.
    pub deadline: Option<Instant>,
}

impl Default for FormatBudget {
    fn default() -> Self {
        FormatBudget {
            max_source_bytes: DEFAULT_MAX_SOURCE_BYTES,
            deadline: None,
        }
    }
}

/// Which limit a request crossed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetExceeded {
    /// The source is larger than the budget allows.
    Source {
        /// The source's size in bytes.
        bytes: usize,
        /// The budget's limit in bytes.
        limit: usize,
    },
    /// The deadline passed before the request finished.
    Time,
}

impl Display for BudgetExceeded {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            BudgetExceeded::Source { bytes, limit } => {
                write!(
                    f,
                    "source is {bytes} bytes, over the {limit}-byte format limit"
                )
            }
            BudgetExceeded::Time => write!(f, "formatting ran past its deadline"),
        }
    }
}

impl FormatBudget {
    /// Refuse a source larger than the budget allows.
    pub fn admit(&self, source: &str) -> Result<(), BudgetExceeded> {
        match source.len() > self.max_source_bytes {
            true => Err(BudgetExceeded::Source {
                bytes: source.len(),
                limit: self.max_source_bytes,
            }),
            false => Ok(()),
        }
    }

    /// Refuse to start another stage once the deadline has passed.
    pub fn check_time(&self) -> Result<(), BudgetExceeded> {
        match self.deadline {
            Some(deadline) if Instant::now() >= deadline => Err(BudgetExceeded::Time),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_admit_refuses_a_source_over_the_limit() {
        let budget = FormatBudget {
            max_source_bytes: 4,
            deadline: None,
        };
        assert!(budget.admit("abcd").is_ok());
        assert_eq!(
            budget.admit("abcde"),
            Err(BudgetExceeded::Source { bytes: 5, limit: 4 })
        );
    }

    #[test]
    fn test_check_time_refuses_after_the_deadline() {
        let expired = FormatBudget {
            deadline: Some(Instant::now()),
            ..FormatBudget::default()
        };
        assert_eq!(expired.check_time(), Err(BudgetExceeded::Time));
        assert!(FormatBudget::default().check_time().is_ok());
    }
}
