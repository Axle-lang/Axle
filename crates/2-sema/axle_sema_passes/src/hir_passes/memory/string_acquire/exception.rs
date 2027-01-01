//! The exception half: what may become an exception's `message`, and which
//! views of one may leave the handler.
//!
//! A thrown exception releases its `message` when the `catch` that consumed it
//! lets go (`axle_exception_free`), so every store into the field must write a
//! buffer the exception alone owns. `ExceptionMessages` names the field and the
//! constructor parameters that reach it:
//!
//! - an argument at a message position of `new E(..)` or `super(..)`, and a
//!   store into the field from anything but such a parameter, is acquired;
//! - a **view** (a read of the field, or a local initialised from one) that
//!   leaves the handler — returned, assigned, kept by a callee or a
//!   constructor — is copied. `getMessage()` is a `return self.message` and so
//!   hands its caller a copy.
//!
//! One predicate decides every leaving position: [`Rewriter::acquire_leaving`]
//! copies each leaf of the value that is a view, whatever shape carries it.
//!
//! Conservative towards the **copy**, so towards a leak: cloning an already
//! dying source costs one allocation, while not cloning a surviving one lets
//! the holder free a buffer someone else holds. The copy placed at a leaving
//! position has no owner that frees it when the receiving binding is not one.

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind};
use axle_hir::stmt::HirSuperCall;

use crate::hir_passes::memory::exception_message::CtorPosition;

use super::rewriter::Rewriter;

/// What a constructor site builds, which decides what it does with a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Built {
    /// It takes the buffer of its `message`.
    Exception,
    /// It keeps a view of a text it is given.
    Object,
}

impl Built {
    fn exception_when(is_exception: bool) -> Self {
        match is_exception {
            true => Self::Exception,
            false => Self::Object,
        }
    }
}

impl Rewriter<'_> {
    /// `true` when `arg` may become an exception's `message` without a copy: a
    /// buffer nobody else owns, or a parameter of this very constructor that its
    /// callers hand over as one.
    fn is_message_owned(&self, arg: &HirExpr) -> bool {
        if self.hands_over_cleanly(arg) {
            return true;
        }
        let HirExprKind::Param(id) = arg.kind else {
            return false;
        };
        self.params
            .iter()
            .position(|param| *param == id)
            .is_some_and(|index| {
                self.facts
                    .messages
                    .is_bound(self.function, CtorPosition::of_parameter(index))
            })
    }

    /// Copy every leaf of `value` that is a view of a message.
    ///
    /// The single decision for a value that leaves the handler: the leaves are
    /// found through ternary, block, `match`, `??` and array literals, so a view
    /// cannot slip out inside a shape the position did not expect.
    pub(super) fn acquire_leaving(&mut self, value: &mut HirExpr) {
        let views = &self.views;
        let copier = &mut self.copier;
        value.for_each_value_leaf_mut(&mut |leaf| {
            if views.is_view(leaf) {
                copier.wrap(leaf);
            }
        });
    }

    /// A store: into an exception's `message`, a buffer it must own; anywhere
    /// else, a view is copied.
    ///
    /// The message slot itself is a `string`, so only a `string` can be stored
    /// there. Any other slot is judged by whether it can hold a view at all — a
    /// `string | null` binding is the same buffer under another name, and the
    /// copy is owed here because the binding, not the exception, outlives the
    /// handler.
    pub(super) fn acquire_assigned(&mut self, assign: &mut HirAssignExpr) {
        if self.facts.messages.is_message_target(&assign.target) {
            if assign.value.ty.is_string() && !self.is_message_owned(&assign.value) {
                self.copier.wrap(&mut assign.value);
            }
        } else if assign.value.ty.carries_string() {
            self.acquire_leaving(&mut assign.value);
        }
    }

    /// The arguments of a `new`, at whichever tier it allocates.
    pub(super) fn acquire_constructor_args(&mut self, expr: &mut HirExpr) {
        let Some(class) = expr.allocation_ctor_type() else {
            return;
        };
        let built = Built::exception_when(self.facts.messages.is_exception(class));
        let constructor = expr.allocation_ctor_fid();
        if let Some(args) = expr.allocation_args_mut() {
            self.acquire_args(built, constructor, args);
        }
    }

    /// The arguments of `super(..)`, which builds what the enclosing constructor does.
    pub(super) fn acquire_super_args(&mut self, call: &mut HirSuperCall) {
        let messages = self.facts.messages;
        let built = Built::exception_when(messages.is_exception_constructor(self.function));
        self.acquire_args(built, call.base_ctor, &mut call.args);
    }

    /// An exception takes the buffer at the positions its constructor binds to the
    /// message; at any other, a constructor that keeps a view keeps a copy of it.
    fn acquire_args(
        &mut self,
        built: Built,
        constructor: Option<FunctionId>,
        args: &mut [HirExpr],
    ) {
        for (index, arg) in args.iter_mut().enumerate() {
            if !arg.ty.carries_string() {
                continue;
            }
            let position = CtorPosition::of_argument(index);
            let is_message = built == Built::Exception
                && arg.ty.is_string()
                && self.facts.messages.takes_message(constructor, position);
            if is_message {
                if !self.is_message_owned(arg) {
                    self.copier.wrap(arg);
                }
            } else if self.views.holds_view(arg) && self.constructor_keeps(constructor, index) {
                self.acquire_leaving(arg);
            }
        }
    }

    /// `true` when the constructor keeps value argument `index`, an unresolved
    /// one being assumed to.
    fn constructor_keeps(&self, ctor: Option<FunctionId>, index: usize) -> bool {
        ctor.is_none_or(|fid| self.facts.ownership.ctor_keep_of_fid(fid, index).retains())
    }
}

#[cfg(test)]
#[path = "exception_tests.rs"]
mod tests;
