//! Class invariants — deriving them, proving them, and spending them.
//!
//! [`invariant`] infers the candidate relations a class keeps across its
//! methods and verifies them by assume-guarantee; [`invariant_solve`] is the
//! dataflow plumbing those tiers share; [`static_lengths`] states the lengths a
//! class's types fix.
//!
//! Two gates decide which methods the fixpoint may trust: [`external_write`]
//! names the stores it never modelled and [`field_mutation`] the per-method
//! field writes it reads; [`literal_writes`] lets an edge outlive a method the
//! solver cannot model when that method only stores literals the edge admits.
//!
//! [`class_invariant`] publishes the survivors onto the program; [`place_inv`]
//! and [`consume`] seed a method's own dataflow with them, which is what drops
//! a container's field-rooted check.
//!
//! [`invariant`]'s own exports are re-exported here so the folder owns the name
//! `relational::invariant`: a sibling asking for the edge type or the
//! orchestrator names it through this module, not the inner file.

mod class_derivation;
pub(crate) mod class_invariant;
pub(crate) mod consume;
mod edge_fields;
pub(crate) mod external_write;
pub(crate) mod field_mutation;
// The folder owns `relational::invariant`; the inner file keeps the name so the
// re-export below and a direct path both resolve.
#[allow(clippy::module_inception)]
pub(crate) mod invariant;
pub(crate) mod invariant_solve;
pub(crate) mod literal_writes;
pub(crate) mod place_inv;
pub(crate) mod static_lengths;
mod template_instances;
mod verify;

pub(crate) use invariant::{class_invariants, HelperPreconditions, InvEdge, Refusal};
