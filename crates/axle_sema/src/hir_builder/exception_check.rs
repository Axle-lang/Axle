//! HIR-based checked-exception analysis (E0005).
//!
//! Replaces the AST-walking `analyzer::pass4_exceptions` (audit V4
//! §18 Phase G.4). For each function, verifies that every call to a
//! callee that declares `throws X` is either:
//!
//! 1. Wrapped in a `try-catch` whose catch clause covers `X`, or
//! 2. Inside a function that also declares `throws X`.
//!
//! Reports [`ErrorCode::E0005`] otherwise.
//!
//! Works only for `HirCallTarget::Function(id)` — method calls,
//! constructor invocations via `new`, and import calls are not yet
//! covered (matches the legacy scope).

use crate::error::{ErrorCode, SemanticError};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
    HirType, HirTypeDef, TypeId,
};
use std::collections::HashSet;

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        let own: HashSet<String> = f
            .throws
            .iter()
            .filter_map(|t| type_name(program, t))
            .collect();
        let mut catch_stack: Vec<HashSet<String>> = Vec::new();
        check_block(program, &f.body, &own, &mut catch_stack, errors);
    }
}

fn check_block(
    program: &HirProgram,
    block: &HirBlock,
    own: &HashSet<String>,
    catch_stack: &mut Vec<HashSet<String>>,
    errors: &mut Vec<SemanticError>,
) {
    for s in &block.stmts {
        check_stmt(program, s, own, catch_stack, errors);
    }
    if let Some(e) = &block.result {
        check_expr(program, e, own, catch_stack, errors);
    }
}

