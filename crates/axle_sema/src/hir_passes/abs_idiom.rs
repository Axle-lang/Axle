//! Statement-pair peephole: rewrite the abs-after-modulo idiom into
//! a single call to the synthesised `abs` builtin.
//!
//! The pattern shows up everywhere LCG-style PRNGs feed a positive
//! array index:
//!
//! ```text
//! let v = e % c;        // dividend possibly negative → srem
//! if v < 0 { v = -v; }  // fold back into [0, |c|)
//! ```
//!
//! and likewise on the assign side:
//!
//! ```text
//! v = e % c;
//! if v < 0 { v = -v; }
//! ```
//!
//! Both pairs collapse to a single statement whose RHS is
//! `Call(Builtin(abs), [e % c])`. Codegen routes `Builtin(abs)` to
//! `@llvm.abs.iN` (see `axle_codegen::hir_codegen::builtins`).
//!
//! Soundness gates (mirrored from the retired codegen-side
//! `srem_abs_peephole`):
//!
//!   * The induction variable's HIR type must be a signed integer
//!     (`i8 / i16 / i32 / i64`). Unsigned and floating-point modulo
//!     don't share the abs semantics.
//!   * The divisor must be a *positive* integer literal: srem is UB
//!     for `c == 0`, and the proof that `srem(x, c) ∈ [-(|c|-1),|c|-1]`
//!     never reaches `INT_MIN` (so `@llvm.abs` with
//!     `is_int_min_poison = false` is safe) only holds for `c > 0`.
//!   * The negation form is matched as `0 - v` or `-v`. The if must
//!     have neither an `else` nor an `else if` — adding either could
//!     write a different value to `v`.
//!
//! The matching code lives in sema (the source-level shape is what
//! we're recognising), and codegen sees only the post-rewrite
//! single-statement form.

use axle_common::abi::fn_name;
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    ArithOp, BuiltinId, CmpOp, HirAssignExpr, HirBlock, HirCallExpr, HirCallTarget, HirExpr,
    HirExprKind, HirIfStmt, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, HirVariableDecl,
    LocalId, OperatorRef, UnaryOp,
};

pub(super) fn run(program: &mut HirProgram) {
    let abs_id = match abs_builtin_id() {
        Some(id) => id,
        // No `abs` builtin registered → nothing to rewrite. Should
        // never happen in production (`BUILTIN_NAMES` is append-only)
        // but a missing entry must not panic the pipeline.
        None => return,
    };
    let mut p = AbsIdiom { abs_id };
    p.visit_program(program);
}

/// Resolve `BuiltinId` for `fn_name::ABS` once per pipeline run.
fn abs_builtin_id() -> Option<BuiltinId> {
    axle_hir::builtins::BUILTIN_NAMES
        .iter()
        .position(|n| *n == fn_name::ABS)
        .map(|i| BuiltinId::new(i as u32))
}

struct AbsIdiom {
    abs_id: BuiltinId,
}

impl HirVisitMut for AbsIdiom {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Recurse into nested blocks first so inner pairs collapse
        // before the outer scan looks at them. Mirrors the
        // bottom-up walk used by `peephole`.
        walk_hir_block_mut(self, block);
        rewrite_block(block, self.abs_id);
    }
}

/// Single linear pass over `block.stmts`. When statement `i` is the
/// modulo intro and `i+1` is the abs-shaped if, replace `stmts[i]`
/// with the rewritten form and drop `stmts[i+1]`.
fn rewrite_block(block: &mut HirBlock, abs_id: BuiltinId) {
    let mut i = 0;
    while i + 1 < block.stmts.len() {
        if let Some(rewritten) = try_rewrite_pair(&block.stmts[i], &block.stmts[i + 1], abs_id) {
            block.stmts[i] = rewritten;
            block.stmts.remove(i + 1);
            // Don't advance `i` — the freshly rewritten stmt is a
            // single VariableDecl/Assign; the next pair starts at
            // (i, i+1) just like before, and a shape miss there will
            // bump `i` normally.
        }
        i += 1;
    }
}

/// Try the full match. Returns `Some(stmt)` on success, with `stmt`
/// being a `VariableDecl` / `Expression(Assign)` whose RHS is
/// `Call(Builtin(abs), [e % c])`.
fn try_rewrite_pair(intro: &HirStmt, follower: &HirStmt, abs_id: BuiltinId) -> Option<HirStmt> {
    let m = match_intro(intro)?;
    if !match_abs_if(follower, m.local) {
        return None;
    }
    if !m.ty.is_integer() {
        return None;
    }
    if !is_positive_int_literal(&m.divisor) {
        return None;
    }
    Some(rewrite(intro, &m, abs_id))
}

struct Intro {
    local: LocalId,
    ty: HirType,
    /// The `e % c` expression — kept whole so the rewritten call's
    /// argument preserves the original span / node id / type.
    mod_expr: HirExpr,
    divisor: HirExpr,
    /// `true` for `let v = …`, `false` for `v = …`.
    is_decl: bool,
}

