//! The call-site half: a `string` handed to a consuming container mutator.
//!
//! A mutator whose parameter is stamped `ContainerMove::Consumes` frees the
//! displaced payload per slot (`hir_builder::stdlib_class::instantiate::element_reclaim`).
//! The clone inserted here detaches the new buffer from the caller's, so the
//! container's teardown frees only its own.
//!
//! The same call also carries the exception half: an argument the callee keeps
//! must not be a view of a message, and an argument that *can* hold one — a
//! `string | null` as much as a `string` — is judged by that question rather
//! than by its declared type.

use axle_hir::expr::HirCallExpr;

use super::rewriter::Rewriter;

impl Rewriter<'_> {
    /// A call: a container mutator takes its `string` arguments, and a callee
    /// that keeps a view of an exception's message must keep a copy.
    pub(super) fn acquire_call_args(&mut self, call: &mut HirCallExpr) {
        // Split the borrow rather than cloning the target: the target is read
        // while the arguments are rewritten, and both live in the same `Call`.
        let HirCallExpr { target, args, .. } = call;
        for (position, arg) in args.iter_mut().enumerate() {
            if arg.ty.is_string() && self.facts.ownership.moves_into_container(target, position) {
                if !self.hands_over_cleanly(arg) {
                    self.copier.wrap(arg);
                }
            } else if arg.ty.carries_string()
                && self.views.holds_view(arg)
                && self.facts.ownership.retains_arg(target, position)
            {
                self.acquire_leaving(arg);
            }
        }
    }
}
