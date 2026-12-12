//! The loop statements: their one classification, whether an inclusive
//! range's last step stays inside the counter type, and the once-per-loop check
//! that stands in for per-iteration bounds guards.

pub mod bounds_precheck;
pub mod inclusive_step;
pub mod loops;
