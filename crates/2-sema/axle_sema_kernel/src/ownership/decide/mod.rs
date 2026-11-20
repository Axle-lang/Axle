//! The decision layer above the ownership ledger: property facts in, one
//! verdict per site out, and a refusal where no rule claims the site.
//!
//! # Role in the pipeline
//!
//! [`ledger`](super::ledger) bounds releases per backing, [`backing`](super::backing)
//! names the storage, [`exits`](super::exits) says where. None of them decides
//! *who owes* a release when the facts come from several analyses. This module
//! is that decision, written once:
//!
//! * [`retention`] — what a function does with an input it is handed
//!   ([`Retention`]), and the greatest fixpoint of that answer over a call
//!   graph ([`RetentionTable`]). The kernel owns the fixpoint; the caller owns
//!   the walk that reads one body ([`CaptureWalk`]).
//! * [`result_alias`] — which input a function's result may name
//!   ([`ResultAlias`]), solved over a call graph from the return sources the
//!   caller states ([`ResultAliasTable`]).
//! * [`release`] — who owes the release of one allocation ([`ReleaseOwner`]).
//!   No variant means "nobody": a site no rule claims is
//!   [`ReleaseOwner::Unproven`], a refusal a verifier rejects.
//! * [`facts`] and [`rules`] — the property facts a caller states about a site
//!   ([`SiteFacts`]) and the pure, total function that turns them into a
//!   [`Decision`] ([`decide`]).
//! * [`table`] — one decision per site, a second filing refused
//!   ([`DecisionTable`]), and the floor as a [`Closed`](super::Closed) value.
//! * [`field_table`] — one verdict per field a holder owes a release of
//!   ([`FieldDecisions`]), for the payloads no allocation or store site names.
//! * [`claims`] — the field-teardown claims of two solves, compared in both
//!   directions ([`FieldClaims`]).
//!
//! Entry: facts stated as properties (fresh storage, escape, departures), never
//! as the spelling of a node. Exit: every input answers; a refusal is a value
//! and changes nothing.
//!
//! Language-agnostic (L0, R-09): site, function, class, flag and join keys are
//! caller generics. Nothing here names an Axle type.

pub mod claims;
pub mod facts;
pub mod field_table;
pub mod release;
pub mod result_alias;
pub mod retention;
pub mod rules;
pub mod table;
#[cfg(test)]
mod tests;

pub use claims::{FieldClaim, FieldClaimCheck, FieldClaims};
pub use facts::{
    ConstructorRaising, Departure, DepartureKind, DepartureReach, Departures, Escape, SiteFacts,
};
pub use field_table::{FieldDecisions, FieldOwner, FieldScope, FieldSite};
pub use release::{Decision, LeakReason, ReclaimingTier, Refusal, ReleaseOwner, UnwindOwner};
pub use result_alias::{ResultAlias, ResultAliasTable, ReturnShape, ReturnSource};
pub use retention::{CaptureWalk, KeptAt, Retention, RetentionTable, Unconverged};
pub use rules::{decide, decide_unwind};
pub use table::{DecisionTable, Filed};