fn check_stmt(
    program: &HirProgram,
    stmt: &HirStmt,
    own: &HashSet<String>,
    catch_stack: &mut Vec<HashSet<String>>,
    errors: &mut Vec<SemanticError>,
) {
    match &stmt.kind {
        HirStmtKind::TryCatch(tc) => {
            let caught: HashSet<String> = tc
                .catches
                .iter()
                .filter_map(|c| type_name(program, &c.exception_type))
                .collect();
            catch_stack.push(caught);
            check_block(program, &tc.try_block, own, catch_stack, errors);
            for c in &tc.catches {
                check_block(program, &c.body, own, catch_stack, errors);
            }
            catch_stack.pop();
        }
        HirStmtKind::Expression(e) | HirStmtKind::Throw(e) | HirStmtKind::Free(e) => {
            check_expr(program, e, own, catch_stack, errors);
        }
        HirStmtKind::Return(Some(e)) => check_expr(program, e, own, catch_stack, errors),
        HirStmtKind::Return(None) => {}
        HirStmtKind::VariableDecl(v) => {
            if let Some(init) = &v.init {
                check_expr(program, init, own, catch_stack, errors);
            }
        }
        HirStmtKind::If(i) => {
            check_expr(program, &i.condition, own, catch_stack, errors);
            check_block(program, &i.then_block, own, catch_stack, errors);
            if let Some(b) = &i.else_block {
                check_block(program, b, own, catch_stack, errors);
            }
            if let Some(ei) = &i.else_if {
                check_stmt(program, ei, own, catch_stack, errors);
            }
        }
        HirStmtKind::While(w) => {
            check_expr(program, &w.condition, own, catch_stack, errors);
            check_block(program, &w.body, own, catch_stack, errors);
        }
        HirStmtKind::DoWhile(dw) => {
            check_block(program, &dw.body, own, catch_stack, errors);
            check_expr(program, &dw.condition, own, catch_stack, errors);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                check_stmt(program, init, own, catch_stack, errors);
            }
            if let Some(c) = &fl.condition {
                check_expr(program, c, own, catch_stack, errors);
            }
            if let Some(u) = &fl.update {
                check_expr(program, u, own, catch_stack, errors);
            }
            check_block(program, &fl.body, own, catch_stack, errors);
        }
        HirStmtKind::ForOf(fo) => {
            check_expr(program, &fo.iterable, own, catch_stack, errors);
            check_block(program, &fo.body, own, catch_stack, errors);
        }
        HirStmtKind::ForIn(fi) => {
            check_expr(program, &fi.iterable, own, catch_stack, errors);
            check_block(program, &fi.body, own, catch_stack, errors);
        }
        HirStmtKind::Switch(sw) => {
            check_expr(program, &sw.value, own, catch_stack, errors);
            for case in &sw.cases {
                check_block(program, &case.body, own, catch_stack, errors);
            }
            if let Some(d) = &sw.default {
                check_block(program, d, own, catch_stack, errors);
            }
        }
        HirStmtKind::Block(b) => check_block(program, b, own, catch_stack, errors),
        HirStmtKind::TryResources(tr) => {
            for r in &tr.resources {
                check_expr(program, &r.init, own, catch_stack, errors);
            }
            check_block(program, &tr.body, own, catch_stack, errors);
        }
        HirStmtKind::Synchronized(sy) => {
            if let Some(l) = &sy.lock {
                check_expr(program, l, own, catch_stack, errors);
            }
            check_block(program, &sy.body, own, catch_stack, errors);
        }
        HirStmtKind::Defer(inner) => check_stmt(program, inner, own, catch_stack, errors),
        HirStmtKind::SuperCall(sc) => {
            for a in &sc.args {
                check_expr(program, a, own, catch_stack, errors);
            }
        }
        HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Unset(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

fn check_expr(
    program: &HirProgram,
    expr: &HirExpr,
    own: &HashSet<String>,
    catch_stack: &[HashSet<String>],
    errors: &mut Vec<SemanticError>,
) {
    match &expr.kind {
        HirExprKind::Call(c) => {
            // Check callee's throws against our coverage.
            if let HirCallTarget::Function(fid) = &c.target {
                if let Some(callee) = program.functions.get(fid.0 as usize) {
                    for thrown in &callee.throws {
                        if let Some(name) = type_name(program, thrown) {
                            if !is_covered(&name, own, catch_stack) {
                                errors.push(SemanticError::new(
                                    ErrorCode::E0005,
                                    format!(
                                        "Call to `{}` may throw `{}`, which is neither \
                                         caught nor declared in this function's \
                                         `throws` clause.",
                                        callee.name, name
                                    ),
                                    expr.span,
                                ));
                            }
                        }
                    }
                }
            }
            for a in &c.args {
                check_expr(program, a, own, catch_stack, errors);
            }
        }
        HirExprKind::ArithBinary(b) => {
            check_expr(program, &b.lhs, own, catch_stack, errors);
            check_expr(program, &b.rhs, own, catch_stack, errors);
        }
        HirExprKind::CmpBinary(b) => {
            check_expr(program, &b.lhs, own, catch_stack, errors);
            check_expr(program, &b.rhs, own, catch_stack, errors);
        }
        HirExprKind::LogicBinary(b) => {
            check_expr(program, &b.lhs, own, catch_stack, errors);
            check_expr(program, &b.rhs, own, catch_stack, errors);
        }
        HirExprKind::BitBinary(b) => {
            check_expr(program, &b.lhs, own, catch_stack, errors);
            check_expr(program, &b.rhs, own, catch_stack, errors);
        }
        HirExprKind::RangeBinary(r) => {
            check_expr(program, &r.lo, own, catch_stack, errors);
            check_expr(program, &r.hi, own, catch_stack, errors);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                check_expr(program, p, own, catch_stack, errors);
            }
        }
        HirExprKind::Unary(u) => check_expr(program, &u.operand, own, catch_stack, errors),
        HirExprKind::Field(f) => check_expr(program, &f.receiver, own, catch_stack, errors),
        HirExprKind::Index(i) => {
            check_expr(program, &i.receiver, own, catch_stack, errors);
            check_expr(program, &i.idx, own, catch_stack, errors);
        }
        HirExprKind::HeapAlloc(a)
        | HirExprKind::StackAlloc(a)
        | HirExprKind::SharedAlloc(a) => {
            for arg in &a.args {
                check_expr(program, arg, own, catch_stack, errors);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                check_expr(program, arg, own, catch_stack, errors);
            }
        }
        HirExprKind::MallocArray(m) => check_expr(program, &m.count, own, catch_stack, errors),
        HirExprKind::StructInit(s) => {
            for f in &s.fields {
                check_expr(program, &f.value, own, catch_stack, errors);
            }
        }
        HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
            for x in xs {
                check_expr(program, x, own, catch_stack, errors);
            }
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => {
            // AsyncBlock crosses an async boundary, but for MVP
            // treat the same as a plain block (legacy behavior).
            let mut local_stack = catch_stack.to_vec();
            check_block(program, b, own, &mut local_stack, errors);
        }
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            check_expr(program, &c.cond, own, catch_stack, errors);
            check_expr(program, &c.then_expr, own, catch_stack, errors);
            check_expr(program, &c.else_expr, own, catch_stack, errors);
        }
        HirExprKind::Match(m) => {
            check_expr(program, &m.scrutinee, own, catch_stack, errors);
            for arm in &m.arms {
                if let Some(g) = &arm.guard {
                    check_expr(program, g, own, catch_stack, errors);
                }
                check_expr(program, &arm.body, own, catch_stack, errors);
            }
        }
        HirExprKind::Assign(a) => {
            check_expr(program, &a.value, own, catch_stack, errors);
        }
        HirExprKind::Compound(c) => {
            check_expr(program, &c.value, own, catch_stack, errors);
        }
        HirExprKind::IncDec(_) => {}
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner)
        | HirExprKind::Spawn(inner) => check_expr(program, inner, own, catch_stack, errors),
        HirExprKind::Cast(c) => check_expr(program, &c.expr, own, catch_stack, errors),
        HirExprKind::TypeCheck(t) => check_expr(program, &t.expr, own, catch_stack, errors),
        HirExprKind::Await(a) => {
            check_expr(program, &a.future, own, catch_stack, errors);
            if let Some(t) = &a.timeout {
                check_expr(program, t, own, catch_stack, errors);
            }
        }
        // Leaves — no sub-expression walk.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::This
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
    }
}

fn is_covered(thrown: &str, own: &HashSet<String>, catch_stack: &[HashSet<String>]) -> bool {
    own.contains(thrown) || catch_stack.iter().any(|frame| frame.contains(thrown))
}

/// Map a `HirType` representing an exception type to the class name
/// that appears in throws / catches. Peels through HeapOwned /
/// HeapShared / Borrow wrappers that sema sometimes adds around the
/// underlying `User(TypeId)` — matches the legacy `type_name` helper
/// on `AxleType::Named`.
fn type_name(program: &HirProgram, ty: &HirType) -> Option<String> {
    match ty {
        HirType::User(id) => class_name(program, *id),
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            type_name(program, inner)
        }
        _ => None,
    }
}

fn class_name(program: &HirProgram, id: TypeId) -> Option<String> {
    let (_, def) = program.types.iter().find(|(tid, _)| *tid == id)?;
    match def {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Interface { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.clone()),
    }
}
