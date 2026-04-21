//! HIR-based ownership diagnostics (E0280 / E0281).
//!
//! Replaces the AST-walking `analyzer::pass5_ownership::move_analysis`
//! and `borrow_check` (audit V4 §18 Phase G.3). Runs after HIR
//! construction over each `HirFunction` in `HirProgram`:
//!
//! - **E0280 / move analysis**: `own<T>` parameters may be consumed
//!   at most once. We count `HirExprKind::Param(id)` references and
//!   `HirLValue::Param(id)` reads inside the body; if the count for
//!   any `Owned` param is > 1, emit E0280.
//!
//! - **E0281 / borrow check**: `mut<T>` parameters must actually be
//!   mutated in the body (otherwise the `mut<>` qualifier is
//!   misleading). We scan for assignments / compound / inc-dec
//!   whose `HirLValue::Param(id)` matches. Absence → E0281.
//!
//! The checks are conservative MVPs mirroring the legacy behavior;
//! richer dataflow-aware rules will land alongside the CFG
//! analysis in axle_memory.

use crate::error::{ErrorCode, SemanticError};
use axle_ast::OwnershipKind;
use axle_hir::{
    HirAssignExpr, HirBlock, HirCompoundExpr, HirExpr, HirExprKind, HirFunction, HirIncDecExpr,
    HirLValue, HirProgram, HirStmt, HirStmtKind,
};
use std::collections::{HashMap, HashSet};

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        check_owned_params(f, errors);
        check_mut_params(f, errors);
    }
}

// ── E0280: own<T> consumed more than once ──────────────────────────────────

fn check_owned_params(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let owned: Vec<_> = f
        .params
        .iter()
        .filter(|p| p.ownership == OwnershipKind::Owned)
        .collect();
    if owned.is_empty() {
        return;
    }
    let mut counts: HashMap<u32, usize> = HashMap::new();
    count_block(&f.body, &mut counts);

    for p in owned {
        let uses = counts.get(&p.id.0).copied().unwrap_or(0);
        if uses > 1 {
            errors.push(SemanticError::new(
                ErrorCode::E0280,
                format!(
                    "own<{name}> parameter '{name}' used {uses} times; \
                     ownership may only be consumed once",
                    name = p.name,
                    uses = uses,
                ),
                p.span,
            ));
        }
    }
}

fn count_block(b: &HirBlock, counts: &mut HashMap<u32, usize>) {
    for s in &b.stmts {
        count_stmt(s, counts);
    }
    if let Some(e) = &b.result {
        count_expr(e, counts);
    }
}

