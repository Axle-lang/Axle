//! Internal-invariant diagnostics — surfaced when a compiler stage
//! observes state that an earlier pass should have prepared. They
//! route through the normal diagnostic channel so a tooling change
//! that skips a pass shows up as a real error instead of a process
//! abort.
//!
//! `wrong_argument_count` (E0006, user-facing) used to live here too;
//! audit `AUDIT_MAINTENANCE_AXLE_v2.md` §3.6 / §6.3 moved it to
//! `error/msg/access.rs` next to the other call-site diagnostics.
//! `internal.rs` is now strictly compiler-bug territory.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        pre_pass_missing(what: &str) = E0001,
        "internal: pre-registration pass did not register {what}; \
         this is a compiler bug — please report it"
    );

    def_error!(
        internal_invariant(what: &str) = E0001,
        "internal: HIR invariant violated ({what}); \
         this is a compiler bug — please report it"
    );
}
