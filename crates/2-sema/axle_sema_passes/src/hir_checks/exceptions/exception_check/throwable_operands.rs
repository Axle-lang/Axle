//! The operands of `throw` and `catch`: are they throwable classes, and is a
//! thrown one covered.
//!
//! Entry: the walk in [`super`] reaching a `try` or a `throw`. Exit: **E0001**
//! (`catch_non_throwable`, `throw_non_exception`) and **E0005**
//! (`unhandled_thrown_checked`) pushed on the visitor's error list. Apart from
//! the walk because these checks ask only about one statement's operand, where
//! the walk keeps the state they are asked against: the catch stack and the
//! declared set.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pretty::pretty_type;

use super::ExceptionVisitor;
use crate::error::SemanticError;

impl ExceptionVisitor<'_> {
    /// Reject a catch target that does not derive from `Exception` —
    /// covers bare user classes (`catch e : MyData`) and bare names that
    /// shadow a stdlib exception (`catch e : EOFException` for a user
    /// `class EOFException {}` without `extends`). Codegen's dispatch
    /// table would silently never match such a target otherwise.
    pub(super) fn check_catch_targets(&mut self, tc: &axle_hir::stmt::HirTryCatchStmt) {
        for c in &tc.catches {
            for ty in &c.exception_types {
                if !self.type_is_throwable(ty) {
                    let name = self.operand_display_name(ty);
                    self.errors
                        .push(SemanticError::catch_non_throwable(&name, c.span));
                }
            }
        }
    }

    /// Coverage check on a `throw expr`. A non-throwable thrown value is
    /// E0014-class (reported here as `throw_non_exception`); a throwable must
    /// be declared in the enclosing `!` set or caught.
    ///
    /// `throw f()` is two facts about one class — the thrown value's type and
    /// the callee's declared `!` set. When `f` declares the thrown class, its
    /// call arm reports the same uncovered requirement at the call's span, so
    /// this check stays silent and one cause is one diagnostic.
    pub(super) fn check_throw(&mut self, e: &HirExpr) {
        let chain = self.program.thrown_chain(&e.ty);
        // A throw site requires an ACTUAL throwable class: peel to a class id and
        // confirm it derives from a stdlib root. Stricter than the shared
        // `type_is_throwable` (whose `None => true` serves only the catch-target
        // path): a pointer-like non-class value clears the upstream throw gate but
        // peels to `None`, and accepting it would stamp a parasitic exception tag.
        let throwable =
            e.ty.peel_class_id()
                .is_some_and(|id| self.program.class_is_throwable(id));
        if !throwable {
            let name = self.operand_display_name(&e.ty);
            self.errors
                .push(SemanticError::throw_non_exception(&name, e.span));
            return;
        }
        if !chain.ids.is_empty() && !chain.is_covered(self.own, &self.catch_stack) {
            if self.callee_already_charges(e) {
                return;
            }
            let name = self.operand_display_name(&e.ty);
            self.errors
                .push(SemanticError::unhandled_thrown_checked(&name, e.span));
        }
    }

    /// The name a diagnostic gives an operand of `throw` / `catch`: the class
    /// name, or the rendered type when the operand is not a class (`throw 42`),
    /// so the message never names an empty string.
    fn operand_display_name(&self, ty: &HirType) -> String {
        self.program
            .exception_name(ty)
            .unwrap_or_else(|| pretty_type(&self.program.types, ty))
    }

    /// `true` when `e` is a direct call whose callee declares the thrown class
    /// in its own `!` set — the site the expression walk's call arm charges.
    ///
    /// A trait call is left out: its contract is charged through a different
    /// door, and the thrown value's own class is still this check's to report.
    fn callee_already_charges(&self, e: &HirExpr) -> bool {
        let HirExprKind::Call(call) = &e.kind else {
            return false;
        };
        let Some(fid) = self.callee_fid(&call.target) else {
            return false;
        };
        if self.is_async_fn(fid) {
            return false;
        }
        let Some(thrown) = e.ty.peel_class_id() else {
            return false;
        };
        self.program.try_function(fid).is_some_and(|callee| {
            callee
                .throws
                .iter()
                .any(|t| t.peel_class_id() == Some(thrown))
        })
    }

    /// `true` iff `ty` peels to a class that derives from one of the
    /// stdlib throwable roots. Non-class types (`i32`, tuples, …)
    /// also return `true` here so the caller's "is_some && !throwable"
    /// shape only fires on classes — non-class catch types are
    /// reported elsewhere.
    fn type_is_throwable(&self, ty: &HirType) -> bool {
        match ty.peel_class_id() {
            Some(id) => self.program.class_is_throwable(id),
            // A non-class type is never a catch/throw target — the type system
            // rejects it earlier. Return `true` so the caller's filter fires only
            // on classes that fail throwability.
            None => true,
        }
    }
}
