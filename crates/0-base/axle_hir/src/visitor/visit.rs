//! Read-only `HirVisit` trait + `walk_hir_*` helpers. The mutable
//! mirror lives in [`super::visit_mut`]; the two halves are kept
//! strictly parallel so adding a new HIR variant updates both walkers
//! in lockstep.

use super::walk_expr::walk_hir_expr;
use crate::expr::{CaptureSource, HirCallTarget, HirExpr, HirFieldInit, HirLValue, HirMatchArm};
use crate::pattern::HirPattern;
use crate::program::{HirFunction, HirLambda, HirProgram};
use crate::stmt::{
    HirBlock, HirBoundsPrecheck, HirCatchClause, HirElse, HirForPattern, HirStmt, HirStmtKind,
    NestedItemRef,
};

/// Traverses a HIR tree without modifying it.
///
/// Each `visit_*` method has a default implementation that calls the
/// matching `walk_hir_*` free function. Override only the hooks you
/// care about.
pub trait HirVisit {
    /// Walk `functions` and `lambdas`. The program's globals, type
    /// definitions and metadata are **not** visited by this walker — a
    /// pass that needs the initializer of a global or a field-default
    /// expression iterates those tables explicitly.
    fn visit_program(&mut self, program: &HirProgram) {
        walk_hir_program(self, program);
    }

    fn visit_function(&mut self, function: &HirFunction) {
        walk_hir_function(self, function);
    }

    fn visit_lambda(&mut self, lambda: &HirLambda) {
        walk_hir_lambda(self, lambda);
    }

    fn visit_block(&mut self, block: &HirBlock) {
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        walk_hir_expr(self, expr);
        self.visit_expr_post(expr);
    }

    /// Post-order hook fired by the default [`Self::visit_expr`]
    /// after children have been walked. Default no-op. Override
    /// for bottom-up analyses (constant folding, type inference,
    /// any pass that aggregates child results into a parent
    /// summary). Visitors that override `visit_expr` keep full
    /// control — they can call this manually if they want both
    /// ordering hooks.
    fn visit_expr_post(&mut self, _expr: &HirExpr) {}

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_call_target(&mut self, _target: &HirCallTarget) {}

    /// A closure's captured binding, read in the creating frame (default
    /// no-op; read-collection passes override it to count the capture).
    fn visit_capture_source(&mut self, _source: &CaptureSource) {}

    fn visit_catch_clause(&mut self, clause: &HirCatchClause) {
        walk_hir_catch_clause(self, clause);
    }

    fn visit_match_arm(&mut self, arm: &HirMatchArm) {
        walk_hir_match_arm(self, arm);
    }

    fn visit_field_init(&mut self, init: &HirFieldInit) {
        walk_hir_field_init(self, init);
    }

    fn visit_for_pattern(&mut self, _pattern: &HirForPattern) {}

    fn visit_nested_item(&mut self, _item: &NestedItemRef) {}
}

pub fn walk_hir_program<V: HirVisit + ?Sized>(v: &mut V, program: &HirProgram) {
    for function in &program.functions {
        v.visit_function(function);
    }
    for lambda in &program.lambdas {
        v.visit_lambda(lambda);
    }
}

pub fn walk_hir_function<V: HirVisit + ?Sized>(v: &mut V, function: &HirFunction) {
    v.visit_block(&function.body);
}

pub fn walk_hir_lambda<V: HirVisit + ?Sized>(v: &mut V, lambda: &HirLambda) {
    v.visit_block(&lambda.body);
}

pub fn walk_hir_block<V: HirVisit + ?Sized>(v: &mut V, block: &HirBlock) {
    for stmt in &block.stmts {
        v.visit_stmt(stmt);
    }
    if let Some(result) = &block.result {
        v.visit_expr(result);
    }
}

