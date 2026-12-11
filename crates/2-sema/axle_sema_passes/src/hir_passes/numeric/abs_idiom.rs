//! Statement-pair peephole: the abs-after-modulo idiom
//! (`v = e % c; if v < 0 { v = -v; }`, assign or decl form) collapses to one
//! statement calling the synthesised `abs` builtin, which codegen routes to
//! `@llvm.abs.iN` (`axle_codegen_lowering::builtins`).
//!
//! [`super::peephole`] folds expressions; this folds a **statement pair**, because
//! the idiom is two statements over one local and no single expression carries it.
//!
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
use axle_common::IntKind;
use axle_hir_core::ids::{BuiltinId, LocalId};
use axle_hir_core::ops::{ArithOp, CmpOp, UnaryOp};
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{
    HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, OperatorRef,
};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    // Without an `abs` builtin there is nothing to rewrite; the builtin table is
    // append-only, so this arm is a missing entry, not a crash.
    let Some(abs_id) = builtins::id_for(fn_name::ABS) else {
        return;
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
    // Signed only: `abs` reads its operand as two's complement, so an
    // unsigned remainder above the signed range would come back negated.
    if !m.ty.int_kind().is_some_and(IntKind::is_signed) {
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
            })
        }
        HirStmtKind::Expression(expr) => {
            let HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(local),
                value,
            }) = &expr.kind
            else {
                return None;
            };
            let divisor = value.as_operator().and_then(match_mod_divisor)?;
            Some(Intro {
                local: *local,
                ty: expr.ty.clone(),
                mod_expr: (**value).clone(),
                divisor,
            })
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
            cb.op == CmpOp::Less && cb.lhs.is_local(target) && is_int_literal_zero(&cb.rhs)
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
            is_int_literal_zero(&ab.lhs) && ab.rhs.is_local(target)
        }
        OperatorRef::Unary(u) if u.op == UnaryOp::Neg => u.operand.is_local(target),
        _ => false,
    }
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
    // Reuse the original `VariableDecl` payload and swap only the init.
    if let HirStmtKind::VariableDecl(orig) = &intro_stmt.kind {
        let new_decl = HirVariableDecl {
            local: orig.local,
            name: orig.name.clone(),
            ty: orig.ty.clone(),
            init: Some(call),
            mutability: orig.mutability.clone(),
        };
        return HirStmt::new(HirStmtKind::VariableDecl(new_decl), intro_stmt.span);
    }
    if let HirStmtKind::Expression(orig_expr) = &intro_stmt.kind {
        let assign = HirExpr::new(
            orig_expr.id,
            orig_expr.span,
            m.ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(m.local),
                value: Box::new(call),
            }),
        );
        return HirStmt::new(HirStmtKind::Expression(assign), intro_stmt.span);
    }
    // `match_intro` accepts only the two shapes above; declining the rewrite is
    // the safe answer for anything else.
    intro_stmt.clone()
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirFunction;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;
    use crate::tests::{analyze_code, analyze_code_without_transforms, count_stmts, user_fn};
    use crate::Transform;

    /// Calls to the `abs` builtin anywhere in `f`'s body.
    fn abs_calls(f: &HirFunction) -> usize {
        struct Count(usize);
        impl HirVisit for Count {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Builtin(id),
                    ..
                }) = &e.kind
                {
                    if builtins::name_for(*id) == Some(fn_name::ABS) {
                        self.0 += 1;
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut count = Count(0);
        count.visit_block(&f.body);
        count.0
    }

    fn is_if(kind: &HirStmtKind) -> bool {
        matches!(kind, HirStmtKind::If(_))
    }

    const SIGNED_DECL: &str = "fn f(a : i32) : i32 {
    var v : i32 = a % 10;
    if (v < 0) {
        v = 0 - v;
    }
    return v;
}
";

    /// The declaration form of the pair becomes one `let` calling `abs`; the
    /// guard that tested the sign is gone.
    #[test]
    fn test_abs_idiom_decl_pair_collapses_to_one_abs_call() {
        let program = analyze_code(SIGNED_DECL).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            0,
            "the guard is folded into the call"
        );
        assert_eq!(
            abs_calls(user_fn(&program, "f")),
            1,
            "one abs call replaces the pair"
        );
    }

    /// The assignment form, `v = e % c` over an earlier declaration, collapses
    /// the same way.
    #[test]
    fn test_abs_idiom_assign_pair_collapses_to_one_abs_call() {
        let src = "fn f(a : i32) : i32 {
    var v : i32 = 0;
    v = a % 10;
    if (v < 0) {
        v = 0 - v;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            0,
            "the guard is folded into the call"
        );
        assert_eq!(
            abs_calls(user_fn(&program, "f")),
            1,
            "one abs call replaces the pair"
        );
    }

    /// The same collapse at a 64-bit width: the width is read from the local,
    /// not assumed to be `i32`.
    #[test]
    fn test_abs_idiom_i64_pair_collapses_to_one_abs_call() {
        let src = "fn f(a : i64) : i64 {
    var v : i64 = a % 10;
    if (v < 0) {
        v = 0 - v;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(count_stmts(&program, "f", is_if), 0);
        assert_eq!(abs_calls(user_fn(&program, "f")), 1);
    }

    /// A divisor that is a local is not known to be positive, and `srem` by a
    /// non-positive value is not known to produce a defined remainder, so the
    /// pair stays as written.
    #[test]
    fn test_abs_idiom_non_literal_divisor_keeps_the_guard() {
        let src = "fn f(a : i32, d : i32) : i32 {
    var v : i32 = a % d;
    if (v < 0) {
        v = 0 - v;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(count_stmts(&program, "f", is_if), 1, "the guard survives");
        assert_eq!(
            abs_calls(user_fn(&program, "f")),
            0,
            "no abs call is introduced"
        );
    }

    /// A negative literal divisor is refused by the same positivity gate.
    #[test]
    fn test_abs_idiom_negative_literal_divisor_keeps_the_guard() {
        let src = "fn f(a : i32) : i32 {
    var v : i32 = a % -5;
    if (v < 0) {
        v = 0 - v;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(count_stmts(&program, "f", is_if), 1, "the guard survives");
    }

    /// An `else` arm means the guarded value is not exactly `|v|`.
    #[test]
    fn test_abs_idiom_pair_with_an_else_arm_keeps_the_guard() {
        let src = "fn f(a : i32) : i32 {
    var v : i32 = a % 10;
    if (v < 0) {
        v = 0 - v;
    } else {
        v = v + 1;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            1,
            "an else arm keeps the if"
        );
        assert_eq!(abs_calls(user_fn(&program, "f")), 0);
    }

    /// A guarded body that does something other than negate the local is not
    /// the idiom.
    #[test]
    fn test_abs_idiom_guard_that_does_not_negate_keeps_the_guard() {
        let src = "fn f(a : i32) : i32 {
    var v : i32 = a % 10;
    if (v < 0) {
        v = v + 1;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            1,
            "the body is not a negation"
        );
    }

    /// A guard that tests a different local says nothing about the remainder.
    #[test]
    fn test_abs_idiom_guard_on_another_local_keeps_the_guard() {
        let src = "fn f(a : i32, w : i32) : i32 {
    var v : i32 = a % 10;
    if (w < 0) {
        v = 0 - v;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            1,
            "the guard tests `w`, not `v`"
        );
    }

    /// An unsigned remainder can exceed the signed range. The collapse hands
    /// the value to a signed `abs`, which would read such a remainder as
    /// negative, so an unsigned local must keep its guard.
    #[test]
    fn test_abs_idiom_unsigned_local_keeps_the_guard() {
        let src = "fn f(a : u32) : u32 {
    var v : u32 = a % 3000000000;
    if (v < 0) {
        v = 0 - v;
    }
    return v;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            1,
            "an unsigned remainder must not be read through a signed abs"
        );
    }

    /// A pair nested in an outer branch is collapsed too: the walk is bottom-up
    /// through nested blocks, and the outer guard is untouched.
    #[test]
    fn test_abs_idiom_pair_inside_an_outer_branch_collapses() {
        let src = "fn f(a : i32, c : bool) : i32 {
    var r : i32 = 0;
    if (c) {
        var v : i32 = a % 10;
        if (v < 0) {
            v = 0 - v;
        }
        r = v;
    }
    return r;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            1,
            "only the outer `if (c)` remains"
        );
        assert_eq!(abs_calls(user_fn(&program, "f")), 1);
    }

    /// The rewritten call takes the original remainder as its only argument,
    /// so the modulo is computed exactly as written.
    #[test]
    fn test_abs_idiom_call_argument_is_the_original_remainder() {
        let program = analyze_code_without_transforms(SIGNED_DECL, &[Transform::StrengthReduce])
            .expect("the fixture compiles");
        let f = user_fn(&program, "f");
        let HirStmtKind::VariableDecl(decl) = &f.body.stmts[0].kind else {
            panic!("the collapsed pair leaves the declaration first");
        };
        let init = decl
            .init
            .as_ref()
            .expect("the declaration keeps its initialiser");
        let HirExprKind::Call(call) = &init.kind else {
            panic!("the initialiser is the abs call, got {:?}", init.kind);
        };
        let [argument] = call.args.as_slice() else {
            panic!("abs takes exactly one argument");
        };
        assert!(
            matches!(&argument.kind, HirExprKind::ArithBinary(ab) if ab.op == ArithOp::Mod),
            "the argument is the original remainder, got {:?}",
            argument.kind
        );
    }

    /// Running the pass on a program it already collapsed finds no pair left
    /// and changes nothing.
    #[test]
    fn test_abs_idiom_second_run_finds_nothing_left_to_collapse() {
        let mut program = analyze_code_without_transforms(SIGNED_DECL, &[Transform::Peephole])
            .expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_if),
            1,
            "with the peephole row off the source pair is still present"
        );
        run(&mut program);
        assert_eq!(
            count_stmts(&program, "f", is_if),
            0,
            "the first run collapses it"
        );
        run(&mut program);
        assert_eq!(
            count_stmts(&program, "f", is_if),
            0,
            "a collapsed pair is not a pair again"
        );
        assert_eq!(abs_calls(user_fn(&program, "f")), 1);
    }
}