fn count_stmt(s: &HirStmt, counts: &mut HashMap<u32, usize>) {
    match &s.kind {
        HirStmtKind::Expression(e) | HirStmtKind::Throw(e) | HirStmtKind::Free(e) => {
            count_expr(e, counts);
        }
        HirStmtKind::Return(Some(e)) => count_expr(e, counts),
        HirStmtKind::Return(None) => {}
        HirStmtKind::VariableDecl(v) => {
            if let Some(e) = &v.init {
                count_expr(e, counts);
            }
        }
        HirStmtKind::If(i) => {
            count_expr(&i.condition, counts);
            count_block(&i.then_block, counts);
            if let Some(b) = &i.else_block {
                count_block(b, counts);
            }
            if let Some(ei) = &i.else_if {
                count_stmt(ei, counts);
            }
        }
        HirStmtKind::While(w) => {
            count_expr(&w.condition, counts);
            count_block(&w.body, counts);
        }
        HirStmtKind::DoWhile(dw) => {
            count_block(&dw.body, counts);
            count_expr(&dw.condition, counts);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                count_stmt(init, counts);
            }
            if let Some(c) = &fl.condition {
                count_expr(c, counts);
            }
            if let Some(u) = &fl.update {
                count_expr(u, counts);
            }
            count_block(&fl.body, counts);
        }
        HirStmtKind::ForOf(fo) => {
            count_expr(&fo.iterable, counts);
            count_block(&fo.body, counts);
        }
        HirStmtKind::ForIn(fi) => {
            count_expr(&fi.iterable, counts);
            count_block(&fi.body, counts);
        }
        HirStmtKind::Switch(sw) => {
            count_expr(&sw.value, counts);
            for case in &sw.cases {
                for v in &case.values {
                    count_expr(v, counts);
                }
                count_block(&case.body, counts);
            }
            if let Some(d) = &sw.default {
                count_block(d, counts);
            }
        }
        HirStmtKind::Block(b) => count_block(b, counts),
        HirStmtKind::TryCatch(tc) => {
            count_block(&tc.try_block, counts);
            for c in &tc.catches {
                count_block(&c.body, counts);
            }
        }
        HirStmtKind::TryResources(tr) => {
            for r in &tr.resources {
                count_expr(&r.init, counts);
            }
            count_block(&tr.body, counts);
        }
        HirStmtKind::Synchronized(s) => {
            if let Some(l) = &s.lock {
                count_expr(l, counts);
            }
            count_block(&s.body, counts);
        }
        HirStmtKind::Defer(inner) => count_stmt(inner, counts),
        HirStmtKind::SuperCall(sc) => {
            for a in &sc.args {
                count_expr(a, counts);
            }
        }
        HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Unset(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

fn count_expr(e: &HirExpr, counts: &mut HashMap<u32, usize>) {
    match &e.kind {
        HirExprKind::Param(id) => {
            *counts.entry(id.0).or_insert(0) += 1;
        }
        HirExprKind::Local(_)
        | HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::This
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
        HirExprKind::ArithBinary(b) => {
            count_expr(&b.lhs, counts);
            count_expr(&b.rhs, counts);
        }
        HirExprKind::CmpBinary(b) => {
            count_expr(&b.lhs, counts);
            count_expr(&b.rhs, counts);
        }
        HirExprKind::LogicBinary(b) => {
            count_expr(&b.lhs, counts);
            count_expr(&b.rhs, counts);
        }
        HirExprKind::BitBinary(b) => {
            count_expr(&b.lhs, counts);
            count_expr(&b.rhs, counts);
        }
        HirExprKind::RangeBinary(r) => {
            count_expr(&r.lo, counts);
            count_expr(&r.hi, counts);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                count_expr(p, counts);
            }
        }
        HirExprKind::Unary(u) => count_expr(&u.operand, counts),
        HirExprKind::Call(c) => {
            for a in &c.args {
                count_expr(a, counts);
            }
        }
        HirExprKind::Field(f) => count_expr(&f.receiver, counts),
        HirExprKind::Index(i) => {
            count_expr(&i.receiver, counts);
            count_expr(&i.idx, counts);
        }
        HirExprKind::HeapAlloc(a)
        | HirExprKind::StackAlloc(a)
        | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                count_expr(arg, counts);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                count_expr(arg, counts);
            }
        }
        HirExprKind::MallocArray(m) => count_expr(&m.count, counts),
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
                count_expr(&f.value, counts);
            }
        }
        HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
            for x in xs {
                count_expr(x, counts);
            }
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => count_block(b, counts),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            count_expr(&c.cond, counts);
            count_expr(&c.then_expr, counts);
            count_expr(&c.else_expr, counts);
        }
        HirExprKind::Match(m) => {
            count_expr(&m.scrutinee, counts);
            for arm in &m.arms {
                if let Some(g) = &arm.guard {
                    count_expr(g, counts);
                }
                count_expr(&arm.body, counts);
            }
        }
        HirExprKind::Assign(a) => {
            count_lvalue(&a.target, counts);
            count_expr(&a.value, counts);
        }
        HirExprKind::Compound(c) => {
            count_lvalue(&c.target, counts);
            count_expr(&c.value, counts);
        }
        HirExprKind::IncDec(d) => count_lvalue(&d.target, counts),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner)
        | HirExprKind::Spawn(inner) => count_expr(inner, counts),
        HirExprKind::Cast(c) => count_expr(&c.expr, counts),
        HirExprKind::TypeCheck(t) => count_expr(&t.expr, counts),
        HirExprKind::Await(a) => {
            count_expr(&a.future, counts);
            if let Some(t) = &a.timeout {
                count_expr(t, counts);
            }
        }
    }
}

