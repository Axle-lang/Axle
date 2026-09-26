//! Read-only `HirVisit` trait + `walk_hir_*` helpers. The mutable
//! mirror lives in [`super::visit_mut`]; the two halves are kept
//! strictly parallel so adding a new HIR variant updates both walkers
//! in lockstep.

use crate::expr::{
    CaptureSource, HirCallTarget, HirExpr, HirExprKind, HirFieldInit, HirLValue, HirMatchArm,
};
use crate::pattern::HirPattern;
use crate::program::{HirFunction, HirLambda, HirProgram};
use crate::stmt::{
    HirBlock, HirBoundsPrecheck, HirCatchClause, HirElse, HirForPattern, HirResourceDecl, HirStmt,
    HirStmtKind, NestedItemRef,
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
        HirStmtKind::FreeArray { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::ReclaimSlot { place, .. } => v.visit_expr(place),
        HirStmtKind::StringFree(e) | HirStmtKind::MutexDestroy(e) => v.visit_expr(e),
        HirStmtKind::CloseStdlibHandle { handle, .. } => v.visit_expr(handle),
        HirStmtKind::StackDtor { ptr, .. } => v.visit_expr(ptr),
        HirStmtKind::DropOwnedObject { ptr, .. } => v.visit_expr(ptr),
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

pub fn walk_hir_expr<V: HirVisit + ?Sized>(v: &mut V, expr: &HirExpr) {
    match &expr.kind {
        // The address is an ordinary place expression and every walker that
        // reads or rewrites places must reach it.
        HirExprKind::Prefetch(inner) => v.visit_expr(inner),
        // Leaves.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::SelfExpr
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Error => {}
        // A closure is a hoisted-body leaf; its captures are read here.
        HirExprKind::Closure(c) => c
            .captures
            .iter()
            .for_each(|capture| v.visit_capture_source(&capture.source)),
        // Sub-expression holders.
        HirExprKind::EnumCtor { payload, .. } => {
            for arg in payload {
                v.visit_expr(arg);
            }
        }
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
            // An indirect call carries its callee as an expression (a
            // function value); descend into it so every walker sees the read.
            if let HirCallTarget::Indirect(callee) = &c.target {
                v.visit_expr(callee);
            }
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
        HirExprKind::MallocArray(m) => {
            v.visit_expr(&m.count);
            // The superseded buffer and the preserved count are ordinary
            // expressions of this body: a walk that skipped them would leave
            // an id-remap or a reference validation blind to a live subtree.
            if let Some(r) = m.supersedes.as_ref() {
                v.visit_expr(&r.old);
                v.visit_expr(&r.preserved);
            }
        }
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
        HirExprKind::HeapArrayInit { elements, .. } => {
            for e in elements {
                v.visit_expr(e);
            }
        }
        HirExprKind::ArrayConcat {
            segments,
            strategy: _,
            copy_inc: _,
            atomicity: _,
        } => {
            segments.iter().for_each(|s| v.visit_expr(s.inner()));
        }
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok: _,
            strategy: _,
            fill_byte: _,
            headered: _,
        } => {
            v.visit_expr(value);
            v.visit_expr(count);
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => v.visit_block(b),
        HirExprKind::Ternary(c) => {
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
        // The scrutinee is a *type*, not an expression — only the arm
        // bodies are HIR exprs to descend into.
        HirExprKind::MatchType(m) => {
            for arm in &m.arms {
                v.visit_expr(&arm.body);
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
        HirExprKind::ArrayLen(l) => v.visit_expr(&l.receiver),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner)
        | HirExprKind::Spawn(inner) => v.visit_expr(inner),
        HirExprKind::TryUnwrapShared(u) => v.visit_expr(&u.inner),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            v.visit_expr(inner)
        }
        HirExprKind::Cast(c) => v.visit_expr(&c.expr),
        HirExprKind::TypeCheck(t) => v.visit_expr(&t.expr),
        HirExprKind::Await(a) => v.visit_expr(&a.future),
        HirExprKind::TaskIsAlive(task) => v.visit_expr(task),
        HirExprKind::FutureIsDone(fut) => v.visit_expr(fut),
        HirExprKind::AwaitTimeout(at) => {
            v.visit_expr(&at.future);
            v.visit_expr(&at.millis);
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &cc.args {
                v.visit_expr(a);
            }
        }
        HirExprKind::JoinCreate(jc) => {
            v.visit_expr(&jc.futures);
        }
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

pub fn walk_hir_resource_decl<V: HirVisit + ?Sized>(v: &mut V, resource: &HirResourceDecl) {
    v.visit_expr(&resource.init);
}
