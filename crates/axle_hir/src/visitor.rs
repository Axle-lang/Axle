//! HIR visitors — `HirVisit` (read-only) and `HirVisitMut` (in-place).
//!
//! One exhaustive walker exposed, each pass implements only the
//! hooks it cares about. Default implementations delegate to free
//! `walk_hir_*` functions that match exhaustively on every variant;
//! adding a new `HirExprKind` / `HirStmtKind` variant forces a
//! compile error in the walker until handled, so passes cannot
//! silently drop new shapes.

use crate::expr::{HirCallTarget, HirExpr, HirExprKind, HirFieldInit, HirLValue, HirMatchArm};
use crate::pattern::HirPattern;
use crate::program::{HirFunction, HirLambda, HirProgram};
use crate::stmt::{
    HirBlock, HirCatchClause, HirForPattern, HirResourceDecl, HirStmt, HirStmtKind, HirSwitchCase,
    NestedItemRef,
};

// === Read-only visitor ===

/// Traverses a HIR tree without modifying it.
///
/// Each `visit_*` method has a default implementation that calls the
/// matching `walk_hir_*` free function. Override only the hooks you
/// care about.
pub trait HirVisit {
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

    fn visit_catch_clause(&mut self, clause: &HirCatchClause) {
        walk_hir_catch_clause(self, clause);
    }

    fn visit_switch_case(&mut self, case: &HirSwitchCase) {
        walk_hir_switch_case(self, case);
    }

    fn visit_match_arm(&mut self, arm: &HirMatchArm) {
        walk_hir_match_arm(self, arm);
    }

    fn visit_field_init(&mut self, init: &HirFieldInit) {
        walk_hir_field_init(self, init);
    }

    fn visit_resource_decl(&mut self, resource: &HirResourceDecl) {
        walk_hir_resource_decl(self, resource);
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
            if let Some(b) = &i.else_block {
                v.visit_block(b);
            }
            if let Some(ei) = &i.else_if {
                v.visit_stmt(ei);
            }
        }
        HirStmtKind::While(w) => {
            v.visit_expr(&w.condition);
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
            v.visit_block(&fo.body);
        }
        HirStmtKind::ForIn(fi) => {
            v.visit_for_pattern(&fi.pattern);
            v.visit_expr(&fi.iterable);
            v.visit_block(&fi.body);
        }
        HirStmtKind::Switch(sw) => {
            v.visit_expr(&sw.value);
            for case in &sw.cases {
                v.visit_switch_case(case);
            }
            if let Some(d) = &sw.default {
                v.visit_block(d);
            }
        }
        HirStmtKind::Break | HirStmtKind::Continue | HirStmtKind::Unset(_) => {}
        HirStmtKind::Throw(e) => v.visit_expr(e),
        HirStmtKind::TryCatch(tc) => {
            v.visit_block(&tc.try_block);
            for clause in &tc.catches {
                v.visit_catch_clause(clause);
            }
        }
        HirStmtKind::TryResources(tr) => {
            for r in &tr.resources {
                v.visit_resource_decl(r);
            }
            v.visit_block(&tr.body);
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(l) = &s.lock {
                v.visit_expr(l);
            }
            v.visit_block(&s.body);
        }
        HirStmtKind::Defer(inner) => v.visit_stmt(inner),
        HirStmtKind::Free(e) => v.visit_expr(e),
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
        HirStmtKind::NestedItem(item) => v.visit_nested_item(item),
        HirStmtKind::Error => {}
    }
}

