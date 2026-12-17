//! What the engine answers: the plan with every choice it made, the refusal
//! naming the one reason, the evidence that says a trip count is too short, and
//! what the plan may claim about the addition that forms a lane index.
//!
//! Entry: the facts [`crate::vectorize`]'s legality pass established. Exit: a
//! [`plan::Plan`] or a [`refusal::Refusal`], never a panic.

mod exact;
pub mod floor;
pub mod plan;
pub mod refusal;
