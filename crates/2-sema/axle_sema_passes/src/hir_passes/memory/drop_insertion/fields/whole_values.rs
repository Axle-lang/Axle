//! Which struct types have a value named twice somewhere in the program.
//!
//! A struct is copied by value, and the copy carries the handle of every array
//! and object its fields hold. Releasing what a field store displaces is sound
//! only when no such copy exists, so every expression whose type lays a struct
//! out by value is asked where its value came from.
//!
//! Four answers leave the struct with one holder: a value **built** where it
//! stands (a literal), one a call is proven to **hand over**, a place that is
//! only **lent** — read or written through, or passed for the length of a call
//! — and a binding **moved**: into a parameter that takes it, or out of the
//! function by its `return`. A value an expression statement discards has no
//! holder at all. Every other expression — a bare read into a `let`, a store,
//! an aggregate, a call result nothing proves — is a second holder.
//!
//! The arity is not kept here. Each verdict is filed with
//! [`axle_sema_ownership::sharing::SharingLedger`], one family per struct type,
//! which answers `Sole` or `Counted` for the whole program whatever order the
//! bodies were walked in. This module is the wiring: which HIR shape is which
//! answer, and which operand a parent has already answered for.
//!
//! Entry: the body as the author wrote it. Exit: the ledger holds a reason to
//! count every struct this body names twice. The default is the count: an
//! expression kind this module does not know costs a leak, never a release
//! under a live name.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue, StorageOrigin};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_ownership::sharing::SharingLedger;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The ledger the walk files into: one family per struct type, and as the
/// witness of a second holder the function that names it.
pub(super) type StructHolders = SharingLedger<TypeId, FunctionId>;

/// The whole-value reads of one function body.
pub(super) struct WholeValues<'a> {
    program: &'a HirProgram,
    callees: CalleeReturns<'a>,
    /// The function being walked, named as the witness of what it files.
    function: FunctionId,
    /// The parameters this function was handed for good: returning one moves
    /// it on.
    owned_params: HashSet<ParamId>,
    /// The operands a parent expression only lends or moves, by identity. An
    /// address is a key here and is never read through.
    excused: HashSet<*const HirExpr>,
    holders: &'a mut StructHolders,
}

impl<'a> WholeValues<'a> {
    /// A walk of `function` that reports into `holders`; `callees` says which
    /// calls hand their result over.
    pub(super) fn new(
        program: &'a HirProgram,
        callees: CalleeReturns<'a>,
        function: &HirFunction,
        holders: &'a mut StructHolders,
    ) -> Self {
        WholeValues {
            program,
            callees,
            function: function.id,
            owned_params: function
                .params
                .iter()
                .filter(|p| p.ownership == OwnershipKind::Owned)
                .map(|p| p.id)
                .collect(),
            excused: HashSet::new(),
            holders,
        }
    }

    /// File what `expr` says about the structs its value lays out: a second
    /// holder, unless it builds, receives, lends or moves that value.
    ///
    /// Asked of a parent before its operands, so [`Self::enter`] has excused
    /// the operands by the time they are asked.
    pub(super) fn file(&mut self, expr: &HirExpr) {
        let excused = self.excused.remove(&(expr as *const HirExpr));
        if excused || !expr.ty.may_carry_a_struct_value() {
            return;
        }
        let sole = self.owns_what_it_yields(expr);
        for held in self.program.structs_laid_out_in(&expr.ty) {
            match sole {
                true => self.holders.declare(held),
                false => self.holders.require_count(held, self.function),
            }
        }
    }

    /// Excuse the operands `expr` only lends or moves.
    pub(super) fn enter(&mut self, expr: &HirExpr) {
        if let HirExprKind::Field(access) | HirExprKind::SafeField(access) = &expr.kind {
            self.excuse(&access.receiver);
        }
        if let HirExprKind::AddrOf(place) = &expr.kind {
            self.excuse(place);
        }
        if let HirExprKind::Index(access) = &expr.kind {
            self.excuse(&access.receiver);
        }
        if let HirExprKind::ArrayLen(measured) = &expr.kind {
            self.excuse(&measured.receiver);
        }
        if let HirExprKind::TupleAccess { base, .. } = &expr.kind {
            self.excuse(base);
        }
        if let Some(ExprWrite::Place(
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. },
        )) = expr.kind.write()
        {
            self.excuse(receiver);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            for (index, arg) in call.args.iter().enumerate() {
                let lent = !self.callees.retains_arg(&call.target, index);
                let moved =
                    self.callees.facts.declares_own(&call.target, index) && names_a_binding(arg);
                if lent || moved {
                    self.excuse(arg);
                }
            }
        }
    }

    /// File the second holders a bulk element copy makes: `dst[i] = src[i]`
    /// folded into one statement holds no element read to ask, and copies
    /// every struct the source's slots hold.
    pub(super) fn file_bulk_copy(&mut self, stmt: &HirStmt) {
        let elem_ty = match &stmt.kind {
            HirStmtKind::ArrayCopy(copy) => &copy.elem_ty,
            HirStmtKind::ArrayMove(shift) => &shift.elem_ty,
            _ => return,
        };
        for held in self.program.structs_laid_out_in(elem_ty) {
            self.holders.require_count(held, self.function);
        }
    }

    /// Excuse the value a `return` hands back when it leaves under the one
    /// name it had: a local, which dies with the frame, or a parameter this
    /// function owns, whose caller's binding died at the call.
    ///
    /// A local that was itself a second name was asked where it was declared,
    /// so excusing the return hides nothing.
    ///
    /// An expression statement discards what its expression yields — the
    /// value of `xs[i] = make()` is the struct it just stored — so that value
    /// has no holder to count. Its operands are still asked.
    pub(super) fn enter_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.excuse_moved_out(value);
        }
        if let HirStmtKind::Expression(discarded) = &stmt.kind {
            self.excuse(discarded);
        }
    }

    /// [`Self::enter_stmt`] for the value a body yields without a `return`.
    pub(super) fn enter_body(&mut self, body: &HirBlock) {
        if let Some(result) = body.result.as_deref() {
            self.excuse_moved_out(result);
        }
    }

    fn excuse_moved_out(&mut self, value: &HirExpr) {
        let leaves_with_the_frame = match &value.peel_casts().kind {
            HirExprKind::Local(_) => true,
            HirExprKind::Param(id) => self.owned_params.contains(id),
            _ => false,
        };
        if leaves_with_the_frame {
            self.excuse(value);
        }
    }

    fn excuse(&mut self, operand: &HirExpr) {
        self.excused.insert(operand.peel_casts() as *const HirExpr);
    }

    /// `true` when nothing else names the value `expr` yields: it is built
    /// here, handed over by its callee, or forwarded from operands that are
    /// each asked in their turn.
    fn owns_what_it_yields(&self, expr: &HirExpr) -> bool {
        if let StorageOrigin::Call(call) = expr.storage_origin() {
            return self.callees.hands_over(&call.target);
        }
        matches!(
            expr.kind,
            HirExprKind::StructInit(_)
                | HirExprKind::TupleInit(_)
                | HirExprKind::ArrayInit(_)
                | HirExprKind::Cast(_)
                | HirExprKind::Block(_)
                | HirExprKind::Ternary(_)
                | HirExprKind::Match(_)
                | HirExprKind::MatchType(_)
                | HirExprKind::NullCoalesce(_)
        )
    }
}

/// `true` when `value` reads a whole local or parameter.
fn names_a_binding(value: &HirExpr) -> bool {
    matches!(
        value.peel_casts().kind,
        HirExprKind::Local(_) | HirExprKind::Param(_)
    )
}
