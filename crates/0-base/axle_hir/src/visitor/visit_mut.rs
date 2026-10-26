//! In-place `HirVisitMut` trait + `walk_hir_*_mut` helpers. Mirrors
//! [`super::visit`] but receives `&mut` references so passes like
//! refcount-insert and storage-rewrite can modify the tree without
//! an auxiliary sidecar map.

use super::walk_expr_mut::walk_hir_expr_mut;
use crate::expr::{CaptureSource, HirCallTarget, HirExpr, HirFieldInit, HirLValue, HirMatchArm};
use crate::pattern::HirPattern;
use crate::program::{HirFunction, HirLambda, HirProgram};
use crate::stmt::{
    HirBlock, HirBoundsPrecheck, HirCatchClause, HirElse, HirForPattern, HirStmt, HirStmtKind,
    NestedItemRef,
};

/// In-place HIR visitor. Mirrors [`super::visit::HirVisit`] but
/// receives `&mut` references.
pub trait HirVisitMut {
    /// Walk `functions` and `lambdas`, as
    /// [`super::visit::HirVisit::visit_program`] does — the same tables are
    /// left out, for the same reason.
    fn visit_program(&mut self, program: &mut HirProgram) {
        walk_hir_program_mut(self, program);
    }

    fn visit_function(&mut self, function: &mut HirFunction) {
        walk_hir_function_mut(self, function);
    }

    fn visit_lambda(&mut self, lambda: &mut HirLambda) {
        walk_hir_lambda_mut(self, lambda);
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        walk_hir_lvalue_mut(self, lvalue);
    }

    fn visit_call_target(&mut self, _target: &mut HirCallTarget) {}

    /// Mutable mirror of [`super::visit::HirVisit::visit_capture_source`].
    /// Default no-op; a rewrite pass that renumbers captured bindings
    /// overrides it.
    fn visit_capture_source(&mut self, _source: &mut CaptureSource) {}

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_match_arm(&mut self, arm: &mut HirMatchArm) {
        walk_hir_match_arm_mut(self, arm);
    }

    fn visit_field_init(&mut self, init: &mut HirFieldInit) {
        walk_hir_field_init_mut(self, init);
    }

    fn visit_for_pattern(&mut self, _pattern: &mut HirForPattern) {}

    fn visit_nested_item(&mut self, _item: &mut NestedItemRef) {}
}

pub fn walk_hir_program_mut<V: HirVisitMut + ?Sized>(v: &mut V, program: &mut HirProgram) {
    for function in &mut program.functions {
        v.visit_function(function);
    }
    for lambda in &mut program.lambdas {
        v.visit_lambda(lambda);
    }
}

pub fn walk_hir_function_mut<V: HirVisitMut + ?Sized>(v: &mut V, function: &mut HirFunction) {
    v.visit_block(&mut function.body);
}

pub fn walk_hir_lambda_mut<V: HirVisitMut + ?Sized>(v: &mut V, lambda: &mut HirLambda) {
    v.visit_block(&mut lambda.body);
}

pub fn walk_hir_block_mut<V: HirVisitMut + ?Sized>(v: &mut V, block: &mut HirBlock) {
    for stmt in &mut block.stmts {
        v.visit_stmt(stmt);
    }
    if let Some(result) = &mut block.result {
        v.visit_expr(result);
    }
}

