//! Condition decomposition for the relational bounds pass — the *policy* layer
//! that reads an HIR comparison and decides which difference constraint it
//! proves. It sits on top of the term vocabulary ([`super::terms`]): it maps an
//! operand to an affine `term + offset`, threads `&&` / `||` / `!` by their
//! truth tables, and folds a comparison into keyed `(DiffKey, MaxBound)` edges.
//!
//! Nothing here stamps HIR or touches the kernel state; it only produces the
//! seed edges the CFG walk ([`crate::hir_analyses::relational::graph::cfg`]) attaches to nodes. Every shape it
//! cannot turn into a sound `≤` bound contributes nothing — never a wrong edge.
//!
//! Wiring only; each file holds one responsibility:
//! - `operands` — the operand recognisers (affine / quotient / product /
//!   selection) and the term vocabulary they name;
//! - `extremum` — the signed `min` / `max` call, bounded by its operands;
//! - `conditions` — the boolean threading (`&&` / `||` / `!`) and the
//!   comparison-to-edge folding.

mod conditions;
mod extremum;
mod operands;

pub(crate) use conditions::{decompose, to_edge, GuardOutcome};
pub(crate) use extremum::ExtremumCall;
pub(crate) use operands::{
    is_self, len_term_of, mask_operands, operand_affine, operand_term, peel_widening_int_cast,
    place_of, product_operand, quotient_operand, selection_operands, self_field, term_binding,
    Selection,
};
