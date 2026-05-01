//! Internal-invariant diagnostics — surfaced when a compiler stage
//! observes state that an earlier pass should have prepared. They
//! route through the normal diagnostic channel so a tooling change
//! that skips a pass shows up as a real error instead of a process
//! abort.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        wrong_argument_count(expected: usize, found: usize) = E0006,
        "Wrong number of arguments: expected {expected}, found {found}"
    );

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