pub fn walk_hir_expr<V: HirVisit + ?Sized>(v: &mut V, expr: &HirExpr) {
    match &expr.kind {
        // Leaves.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::This
        | HirExprKind::Lambda(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Error => {}

        // Sub-expression holders.
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => v.visit_expr(&f.receiver),
        HirExprKind::TupleAccess { base, .. } => v.visit_expr(base),
        HirExprKind::Index(i) => {
            v.visit_expr(&i.receiver);
            v.visit_expr(&i.idx);
        }
        HirExprKind::ArithBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            v.visit_expr(&b.lhs);
            v.visit_expr(&b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            v.visit_expr(&r.lo);
            v.visit_expr(&r.hi);
        }
        HirExprKind::NullCoalesce(nc) => {
            v.visit_expr(&nc.lhs);
            v.visit_expr(&nc.rhs);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                v.visit_expr(p);
            }
        }
        HirExprKind::Unary(u) => v.visit_expr(&u.operand),
        HirExprKind::Call(c) => {
            v.visit_call_target(&c.target);
            for a in &c.args {
                v.visit_expr(a);
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                v.visit_expr(arg);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                v.visit_expr(arg);
            }
        }
        HirExprKind::MallocArray(m) => v.visit_expr(&m.count),
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
                v.visit_field_init(f);
            }
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for e in elems {
                v.visit_expr(e);
            }
        }
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok: _,
        } => {
            v.visit_expr(value);
            v.visit_expr(count);
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => v.visit_block(b),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            v.visit_expr(&c.cond);
            v.visit_expr(&c.then_expr);
            v.visit_expr(&c.else_expr);
        }
        HirExprKind::Match(m) => {
            v.visit_expr(&m.scrutinee);
            for arm in &m.arms {
                v.visit_match_arm(arm);
            }
        }
        HirExprKind::Assign(a) => {
            v.visit_lvalue(&a.target);
            v.visit_expr(&a.value);
        }
        HirExprKind::Compound(c) => {
            v.visit_lvalue(&c.target);
            v.visit_expr(&c.value);
        }
        HirExprKind::IncDec(d) => v.visit_lvalue(&d.target),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner)
        | HirExprKind::Spawn(inner) => v.visit_expr(inner),
        HirExprKind::Cast(c) => v.visit_expr(&c.expr),
        HirExprKind::TypeCheck(t) => v.visit_expr(&t.expr),
        HirExprKind::Await(a) => {
            v.visit_expr(&a.future);
            if let Some(t) = &a.timeout {
                v.visit_expr(t);
            }
        }
    }
}

pub fn walk_hir_lvalue<V: HirVisit + ?Sized>(v: &mut V, lvalue: &HirLValue) {
    match lvalue {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => v.visit_expr(receiver),
        HirLValue::Index { receiver, idx } => {
            v.visit_expr(receiver);
            v.visit_expr(idx);
        }
        HirLValue::Deref(inner) => v.visit_expr(inner),
    }
}

pub fn walk_hir_catch_clause<V: HirVisit + ?Sized>(v: &mut V, clause: &HirCatchClause) {
    v.visit_block(&clause.body);
}

pub fn walk_hir_switch_case<V: HirVisit + ?Sized>(v: &mut V, case: &HirSwitchCase) {
    for value in &case.values {
        v.visit_expr(value);
    }
    v.visit_block(&case.body);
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
        | HirPattern::NullLiteral
        | HirPattern::Unsupported(_) => {}
        HirPattern::IntRange { lo, hi, .. } => {
            v.visit_expr(lo);
            v.visit_expr(hi);
        }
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

pub fn walk_hir_resource_decl<V: HirVisit + ?Sized>(v: &mut V, resource: &HirResourceDecl) {
    v.visit_expr(&resource.init);
}

// === Mutable visitor ===

/// In-place HIR visitor. Mirrors [`HirVisit`] but receives `&mut`
/// references, so passes like refcount-insert and storage-rewrite
/// can modify the tree without an auxiliary sidecar map.
pub trait HirVisitMut {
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

    fn visit_catch_clause(&mut self, clause: &mut HirCatchClause) {
        walk_hir_catch_clause_mut(self, clause);
    }

    fn visit_switch_case(&mut self, case: &mut HirSwitchCase) {
        walk_hir_switch_case_mut(self, case);
    }

    fn visit_match_arm(&mut self, arm: &mut HirMatchArm) {
        walk_hir_match_arm_mut(self, arm);
    }

    fn visit_field_init(&mut self, init: &mut HirFieldInit) {
        walk_hir_field_init_mut(self, init);
    }

    fn visit_resource_decl(&mut self, resource: &mut HirResourceDecl) {
        walk_hir_resource_decl_mut(self, resource);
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
            if let Some(b) = &mut i.else_block {
                v.visit_block(b);
            }
            if let Some(ei) = &mut i.else_if {
                v.visit_stmt(ei);
            }
        }
        HirStmtKind::While(w) => {
            v.visit_expr(&mut w.condition);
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
            v.visit_block(&mut fo.body);
        }
        HirStmtKind::ForIn(fi) => {
            v.visit_for_pattern(&mut fi.pattern);
            v.visit_expr(&mut fi.iterable);
            v.visit_block(&mut fi.body);
        }
        HirStmtKind::Switch(sw) => {
            v.visit_expr(&mut sw.value);
            for case in sw.cases.iter_mut() {
                v.visit_switch_case(case);
            }
            if let Some(d) = &mut sw.default {
                v.visit_block(d);
            }
        }
        HirStmtKind::Break | HirStmtKind::Continue | HirStmtKind::Unset(_) => {}
        HirStmtKind::Throw(e) => v.visit_expr(e),
        HirStmtKind::TryCatch(tc) => {
            v.visit_block(&mut tc.try_block);
            for clause in tc.catches.iter_mut() {
                v.visit_catch_clause(clause);
            }
        }
        HirStmtKind::TryResources(tr) => {
            for r in tr.resources.iter_mut() {
                v.visit_resource_decl(r);
            }
            v.visit_block(&mut tr.body);
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(l) = &mut s.lock {
                v.visit_expr(l);
            }
            v.visit_block(&mut s.body);
        }
        HirStmtKind::Defer(inner) => v.visit_stmt(inner),
        HirStmtKind::Free(e) => v.visit_expr(e),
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
        HirStmtKind::NestedItem(item) => v.visit_nested_item(item),
        HirStmtKind::Error => {}
    }
}

