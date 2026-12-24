//! Control flow within one body: the ordinary edges, and the exceptional ones.
//!
//! - [`descent`] — the one HIR body → control-flow-graph descent, generic over
//!   the payload a caller hangs on each node. The kernel owns the graph and the
//!   loop-frame discipline ([`axle_sema_kernel::graph`]); what lives here is the
//!   translation R-09 keeps on the Axle side, so the language is read into a
//!   CFG once instead of once per analysis.
//! - [`loop_parts`] — the test, body and update of one loop and the order the
//!   language runs them in, which every flow walker reads instead of deciding.
//! - [`unwind`] — which HIR expressions carry an unwind edge, and the one
//!   accessor pair for the cleanups they replay. Three passes touch that list —
//!   drop insertion writes it, machine lowering redirects the reads inside it onto
//!   frame fields, thread locality stamps the atomicity of what it holds — and
//!   none may cover a shorter list than the others.

pub mod descent;
pub mod loop_parts;
pub mod unwind;
