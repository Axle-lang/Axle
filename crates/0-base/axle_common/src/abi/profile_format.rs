//! The profile dump's wire marker.
//!
//! The runtime writes the first line of its dump and `axle_cli`'s reader refuses
//! a file that does not start with it, so a format change has to move both ends
//! at once; one constant is how they cannot drift.

/// First line of a profile dump: the format name and its version.
pub const HEADER: &str = "# axle-profile 1";