pub fn walk_hir_expr_mut<V: HirVisitMut + ?Sized>(v: &mut V, expr: &mut HirExpr) {
    match &mut expr.kind {
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::This
        | HirExprKind::Lambda(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Error => {}

        HirExprKind::Field(f) | HirExprKind::SafeField(f) => v.visit_expr(&mut f.receiver),
        HirExprKind::TupleAccess { base, .. } => v.visit_expr(base),
        HirExprKind::Index(i) => {
            v.visit_expr(&mut i.receiver);
            v.visit_expr(&mut i.idx);
        }
        HirExprKind::ArithBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::CmpBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::LogicBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::BitBinary(b) => {
            v.visit_expr(&mut b.lhs);
            v.visit_expr(&mut b.rhs);
        }
        HirExprKind::RangeBinary(r) => {
            v.visit_expr(&mut r.lo);
            v.visit_expr(&mut r.hi);
        }
        HirExprKind::NullCoalesce(nc) => {
            v.visit_expr(&mut nc.lhs);
            v.visit_expr(&mut nc.rhs);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                v.visit_expr(p);
            }
        }
        HirExprKind::Unary(u) => v.visit_expr(&mut u.operand),
        HirExprKind::Call(c) => {
            v.visit_call_target(&mut c.target);
            for a in c.args.iter_mut() {
                v.visit_expr(a);
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in a.args.iter_mut() {
                v.visit_expr(arg);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in a.args.iter_mut() {
                v.visit_expr(arg);
            }
        }
        HirExprKind::MallocArray(m) => v.visit_expr(&mut m.count),
        HirExprKind::StructInit(s) => {
            for f in s.fields.iter_mut() {
                v.visit_field_init(f);
            }
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for e in elems {
                v.visit_expr(e);
            }
        }
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok: _,
        } => {
            v.visit_expr(value);
            v.visit_expr(count);
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => v.visit_block(b),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            v.visit_expr(&mut c.cond);
            v.visit_expr(&mut c.then_expr);
            v.visit_expr(&mut c.else_expr);
        }
        HirExprKind::Match(m) => {
            v.visit_expr(&mut m.scrutinee);
            for arm in m.arms.iter_mut() {
                v.visit_match_arm(arm);
            }
        }
        HirExprKind::Assign(a) => {
            v.visit_lvalue(&mut a.target);
            v.visit_expr(&mut a.value);
        }
        HirExprKind::Compound(c) => {
            v.visit_lvalue(&mut c.target);
            v.visit_expr(&mut c.value);
        }
        HirExprKind::IncDec(d) => v.visit_lvalue(&mut d.target),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner)
        | HirExprKind::Spawn(inner) => v.visit_expr(inner),
        HirExprKind::Cast(c) => v.visit_expr(&mut c.expr),
        HirExprKind::TypeCheck(t) => v.visit_expr(&mut t.expr),
        HirExprKind::Await(a) => {
            v.visit_expr(&mut a.future);
            if let Some(t) = &mut a.timeout {
                v.visit_expr(t);
            }
        }
    }
}

