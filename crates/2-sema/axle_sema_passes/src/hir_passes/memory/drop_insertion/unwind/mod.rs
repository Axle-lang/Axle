//! Unwind edges: which `try` receives a raised class, the cleanups each raising site
//! replays, and the cleanups a `try` withholds from its raising sites.
//!
//! Entry: the walk's collected snapshots. Exit: each raising node carries a
//! `CleanupSetId` interned per function, plus the withheld list for a call inside a
//! `try`.

pub(super) mod unwind_reach;
pub(super) mod unwind_stamp;
pub(super) mod unwind_withheld;