fn match_intro(stmt: &HirStmt) -> Option<Intro> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            ty,
            init: Some(init),
            ..
        }) => {
            let divisor = init.as_operator().and_then(match_mod_divisor)?;
            Some(Intro {
                local: *local,
                ty: ty.clone(),
                mod_expr: init.clone(),
                divisor,
                is_decl: true,
            })
        }
        HirStmtKind::Expression(expr) => {
            if let HirExprKind::Assign(HirAssignExpr { target, value }) = &expr.kind {
                let HirLValue::Local(local) = target else {
                    return None;
                };
                let divisor = value.as_operator().and_then(match_mod_divisor)?;
                Some(Intro {
                    local: *local,
                    ty: expr.ty.clone(),
                    mod_expr: (**value).clone(),
                    divisor,
                    is_decl: false,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn match_mod_divisor(op: OperatorRef) -> Option<HirExpr> {
    match op {
        OperatorRef::Arith(ab) if ab.op == ArithOp::Mod => Some((*ab.rhs).clone()),
        OperatorRef::Arith(_)
        | OperatorRef::Cmp(_)
        | OperatorRef::Logic(_)
        | OperatorRef::Bit(_)
        | OperatorRef::Range(_)
        | OperatorRef::StringConcat(_)
        | OperatorRef::Unary(_) => None,
    }
}

fn match_abs_if(stmt: &HirStmt, target: LocalId) -> bool {
    let HirStmtKind::If(HirIfStmt {
        condition,
        then_block,
        else_block,
        else_if,
    }) = &stmt.kind
    else {
        return false;
    };
    if else_block.is_some() || else_if.is_some() {
        return false;
    }
    if !condition
        .as_operator()
        .is_some_and(|op| is_local_lt_zero(op, target))
    {
        return false;
    }
    is_solo_negation_assign(then_block, target)
}

fn is_local_lt_zero(op: OperatorRef, target: LocalId) -> bool {
    match op {
        OperatorRef::Cmp(cb) => {
            cb.op == CmpOp::Less
                && is_local_with_id(&cb.lhs, target)
                && is_int_literal_zero(&cb.rhs)
        }
        OperatorRef::Arith(_)
        | OperatorRef::Logic(_)
        | OperatorRef::Bit(_)
        | OperatorRef::Range(_)
        | OperatorRef::StringConcat(_)
        | OperatorRef::Unary(_) => false,
    }
}

fn is_solo_negation_assign(block: &HirBlock, target: LocalId) -> bool {
    let assign_expr = match (block.stmts.as_slice(), block.result.as_ref()) {
        ([only], None) => match &only.kind {
            HirStmtKind::Expression(expr) => expr,
            _ => return false,
        },
        ([], Some(expr)) => expr.as_ref(),
        _ => return false,
    };
    let HirExprKind::Assign(HirAssignExpr { target: lv, value }) = &assign_expr.kind else {
        return false;
    };
    let HirLValue::Local(id) = lv else {
        return false;
    };
    if *id != target {
        return false;
    }
    value
        .as_operator()
        .is_some_and(|op| is_negation_of(op, target))
}

fn is_negation_of(op: OperatorRef, target: LocalId) -> bool {
    match op {
        OperatorRef::Arith(ab) if ab.op == ArithOp::Sub => {
            is_int_literal_zero(&ab.lhs) && is_local_with_id(&ab.rhs, target)
        }
        OperatorRef::Unary(u) if u.op == UnaryOp::Neg => is_local_with_id(&u.operand, target),
        _ => false,
    }
}

fn is_local_with_id(expr: &HirExpr, target: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == target)
}

fn is_int_literal_zero(expr: &HirExpr) -> bool {
    expr.as_int_literal() == Some(0)
}

fn is_positive_int_literal(expr: &HirExpr) -> bool {
    expr.as_int_literal().is_some_and(|n| n > 0)
}

/// Build the rewritten `let` / assign whose RHS is
/// `Call(Builtin(abs), [mod_expr])`. The intro stmt is reused for
/// span / node id / mutability so diagnostics keep pointing at the
/// source `let v = …` line.
fn rewrite(intro_stmt: &HirStmt, m: &Intro, abs_id: BuiltinId) -> HirStmt {
    let call = HirExpr::new(
        m.mod_expr.id,
        m.mod_expr.span,
        m.ty.clone(),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Builtin(abs_id),
            args: vec![m.mod_expr.clone()],
            callee_span: m.mod_expr.span,
            effect: Default::default(),
        }),
    );
    if m.is_decl {
        // Reuse the original VariableDecl payload (mutability,
        // name, local id) and just swap the init. `match_intro` only
        // sets `is_decl=true` for a VariableDecl intro; if that ever
        // failed to hold, declining the rewrite (returning the stmt
        // unchanged) is always correct — this is an optimization pass.
        let HirStmtKind::VariableDecl(orig) = &intro_stmt.kind else {
            return intro_stmt.clone();
        };
        let new_decl = HirVariableDecl {
            local: orig.local,
            name: orig.name.clone(),
            ty: orig.ty.clone(),
            init: Some(call),
            mutability: orig.mutability.clone(),
        };
        HirStmt::new(HirStmtKind::VariableDecl(new_decl), intro_stmt.span)
    } else {
        // `match_intro` only sets `is_decl=false` for an Expression
        // intro; declining the rewrite is the safe fallback.
        let HirStmtKind::Expression(orig_expr) = &intro_stmt.kind else {
            return intro_stmt.clone();
        };
        let assign = HirExpr::new(
            orig_expr.id,
            orig_expr.span,
            m.ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(m.local),
                value: Box::new(call),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), intro_stmt.span)
    }
}