pub fn walk_hir_lvalue_mut<V: HirVisitMut + ?Sized>(v: &mut V, lvalue: &mut HirLValue) {
    match lvalue {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => v.visit_expr(receiver),
        HirLValue::Index { receiver, idx } => {
            v.visit_expr(receiver);
            v.visit_expr(idx);
        }
        HirLValue::Deref(inner) => v.visit_expr(inner),
    }
}

pub fn walk_hir_catch_clause_mut<V: HirVisitMut + ?Sized>(v: &mut V, clause: &mut HirCatchClause) {
    v.visit_block(&mut clause.body);
}

pub fn walk_hir_switch_case_mut<V: HirVisitMut + ?Sized>(v: &mut V, case: &mut HirSwitchCase) {
    for value in &mut case.values {
        v.visit_expr(value);
    }
    v.visit_block(&mut case.body);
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
        | HirPattern::NullLiteral
        | HirPattern::Unsupported(_) => {}
        HirPattern::IntRange { lo, hi, .. } => {
            v.visit_expr(lo);
            v.visit_expr(hi);
        }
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

pub fn walk_hir_resource_decl_mut<V: HirVisitMut + ?Sized>(
    v: &mut V,
    resource: &mut HirResourceDecl,
) {
    v.visit_expr(&mut resource.init);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::HirExprKind;
    use crate::ids::HirNodeId;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

    /// Counts IntLiteral nodes to exercise the read-only walker.
    #[derive(Default)]
    struct IntCounter {
        n: usize,
    }

    impl HirVisit for IntCounter {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if matches!(expr.kind, HirExprKind::IntLiteral(_)) {
                self.n += 1;
            }
            walk_hir_expr(self, expr);
        }
    }

    #[test]
    fn counts_int_literal_in_arith_tree() {
        let one = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let two = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(2),
        );
        let sum = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(crate::expr::HirArithBinary {
                op: crate::ops::ArithOp::Add,
                lhs: Box::new(one),
                rhs: Box::new(two),
            }),
        );

        let mut c = IntCounter::default();
        c.visit_expr(&sum);
        // One root ArithBinary that descends into two IntLiterals.
        assert_eq!(c.n, 2);
    }

    /// Renames every IntLiteral's value to `0` to exercise the
    /// mutable walker.
    struct IntZeroer;

    impl HirVisitMut for IntZeroer {
        fn visit_expr(&mut self, expr: &mut HirExpr) {
            if let HirExprKind::IntLiteral(v) = &mut expr.kind {
                *v = 0;
            }
            walk_hir_expr_mut(self, expr);
        }
    }

    #[test]
    fn mutable_walker_rewrites_literals() {
        let mut lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        IntZeroer.visit_expr(&mut lit);
        assert!(matches!(lit.kind, HirExprKind::IntLiteral(0)));
    }

    /// Records the order in which `visit_expr_post` fires, proving
    /// (a) it runs for every node the default `visit_expr` walks,
    /// (b) the order is post-order (children before parents).
    #[derive(Default)]
    struct PostOrderRecorder {
        seen: Vec<u32>,
    }

    impl HirVisit for PostOrderRecorder {
        fn visit_expr_post(&mut self, expr: &HirExpr) {
            self.seen.push(expr.id.0);
        }
    }

    #[test]
    fn visit_expr_post_fires_post_order() {
        let one = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let two = HirExpr::new(
            HirNodeId::new(11),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(2),
        );
        let sum = HirExpr::new(
            HirNodeId::new(12),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(crate::expr::HirArithBinary {
                op: crate::ops::ArithOp::Add,
                lhs: Box::new(one),
                rhs: Box::new(two),
            }),
        );

        let mut r = PostOrderRecorder::default();
        r.visit_expr(&sum);

        // Children fire before the parent — that's the contract
        // distinguishing `visit_expr_post` from `visit_expr`.
        assert_eq!(r.seen, vec![10, 11, 12]);
    }
}