pub fn walk_hir_stmt<V: HirVisit + ?Sized>(v: &mut V, stmt: &HirStmt) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(v_decl) => {
            if let Some(init) = &v_decl.init {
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
            v.visit_expr(&i.condition);
            v.visit_block(&i.then_block);
            match &i.else_arm {
                Some(HirElse::Block(b)) => v.visit_block(b),
                Some(HirElse::ElseIf(ei)) => v.visit_stmt(ei),
                None => {}
            }
        }
        HirStmtKind::While(w) => {
            v.visit_expr(&w.condition);
            for e in w.bounds_prechecks.iter().flat_map(HirBoundsPrecheck::exprs) {
                v.visit_expr(e);
            }
            v.visit_block(&w.body);
        }
        HirStmtKind::DoWhile(dw) => {
            v.visit_block(&dw.body);
            v.visit_expr(&dw.condition);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(s) = &fl.init {
                v.visit_stmt(s);
            }
            for e in fl
                .bounds_prechecks
                .iter()
                .flat_map(HirBoundsPrecheck::exprs)
            {
                v.visit_expr(e);
            }
            if let Some(c) = &fl.condition {
                v.visit_expr(c);
            }
            if let Some(u) = &fl.update {
                v.visit_expr(u);
            }
            v.visit_block(&fl.body);
        }
        HirStmtKind::ForOf(fo) => {
            v.visit_for_pattern(&fo.pattern);
            v.visit_expr(&fo.iterable);
            for e in fo
                .bounds_prechecks
                .iter()
                .flat_map(HirBoundsPrecheck::exprs)
            {
                v.visit_expr(e);
            }
            v.visit_block(&fo.body);
        }
        // Leaf cleanup / control stmts: no sub-expression to descend into.
        HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::Break
        | HirStmtKind::Continue => {}
        HirStmtKind::Throw(t) => v.visit_expr(&t.value),
        HirStmtKind::TryCatch(tc) => {
            v.visit_block(&tc.try_block);
            for clause in &tc.catches {
                v.visit_catch_clause(clause);
            }
            if let Some(finally_block) = &tc.finally_block {
                v.visit_block(finally_block);
            }
        }
        HirStmtKind::Synchronized(s) => {
            v.visit_expr(&s.lock);
            v.visit_block(&s.body);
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
            for a in &sc.args {
                v.visit_expr(a);
            }
        }
        HirStmtKind::Block(b) => v.visit_block(b),
        HirStmtKind::ArrayFill(af) => {
            v.visit_expr(&af.dst);
            v.visit_expr(&af.range.lo);
            v.visit_expr(&af.range.hi);
            v.visit_expr(&af.value);
        }
        HirStmtKind::ArrayCopy(ac) => {
            v.visit_expr(&ac.dst);
            v.visit_expr(&ac.src);
            v.visit_expr(&ac.range.lo);
            v.visit_expr(&ac.range.hi);
        }
        HirStmtKind::ArrayMove(am) => {
            v.visit_expr(&am.dst);
            v.visit_expr(&am.src);
            v.visit_expr(&am.range.lo);
            v.visit_expr(&am.range.hi);
        }
        HirStmtKind::NestedItem(item) => v.visit_nested_item(item),
        HirStmtKind::Error => {}
    }
}

pub fn walk_hir_lvalue<V: HirVisit + ?Sized>(v: &mut V, lvalue: &HirLValue) {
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

pub fn walk_hir_catch_clause<V: HirVisit + ?Sized>(v: &mut V, clause: &HirCatchClause) {
    v.visit_block(&clause.body);
}

pub fn walk_hir_match_arm<V: HirVisit + ?Sized>(v: &mut V, arm: &HirMatchArm) {
    walk_hir_pattern(v, &arm.pattern);
    if let Some(guard) = &arm.guard {
        v.visit_expr(guard);
    }
    v.visit_expr(&arm.body);
}

pub fn walk_hir_pattern<V: HirVisit + ?Sized>(v: &mut V, pattern: &HirPattern) {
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
                walk_hir_pattern(v, sub);
            }
        }
        HirPattern::Struct { fields, .. } => {
            for (_, sub) in fields {
                walk_hir_pattern(v, sub);
            }
        }
    }
}

pub fn walk_hir_field_init<V: HirVisit + ?Sized>(v: &mut V, init: &HirFieldInit) {
    v.visit_expr(&init.value);
}
