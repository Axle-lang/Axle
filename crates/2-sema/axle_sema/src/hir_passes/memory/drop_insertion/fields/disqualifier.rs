//! The whole-program walk that decides which fields stay aliased out.
//!
//! It records every field a body stores into, and disqualifies a field whose
//! value escapes to a binding, an aggregate, a retained argument or a store
//! that moves in a value nothing proves unique. A bare `return self.f` is not an
//! escape on its own: it makes the function an accessor, and the field is
//! disqualified only where a call to it is bound ([`AccessorViews`]).
//!
//! Entry: one body at a time, in program order. Exit: the shared sets the solve
//! in `field_plan` reads once the last body is walked.

use std::collections::HashSet;
use std::ptr;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    naming, FunctionId, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, TypeId,
};

use axle_hir_facts::ownership::reclaim::{ctor_alloc_args, is_safe_move_in};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::accessor_views::AccessorViews;
use super::own_param_moves::OwnParamMoves;
use super::whole_values::WholeValues;

/// The whole-program disqualifier: records every field that is stored into,
/// and disqualifies a field whose value is aliased-out or whose store moves
/// in a non-unique value.
pub(super) struct FieldDisqualifier<'a> {
    /// Which struct values the body names a second time, each of which carries
    /// its fields' handles along.
    pub(super) values: WholeValues<'a>,
    /// What a call hands the caller, and the callee conventions behind it.
    pub(super) callees: CalleeReturns<'a>,
    pub(super) clean: &'a HashSet<u32>,
    /// The `own` parameters this body moves in without a second holder.
    pub(super) own_params: &'a OwnParamMoves,
    /// The function being walked: the accessor a bare field return makes it.
    pub(super) function: FunctionId,
    /// Its body, whose tail is the function's result.
    pub(super) body: &'a HirBlock,
    pub(super) disqualified: &'a mut HashSet<(TypeId, u32)>,
    pub(super) stored: &'a mut HashSet<(TypeId, u32)>,
    pub(super) views: &'a mut AccessorViews,
}

impl FieldDisqualifier<'_> {
    /// `true` when storing `value` into the field moves in a value nothing
    /// else owns: what `is_safe_move_in` accepts, an `own` parameter, plus a call whose callee
    /// hands its result over — the shape a helper that *builds* a field's
    /// value takes.
    ///
    /// The producer is read through the casts that only retype it: a nullable
    /// slot's store widens the value (`make(1) as T | null`), and the widening
    /// does not change who owns it.
    fn moves_in_unique_owner(&self, value: &HirExpr) -> bool {
        let producer = value.peel_casts();
        if is_safe_move_in(producer, self.clean) {
            return true;
        }
        if let HirExprKind::Param(id) = &producer.kind {
            return self.own_params.contains(id.0);
        }
        let HirExprKind::Call(call) = &producer.kind else {
            return false;
        };
        self.callees.hands_over(&call.target)
    }

    /// The field whose value escapes to `expr` — an alias the release must
    /// not free out from under. A struct that carries the field escapes it too;
    /// that is asked of every expression, wherever it sits ([`WholeValues`]).
    ///
    /// A call whose result is bound here keeps whatever view it returned.
    ///
    /// Every value `expr` can be is judged, so a field reached through a
    /// branch (`c ? h.data : x`, `a ?? h.f`, a `match` arm) escapes as surely
    /// as a bare read.
    fn disqualify_escaping(&mut self, expr: &HirExpr) {
        self.disqualified.extend(expr.field_leaf_keys());
        self.views.bind_result(&self.callees, expr);
    }

    /// `expr` leaves the function as its result. A leaf that is a bare field
    /// read makes this function an accessor of it; every other leaf escapes as
    /// usual.
    fn escape_through_return(&mut self, expr: &HirExpr) {
        for leaf in expr.value_leaves_through_casts() {
            match leaf.whole_field_key() {
                Some(key) => self.views.record_return(self.function, key),
                None => self.disqualify_escaping(leaf),
            }
        }
    }
}

/// `true` for the copy a destructor binds so the tag-keyed release of an enum
/// field has a local to read.
///
/// That copy is the release of the field, not a second holder of its payload:
/// nothing reads it but the release that follows. The plan is solved again once
/// the destructors exist, and counting their own copy as an alias would refuse
/// every enum field the destructor was synthesised for.
fn is_release_copy(name: &str, init: &HirExpr) -> bool {
    naming::is_field_release_temp(name) && matches!(init.kind, HirExprKind::Field(_))
}

impl HirVisit for FieldDisqualifier<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            match ptr::eq(block, self.body) {
                true => self.escape_through_return(tail),
                false => self.disqualify_escaping(tail),
            }
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.values.file_bulk_copy(stmt);
        self.values.enter_stmt(stmt);
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.escape_through_return(e);
        }
        // The loop reads its iterable across iterations, so a view bound to it
        // outlives the expression.
        if let HirStmtKind::ForOf(each) = &stmt.kind {
            self.views.bind_result(&self.callees, &each.iterable);
        }
        // `let b = x.f` — b aliases the field's buffer.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = decl.init.as_ref() {
                if !is_release_copy(&decl.name, init) {
                    self.disqualify_escaping(init);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.values.file(expr);
        self.values.enter(expr);
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Field { origin, index, .. } = &a.target {
                let key = (*origin, *index);
                self.stored.insert(key);
                // A store whose value is not a unique fresh owner disqualifies
                // it. A value that reads the field itself does not: the old
                // value is snapshotted before the store and released after
                // it, so the read sees a live buffer. The tier is not a
                // concern: the field's `FreeArray` cleanup reads the buffer
                // header at runtime and dispatches libc / `munmap` per value.
                if !self.moves_in_unique_owner(&a.value) {
                    self.disqualified.insert(key);
                }
            }
            // A field value moved into ANY target — a longer-lived place or a
            // plain local — is aliased into that location, so the field can no
            // longer be released without dangling the alias.
            self.disqualify_escaping(&a.value);
        }
        if let HirExprKind::Compound(c) = &expr.kind {
            self.disqualify_escaping(&c.value);
        }
        if let HirExprKind::Call(call) = &expr.kind {
            for (i, arg) in call.args.iter().enumerate() {
                if self.callees.retains_arg(&call.target, i) {
                    self.disqualify_escaping(arg);
                }
                // A callee may hand its argument back, so a view passed to a
                // call whose result names storage is carried by that result.
                if !expr.ty.names_no_storage() {
                    self.views.bind_result(&self.callees, arg);
                }
            }
        }
        if let HirExprKind::StructInit(init) = &expr.kind {
            for fld in &init.fields {
                self.disqualify_escaping(&fld.value);
            }
        }
        if let HirExprKind::ArrayInit(elems) = &expr.kind {
            for el in elems {
                self.disqualify_escaping(el);
            }
        }
        if let HirExprKind::ArrayRepeat { value, .. } = &expr.kind {
            self.disqualify_escaping(value);
        }
        if let HirExprKind::EnumCtor { payload, .. } = &expr.kind {
            for p in payload {
                self.disqualify_escaping(p);
            }
        }
        // A field value moved into a constructor (`h.f = new C(h.f)`) is
        // retained by the new object — an aliasing position that disqualifies
        // the field, exactly like an aggregate operand.
        if let Some(args) = ctor_alloc_args(expr) {
            for a in args {
                self.disqualify_escaping(a);
            }
        }
        walk_hir_expr(self, expr);
    }
}
