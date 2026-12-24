//! Where a body stops: every wait is brought to the head of a statement, then the
//! body is cut there.
//!
//! [`normalize`] hoists a wait out of the expression around it, in the order the
//! operands run ([`operand_order`]); [`extract`] names the one a statement holds;
//! [`waiting_loops`] opens the loops that wait, [`waiting_choices`] the choices,
//! and [`segments`] cuts.

pub(super) mod extract;
pub(super) mod normalize;
pub(super) mod operand_order;
pub(super) mod segments;
pub(super) mod waiting_choices;
pub(super) mod waiting_loops;