fn count_lvalue(lv: &HirLValue, counts: &mut HashMap<u32, usize>) {
    match lv {
        HirLValue::Param(id) => {
            *counts.entry(id.0).or_insert(0) += 1;
        }
        HirLValue::Local(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => count_expr(receiver, counts),
        HirLValue::Index { receiver, idx } => {
            count_expr(receiver, counts);
            count_expr(idx, counts);
        }
        HirLValue::Deref(e) => count_expr(e, counts),
    }
}

// ── E0281: mut<T> declared but never mutated ──────────────────────────────

fn check_mut_params(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let muts: Vec<_> = f
        .params
        .iter()
        .filter(|p| p.ownership == OwnershipKind::Mutable)
        .collect();
    if muts.is_empty() {
        return;
    }
    let mut mutated: HashSet<u32> = HashSet::new();
    scan_block_for_mutations(&f.body, &mut mutated);

    for p in muts {
        if !mutated.contains(&p.id.0) {
            errors.push(SemanticError::new(
                ErrorCode::E0281,
                format!(
                    "mut<> parameter '{name}' is never mutated; drop the 'mut<>' qualifier",
                    name = p.name,
                ),
                p.span,
            ));
        }
    }
}

fn scan_block_for_mutations(b: &HirBlock, mutated: &mut HashSet<u32>) {
    for s in &b.stmts {
        scan_stmt_for_mutations(s, mutated);
    }
    if let Some(e) = &b.result {
        scan_expr_for_mutations(e, mutated);
    }
}

fn scan_stmt_for_mutations(s: &HirStmt, mutated: &mut HashSet<u32>) {
    match &s.kind {
        HirStmtKind::Expression(e) | HirStmtKind::Throw(e) | HirStmtKind::Free(e) => {
            scan_expr_for_mutations(e, mutated);
        }
        HirStmtKind::Return(Some(e)) => scan_expr_for_mutations(e, mutated),
        HirStmtKind::Return(None) => {}
        HirStmtKind::VariableDecl(v) => {
            if let Some(e) = &v.init {
                scan_expr_for_mutations(e, mutated);
            }
        }
        HirStmtKind::If(i) => {
            scan_expr_for_mutations(&i.condition, mutated);
            scan_block_for_mutations(&i.then_block, mutated);
            if let Some(b) = &i.else_block {
                scan_block_for_mutations(b, mutated);
            }
            if let Some(ei) = &i.else_if {
                scan_stmt_for_mutations(ei, mutated);
            }
        }
        HirStmtKind::While(w) => {
            scan_expr_for_mutations(&w.condition, mutated);
            scan_block_for_mutations(&w.body, mutated);
        }
        HirStmtKind::DoWhile(dw) => {
            scan_block_for_mutations(&dw.body, mutated);
            scan_expr_for_mutations(&dw.condition, mutated);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                scan_stmt_for_mutations(init, mutated);
            }
            if let Some(c) = &fl.condition {
                scan_expr_for_mutations(c, mutated);
            }
            if let Some(u) = &fl.update {
                scan_expr_for_mutations(u, mutated);
            }
            scan_block_for_mutations(&fl.body, mutated);
        }
        HirStmtKind::ForOf(fo) => {
            scan_expr_for_mutations(&fo.iterable, mutated);
            scan_block_for_mutations(&fo.body, mutated);
        }
        HirStmtKind::ForIn(fi) => {
            scan_expr_for_mutations(&fi.iterable, mutated);
            scan_block_for_mutations(&fi.body, mutated);
        }
        HirStmtKind::Switch(sw) => {
            scan_expr_for_mutations(&sw.value, mutated);
            for case in &sw.cases {
                scan_block_for_mutations(&case.body, mutated);
            }
            if let Some(d) = &sw.default {
                scan_block_for_mutations(d, mutated);
            }
        }
        HirStmtKind::Block(b) => scan_block_for_mutations(b, mutated),
        HirStmtKind::TryCatch(tc) => {
            scan_block_for_mutations(&tc.try_block, mutated);
            for c in &tc.catches {
                scan_block_for_mutations(&c.body, mutated);
            }
        }
        HirStmtKind::TryResources(tr) => {
            for r in &tr.resources {
                scan_expr_for_mutations(&r.init, mutated);
            }
            scan_block_for_mutations(&tr.body, mutated);
        }
        HirStmtKind::Synchronized(sy) => {
            if let Some(l) = &sy.lock {
                scan_expr_for_mutations(l, mutated);
            }
            scan_block_for_mutations(&sy.body, mutated);
        }
        HirStmtKind::Defer(inner) => scan_stmt_for_mutations(inner, mutated),
        HirStmtKind::SuperCall(sc) => {
            for a in &sc.args {
                scan_expr_for_mutations(a, mutated);
            }
        }
        HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Unset(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

fn scan_expr_for_mutations(e: &HirExpr, mutated: &mut HashSet<u32>) {
    match &e.kind {
        HirExprKind::Assign(HirAssignExpr { target, value })
        | HirExprKind::Compound(HirCompoundExpr { target, value, .. }) => {
            mark_lvalue_target(target, mutated);
            scan_expr_for_mutations(value, mutated);
        }
        HirExprKind::IncDec(HirIncDecExpr { target, .. }) => mark_lvalue_target(target, mutated),
        HirExprKind::Call(c) => {
            for a in &c.args {
                scan_expr_for_mutations(a, mutated);
            }
        }
        HirExprKind::ArithBinary(b) => {
            scan_expr_for_mutations(&b.lhs, mutated);
            scan_expr_for_mutations(&b.rhs, mutated);
        }
        HirExprKind::CmpBinary(b) => {
            scan_expr_for_mutations(&b.lhs, mutated);
            scan_expr_for_mutations(&b.rhs, mutated);
        }
        HirExprKind::LogicBinary(b) => {
            scan_expr_for_mutations(&b.lhs, mutated);
            scan_expr_for_mutations(&b.rhs, mutated);
        }
        HirExprKind::BitBinary(b) => {
            scan_expr_for_mutations(&b.lhs, mutated);
            scan_expr_for_mutations(&b.rhs, mutated);
        }
        HirExprKind::RangeBinary(r) => {
            scan_expr_for_mutations(&r.lo, mutated);
            scan_expr_for_mutations(&r.hi, mutated);
        }
        HirExprKind::Unary(u) => scan_expr_for_mutations(&u.operand, mutated),
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => {
            scan_block_for_mutations(b, mutated);
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            scan_expr_for_mutations(&c.cond, mutated);
            scan_expr_for_mutations(&c.then_expr, mutated);
            scan_expr_for_mutations(&c.else_expr, mutated);
        }
        HirExprKind::Match(m) => {
            scan_expr_for_mutations(&m.scrutinee, mutated);
            for arm in &m.arms {
                if let Some(g) = &arm.guard {
                    scan_expr_for_mutations(g, mutated);
                }
                scan_expr_for_mutations(&arm.body, mutated);
            }
        }
        HirExprKind::Field(f) => scan_expr_for_mutations(&f.receiver, mutated),
        HirExprKind::Index(i) => {
            scan_expr_for_mutations(&i.receiver, mutated);
            scan_expr_for_mutations(&i.idx, mutated);
        }
        HirExprKind::Cast(c) => scan_expr_for_mutations(&c.expr, mutated),
        HirExprKind::TypeCheck(t) => scan_expr_for_mutations(&t.expr, mutated),
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                scan_expr_for_mutations(p, mutated);
            }
        }
        HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
            for x in xs {
                scan_expr_for_mutations(x, mutated);
            }
        }
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
                scan_expr_for_mutations(&f.value, mutated);
            }
        }
        HirExprKind::HeapAlloc(a)
        | HirExprKind::StackAlloc(a)
        | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                scan_expr_for_mutations(arg, mutated);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                scan_expr_for_mutations(arg, mutated);
            }
        }
        HirExprKind::MallocArray(m) => scan_expr_for_mutations(&m.count, mutated),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner)
        | HirExprKind::Spawn(inner) => scan_expr_for_mutations(inner, mutated),
        HirExprKind::Await(a) => {
            scan_expr_for_mutations(&a.future, mutated);
            if let Some(t) = &a.timeout {
                scan_expr_for_mutations(t, mutated);
            }
        }
        HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::This
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
    }
}

fn mark_lvalue_target(lv: &HirLValue, mutated: &mut HashSet<u32>) {
    match lv {
        HirLValue::Param(id) => {
            mutated.insert(id.0);
        }
        HirLValue::Local(_) | HirLValue::Error => {}
        HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {
            // Indirect mutations aren't tracked against the root param;
            // matches the legacy borrow_check behavior.
        }
    }
}
