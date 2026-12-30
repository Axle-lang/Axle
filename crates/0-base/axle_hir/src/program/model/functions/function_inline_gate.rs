//! The questions every pass that opens a function's body at a call site asks,
//! answered once on [`HirFunction`]: the author's veto, then the two depths of
//! opening.
//!
//! Entry invariant: the author's annotations and `branch_outline`'s split are
//! stamped. Exit invariant: none (pure read).

use axle_common::OwnershipKind;
use axle_hir_core::verdict::{Heat, InlineRequest, Reach};

use crate::program::model::function::HirFunction;

impl HirFunction {
    /// `true` when a parameter takes its argument `own`: opened at a call site,
    /// the body would move the caller's value into the caller's own scope.
    pub fn has_own_parameter(&self) -> bool {
        self.params
            .iter()
            .any(|param| param.ownership == OwnershipKind::Owned)
    }

    /// `true` when a call to this function may leave it other than by
    /// returning: it declares an exception, or it is a coroutine that suspends.
    pub fn may_raise_or_suspend(&self) -> bool {
        !self.throws.is_empty() || self.is_machine()
    }

    /// `true` for a function that must keep its own body: a cold path split out
    /// of its caller, or one the source declares `@heat(cold)` or
    /// `@inline(never)`.
    ///
    /// Opening any of them at a call site puts back in the hot path the code
    /// the split or the annotation took out of it, or overrides the author's
    /// veto. The LLVM `noinline` hint and every sema-side substitution read this
    /// one answer, so they cannot disagree.
    pub fn is_kept_out_of_line(&self) -> bool {
        self.split_from.is_some()
            || self.heat == Heat::Cold
            || self.inline_request == InlineRequest::Never
    }

    /// `true` when a pass may copy an expression out of this function's body
    /// into a call site (`inline_trivial`): the body is one the author wrote,
    /// the reachability pass marked it [`Reach::Reached`], and the function does
    /// not keep it out of line ([`Self::is_kept_out_of_line`]).
    ///
    /// A carried body (rebuilt from a precompiled generic's template) is
    /// admitted: the copy is a pure expression, which holds no drop or
    /// refcount decision to desynchronise.
    pub fn may_be_copied_into_call_site(&self) -> bool {
        !self.is_native
            && !self.is_machine()
            && self.reach == Reach::Reached
            && !self.is_kept_out_of_line()
    }

    /// `true` when a pass may splice this function's body, allocation and
    /// all, into a call site (`factory_inline`, `ctor_inline`).
    ///
    /// Stricter than [`Self::may_be_copied_into_call_site`]: the body must also
    /// be one a pass may rewrite ([`Self::is_rewritable_body`]). A carried body
    /// already holds the drop, refcount and escape decisions the stdlib build
    /// made, and splicing the allocation re-decides them at the caller. Nor does it
    /// take a parameter by address: the site hands it `&place`, a pointer the body's
    /// reads of the parameter would become.
    pub fn may_be_spliced_into_call_site(&self) -> bool {
        self.is_rewritable_body() && !self.is_kept_out_of_line() && !self.has_by_address_param()
    }
}
