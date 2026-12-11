//! The release ledger's vocabulary and its bookkeeping: what is filed against a
//! backing, why a name is withheld, in which order a batch releases, and which block
//! a cleanup frame is.
//!
//! Entry: the walker files a claim, a withholding or a scope frame. Exit: a second
//! filing against one backing is refused rather than created, so a cleanup emitted at
//! scope exit is the only release that backing gets.

pub(super) mod acquisition;
pub(super) mod rearm;
pub(super) mod release;
pub(super) mod release_audit;
pub(super) mod release_order;
pub(super) mod scope;
pub(super) mod withheld;
