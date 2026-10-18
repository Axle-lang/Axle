//! The operands of `throw` and `catch`: are they throwable classes, and is a
//! thrown one covered.
//!
//! Entry: the walk in [`super`] reaching a `try` or a `throw`. Exit: **E0001**
//! (`catch_non_throwable`, `throw_non_exception`) and **E0005**
//! (`unhandled_thrown_checked`) pushed on the visitor's error list. Apart from
//! the walk because these checks ask only about one statement's operand, where
//! the walk keeps the state they are asked against: the catch stack and the
//! declared set.

use axle_hir::{HirExpr, HirType};

use super::{is_covered_chain, thrown_chains, thrown_name_chain, ExceptionVisitor};
use crate::error::SemanticError;

impl ExceptionVisitor<'_> {
    /// Reject a catch target that does not derive from `Exception` —
    /// covers bare user classes (`catch e : MyData`) and bare names that
    /// shadow a stdlib exception (`catch e : EOFException` for a user
    /// `class EOFException {}` without `extends`). Codegen's dispatch
    /// table would silently never match such a target otherwise.
    pub(super) fn check_catch_targets(&mut self, tc: &axle_hir::HirTryCatchStmt) {
        for c in &tc.catches {
            for ty in &c.exception_types {
                if !self.type_is_throwable(ty) {
                    let name = thrown_name_chain(self.program, ty)
                        .first()
                        .cloned()
                        .unwrap_or_default();
                    self.errors
                        .push(SemanticError::catch_non_throwable(&name, c.span));
                }
            }
        }
    }

    /// Coverage check on a `throw expr`. A non-throwable thrown value is
    /// E0014-class (reported here as `throw_non_exception`); a throwable must
    /// be declared in the enclosing `!` set or caught.
    pub(super) fn check_throw(&mut self, e: &HirExpr) {
        // One walk yields both chains: the name-chain is the diagnostic's
        // display name, the id-chain (codegen-aligned) decides coverage.
        let (id_chain, name_chain) = thrown_chains(self.program, &e.ty);
        // A throw site requires an ACTUAL throwable class: peel to a class id and
        // confirm it derives from a stdlib root. Stricter than the shared
        // `type_is_throwable` (whose `None => true` serves only the catch-target
        // path): a pointer-like non-class value clears the upstream throw gate but
        // peels to `None`, and accepting it would stamp a parasitic exception tag.
        let throwable =
            e.ty.peel_class_id()
                .is_some_and(|id| self.program.class_is_throwable(id));
        if !throwable {
            let name = name_chain.first().cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::throw_non_exception(&name, e.span));
            return;
        }
        if !id_chain.is_empty() && !is_covered_chain(&id_chain, self.own, &self.catch_stack) {
            let name = name_chain.first().cloned().unwrap_or_default();
            self.errors
                .push(SemanticError::unhandled_thrown_checked(&name, e.span));
        }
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
