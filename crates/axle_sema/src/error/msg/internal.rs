//! Internal-invariant diagnostics — surfaced when a compiler stage
//! observes state that an earlier pass should have prepared. They
//! route through the normal diagnostic channel so a tooling change
//! that skips a pass shows up as a real error instead of a process
//! abort.
//!
//! `internal.rs` is strictly compiler-bug territory; the user-facing
//! `wrong_argument_count` (E0006) lives in `error/msg/access.rs` next
//! to the other call-site diagnostics.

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

    def_error!(
        stdlib_metadata_unknown_type(name: &str) = E0001,
        "internal: stdlib metadata references unknown type `{name}` — \
         the compiled `stdlib_meta.bin` is out of sync with the running \
         compiler. Rebuild the stdlib (clean + rebuild `axle_stdlib`)"
    );
}

/// Per-kind `pre_pass_missing` label formatters — keep the diagnostic
/// wording identical across the seven `lower_decls` registration
/// sites without re-inlining `format!`. The returned string is the
/// `what` argument of [`SemanticError::pre_pass_missing`].
pub mod pre_pass_label {
    pub fn function(name: &str) -> String {
        format!("top-level fn `{}`", name)
    }
    pub fn struct_decl(name: &str) -> String {
        format!("struct `{}`", name)
    }
    pub fn class(name: &str) -> String {
        format!("class `{}`", name)
    }
    pub fn method(key: &str) -> String {
        format!("class method `{}`", key)
    }
    pub fn constructor(key: &str) -> String {
        format!("constructor `{}`", key)
    }
    pub fn destructor(key: &str) -> String {
        format!("destructor `{}`", key)
    }
    pub fn impl_method(key: &str) -> String {
        format!("impl-block method `{}`", key)
    }
}