pub fn walk_hir_stmt_mut<V: HirVisitMut + ?Sized>(v: &mut V, stmt: &mut HirStmt) {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(v_decl) => {
            if let Some(init) = &mut v_decl.init {
                v.visit_expr(init);
            }
        }
        HirStmtKind::Expression(e) => v.visit_expr(e),
        HirStmtKind::Return(opt) => {
            if let Some(e) = opt {
                v.visit_expr(e);
            }
        }
        HirStmtKind::If(i) => {
            v.visit_expr(&mut i.condition);
            v.visit_block(&mut i.then_block);
            match &mut i.else_arm {
                Some(HirElse::Block(b)) => v.visit_block(b),
                Some(HirElse::ElseIf(ei)) => v.visit_stmt(ei),
                None => {}
            }
        }
        HirStmtKind::While(w) => {
            v.visit_expr(&mut w.condition);
            for e in w
                .bounds_prechecks
                .iter_mut()
                .flat_map(HirBoundsPrecheck::exprs_mut)
            {
                v.visit_expr(e);
            }
            v.visit_block(&mut w.body);
        }
        HirStmtKind::DoWhile(dw) => {
            v.visit_block(&mut dw.body);
            v.visit_expr(&mut dw.condition);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(s) = &mut fl.init {
                v.visit_stmt(s);
            }
            for e in fl
                .bounds_prechecks
                .iter_mut()
                .flat_map(HirBoundsPrecheck::exprs_mut)
            {
                v.visit_expr(e);
            }
            if let Some(c) = &mut fl.condition {
                v.visit_expr(c);
            }
            if let Some(u) = &mut fl.update {
                v.visit_expr(u);
            }
            v.visit_block(&mut fl.body);
        }
        HirStmtKind::ForOf(fo) => {
            v.visit_for_pattern(&mut fo.pattern);
            v.visit_expr(&mut fo.iterable);
            for e in fo
                .bounds_prechecks
                .iter_mut()
                .flat_map(HirBoundsPrecheck::exprs_mut)
            {
                v.visit_expr(e);
            }
            v.visit_block(&mut fo.body);
        }
        HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::Break
        | HirStmtKind::Continue => {}
        HirStmtKind::Throw(t) => v.visit_expr(&mut t.value),
        HirStmtKind::TryCatch(tc) => {
            v.visit_block(&mut tc.try_block);
            for clause in tc.catches.iter_mut() {
                v.visit_catch_clause(clause);
            }
            if let Some(finally_block) = tc.finally_block.as_mut() {
                v.visit_block(finally_block);
            }
        }
        HirStmtKind::Synchronized(s) => {
            v.visit_expr(&mut s.lock);
            v.visit_block(&mut s.body);
        }
        HirStmtKind::Defer(inner) => v.visit_stmt(inner),
        HirStmtKind::Free(e) => v.visit_expr(e),
        HirStmtKind::FreeArray { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::ReclaimSlot { place, .. } => v.visit_expr(place),
        HirStmtKind::StringFree(e) | HirStmtKind::MutexDestroy(e) => v.visit_expr(e),
        HirStmtKind::CloseStdlibHandle { handle, .. } => v.visit_expr(handle),
        HirStmtKind::CancelFutureHandle { handle } => v.visit_expr(handle),
        HirStmtKind::StackDtor { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::DropOwnedObject { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::DropTraitObject { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::DropArray { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::SuperCall(sc) => {
            for a in sc.args.iter_mut() {
                v.visit_expr(a);
            }
        }
        HirStmtKind::Block(b) => v.visit_block(b),
        HirStmtKind::ArrayFill(af) => {
            v.visit_expr(&mut af.dst);
            v.visit_expr(&mut af.range.lo);
            v.visit_expr(&mut af.range.hi);
            v.visit_expr(&mut af.value);
        }
        HirStmtKind::ArrayCopy(ac) => {
            v.visit_expr(&mut ac.dst);
            v.visit_expr(&mut ac.src);
            v.visit_expr(&mut ac.range.lo);
            v.visit_expr(&mut ac.range.hi);
        }
        HirStmtKind::ArrayMove(am) => {
            v.visit_expr(&mut am.dst);
            v.visit_expr(&mut am.src);
            v.visit_expr(&mut am.range.lo);
            v.visit_expr(&mut am.range.hi);
        }
        HirStmtKind::NestedItem(item) => v.visit_nested_item(item),
        HirStmtKind::Error => {}
    }
}

pub fn walk_hir_lvalue_mut<V: HirVisitMut + ?Sized>(v: &mut V, lvalue: &mut HirLValue) {
    match lvalue {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => v.visit_expr(receiver),
        HirLValue::Index { receiver, idx, .. } => {
            v.visit_expr(receiver);
            v.visit_expr(idx);
        }
        HirLValue::Deref(inner) => v.visit_expr(inner),
    }
}

pub fn walk_hir_catch_clause_mut<V: HirVisitMut + ?Sized>(v: &mut V, clause: &mut HirCatchClause) {
    v.visit_block(&mut clause.body);
}

pub fn walk_hir_match_arm_mut<V: HirVisitMut + ?Sized>(v: &mut V, arm: &mut HirMatchArm) {
    walk_hir_pattern_mut(v, &mut arm.pattern);
    if let Some(guard) = &mut arm.guard {
        v.visit_expr(guard);
    }
    v.visit_expr(&mut arm.body);
}

pub fn walk_hir_pattern_mut<V: HirVisitMut + ?Sized>(v: &mut V, pattern: &mut HirPattern) {
    match pattern {
        HirPattern::Wildcard
        | HirPattern::Binding(_)
        | HirPattern::IntLiteral(_)
        | HirPattern::BoolLiteral(_)
        | HirPattern::CharLiteral(_)
        // The interned id and the nullability flag are scalars; there is
        // no sub-pattern or expression under a string literal.
        | HirPattern::StringLiteral { .. }
        | HirPattern::NullLiteral
        // A variant pattern carries only scalar tag info and `LocalId`
        // binders — no sub-patterns or expressions to descend into.
        | HirPattern::EnumVariant { .. }
        | HirPattern::Unsupported(_) => {}
        HirPattern::IntRange { lo, hi, .. } => {
            v.visit_expr(lo);
            v.visit_expr(hi);
        }
        HirPattern::ConstEq { value, .. } => v.visit_expr(value),
        HirPattern::Or(subs) => {
            for sub in subs {
                walk_hir_pattern_mut(v, sub);
            }
        }
        HirPattern::Struct { fields, .. } => {
            for (_, sub) in fields {
                walk_hir_pattern_mut(v, sub);
            }
        }
    }
}

pub fn walk_hir_field_init_mut<V: HirVisitMut + ?Sized>(v: &mut V, init: &mut HirFieldInit) {
    v.visit_expr(&mut init.value);
}
