//! Class invariants — deriving them, proving them, and spending them.
//!
//! [`invariant`] infers the candidate relations a class keeps across its methods
//! and verifies them by assume-guarantee; [`invariant_solve`] is the dataflow
//! plumbing those tiers share. Two gates decide which methods the fixpoint may
//! trust: [`external_write`] names the stores it never modelled and
//! [`field_mutation`] the per-method field writes it reads. [`class_invariant`]
//! publishes the survivors onto the program; [`place_inv`] and [`consume`] seed a
//! method's own dataflow with them, which is what drops a container's field-rooted
//! check.
//!
//! [`invariant`]'s own exports are re-exported here because the folder, not the
//! file, now owns the name `relational::invariant`: a sibling module asking for
//! the edge type or the orchestrator writes the same flat path it wrote when the
//! two were declared side by side.

pub(crate) mod class_invariant;
pub(crate) mod consume;
pub(crate) mod external_write;
pub(crate) mod field_mutation;
// The folder, not the file, owns the name `relational::invariant` — a sibling
// asking for the edge type writes the flat path it wrote when the two were
// declared side by side.
#[allow(clippy::module_inception)]
pub(crate) mod invariant;
pub(crate) mod invariant_solve;
pub(crate) mod place_inv;

pub(crate) use invariant::{class_invariants, HelperPreconditions, InvEdge, Refusal};
