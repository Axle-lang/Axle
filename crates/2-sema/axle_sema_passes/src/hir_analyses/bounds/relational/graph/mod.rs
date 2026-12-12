//! Building the per-function constraint CFG — structured HIR in, difference
//! edges out.
//!
//! [`cfg`] walks a body's shape once and wires the block graph; [`extract`] reads
//! a shape off an expression, [`field_barrier`] asks whether a subtree could
//! rebind a `self` field unseen (with [`parking_callees`] naming the calls that
//! let another task run), [`seed`] appends what an assignment proves, and
//! [`record`] is the index access the solver will later try to discharge.
//! [`cfg_types`] is the payload a node carries into that solve — data only, no
//! walk logic of its own.

pub(crate) mod cfg;
pub(crate) mod cfg_types;
pub(crate) mod extract;
pub(crate) mod field_barrier;
pub(crate) mod parking_callees;
pub(crate) mod record;
pub(crate) mod seed;
