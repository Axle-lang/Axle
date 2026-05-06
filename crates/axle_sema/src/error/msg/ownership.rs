//! Ownership / refcount diagnostics — E0281-E0282 + the
//! flow-sensitive E0501-E0508 family.
//!
//! E0280 (own<T> consumed multiple times — counter-based) was
//! retired together with the legacy `consume::check`. Its branch-blind
//! semantics produced false positives on conditional-consume; the
//! flow-sensitive E0501 (`use_after_consume`) supersedes it.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        mut_param_never_mutated(name: &str) = E0281,
        "mut<> parameter '{name}' is never mutated; drop the 'mut<>' qualifier"
    );

    def_error!(
        use_after_consume(name: &str) = E0501,
        "Use of '{name}' after it was consumed by an `own<T>` argument earlier on this path",
        hint = "Move the read above the consuming call, or clone the value before passing it."
    );

    def_error!(
        own_from_borrow(name: &str) = E0504,
        "Cannot transfer ownership of '{name}' to an `own<T>` parameter — \
         the caller only borrowed it",
        hint = "Receive the binding as `own<T>` yourself, or clone before passing."
    );

    def_error!(
        conditional_consume(name: &str) = E0505,
        "Use of '{name}' after a conditional consume — \
         one branch consumed it, another did not",
        hint = "Either consume in both branches, or read before the branch."
    );

    def_error!(
        use_after_free(name: &str) = E0506,
        "Use of '{name}' after free — the binding was dropped earlier on this path",
        hint = "Move the read above the `free(...)` call, or rebind the value before reading it."
    );

    def_error!(
        refcount_imbalance(name: &str, retains: usize, releases: usize) = E0508,
        "Refcount imbalance on '{name}': {retains} `__retain` vs {releases} `__release`",
        hint = "Match every `__retain` with exactly one `__release`."
    );
}
