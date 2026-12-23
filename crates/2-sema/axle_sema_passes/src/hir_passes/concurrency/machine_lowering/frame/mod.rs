//! The heap frame a machine keeps between two resumes: its layout, the body
//! rewritten to read it, and what each slot still owes when the machine is over.
//!
//! [`layout`] places the slots and [`rewrite`] redirects every read and write.
//! The rest decides who releases a slot: a value that leaves the frame nulls it
//! ([`release_nulling`], [`departure_hoist`]), so the frame's own teardown finds
//! nothing to free twice.

pub(super) mod departure_hoist;
pub(super) mod flag_classes;
pub(super) mod layout;
pub(super) mod rebound_strings;
pub(super) mod release;
pub(super) mod release_nulling;
pub(super) mod rewrite;
