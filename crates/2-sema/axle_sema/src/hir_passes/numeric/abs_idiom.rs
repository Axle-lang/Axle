//! Statement-pair peephole: the abs-after-modulo idiom
//! (`v = e % c; if v < 0 { v = -v; }`, assign or decl form) collapses to one
//! statement calling the synthesised `abs` builtin, which codegen routes to
//! `@llvm.abs.iN` (`axle_codegen::hir_codegen::builtins`).
//!
//! [`super::peephole`] folds expressions; this folds a **statement pair**, because
//! the idiom is two statements over one local and no single expression carries it.
//! The pair is matched in either the assignment or the declaration form, and the
//! collapse lifts the negation into the call.
//!
//! Three soundness gates, all required and all declining toward leaving the `if`
//! as written:
//! - the local is a **signed integer** — on an unsigned value `v < 0` is never
//!   true, so the idiom does not arise;
//! - the divisor is a **positive integer literal** — `srem` is UB at 0, and only
//!   `c > 0` bounds the remainder away from `INT_MIN` (`INT_MIN % -1` traps), so a
//!   non-positive divisor is not known to have produced a defined `v`;
//! - the negation is `0 - v` / `-v`, under an `if` with **no `else`**, so the
//!   guarded value is exactly `|v|`.
//!
//! The builtin is synthesised once (the `abs` entry the lowering registers), so the
//! collapse introduces no new function and the call it emits is a plain direct
//! call codegen already knows.
//!
//! Entry: a pre-check row sharing the `peephole` toggle, on an `HirProgram` whose
//! bodies still carry the source-level pair. Exit: the pair replaced by one
//! statement. It carries no fact past itself, so the row's `PassTier::Lower`
//! records its position ahead of the verifiers, not a dependency.

use axle_common::abi::fn_name;
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    builtins, ArithOp, BuiltinId, CmpOp, HirAssignExpr, HirBlock, HirCallExpr, HirCallTarget,
    HirExpr, HirExprKind, HirIfStmt, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType,
    HirVariableDecl, LocalId, NodeIdAllocator, OperatorRef, UnaryOp,
};

pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let abs_id = match abs_builtin_id() {
        Some(id) => id,
        // No `abs` builtin registered → nothing to rewrite. Should
        // never happen in production (the `BUILTINS` table is
        // append-only) but a missing entry must not panic the pipeline.
        None => return,
    };
    // Own the allocator: the rewrite wraps the modulo it matched in a
    // fabricated `Call(abs, …)`, and the wrapper needs an id of its own —
    // sharing the argument's would put the same id on a parent and its
    // child, which the identity-keyed analyses read as one node.
    let mut ids = program.take_node_id_allocator();
    let mut p = AbsIdiom {
        abs_id,
        ids: &mut ids,
    };
    p.visit_program(program);
    program.restore_node_id_allocator(ids);
}

/// Resolve `BuiltinId` for `fn_name::ABS` once per pipeline run.
fn abs_builtin_id() -> Option<BuiltinId> {
    builtins::id_for(fn_name::ABS)
}

struct AbsIdiom<'a> {
    abs_id: BuiltinId,
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for AbsIdiom<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Recurse into nested blocks first so inner pairs collapse
        // before the outer scan looks at them. Mirrors the
        // bottom-up walk used by `peephole`.
        walk_hir_block_mut(self, block);
        rewrite_block(block, self.abs_id, self.ids);
    }
}

/// Single linear pass over `block.stmts`. When statement `i` is the
/// modulo intro and `i+1` is the abs-shaped if, replace `stmts[i]`
/// with the rewritten form and drop `stmts[i+1]`.
fn rewrite_block(block: &mut HirBlock, abs_id: BuiltinId, ids: &mut NodeIdAllocator) {
    let mut i = 0;
    while i + 1 < block.stmts.len() {
        if let Some(rewritten) = try_rewrite_pair(&block.stmts[i], &block.stmts[i + 1], abs_id, ids)
        {
            block.stmts[i] = rewritten;
            block.stmts.remove(i + 1);
            // The merged statement's init is now `Call(abs, …)`, never a
            // top-level `Mod`, so it can never re-match as an intro — the
            // `i += 1` below moves on to the next window with no rewrite lost.
        }
        i += 1;
    }
}

/// Try the full match. Returns `Some(stmt)` on success, with `stmt`
/// being a `VariableDecl` / `Expression(Assign)` whose RHS is
/// `Call(Builtin(abs), [e % c])`.
fn try_rewrite_pair(
    intro: &HirStmt,
    follower: &HirStmt,
    abs_id: BuiltinId,
    ids: &mut NodeIdAllocator,
) -> Option<HirStmt> {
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
    Some(rewrite(intro, &m, abs_id, ids))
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
    let HirStmtKind::If(if_stmt) = &stmt.kind else {
        return false;
    };
    if if_stmt.has_else() {
        return false;
    }
    let HirIfStmt {
        condition,
        then_block,
        ..
    } = if_stmt;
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
/// span / mutability so diagnostics keep pointing at the source
/// `let v = …` line; the call is a node the source does not have, so it
/// takes a fresh id and only borrows the span.
fn rewrite(
    intro_stmt: &HirStmt,
    m: &Intro,
    abs_id: BuiltinId,
    ids: &mut NodeIdAllocator,
) -> HirStmt {
    let call = HirExpr::new(
        ids.fresh(),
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
        // Reuse the original `VariableDecl` payload and swap only the init:
        // `match_intro` sets `is_decl` only for a `VariableDecl` intro, and
        // declining the rewrite when that fails is always correct.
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
