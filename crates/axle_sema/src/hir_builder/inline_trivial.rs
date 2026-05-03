//! HIR-level inlining of trivial functions.
//!
//! Trivial functions (single-statement body of the shape
//! `return <leaf>` over locals / params / literals / arith) carry
//! the LLVM `alwaysinline` attribute via codegen, but `alwaysinline`
//! only fires once LLVM's inliner pass runs — i.e. at -O1+. At
//! -O0 every call to `lcg(state)` etc. emits a real call + ret
//! pair, which dominates -O0 wallclock for arithmetic-heavy code.
//!
//! This pass runs after AST → HIR construction and replaces
//! `Call(Function(fid), args)` with a substituted clone of the
//! callee's return expression when:
//! - the callee is trivial (same shape `inline_hint::is_trivial`
//!   accepts in codegen), AND
//! - every argument is "pure" (no side effect — literals, local
//!   reads, param reads, bare arithmetic over those). Pure args
//!   can be duplicated when a param is used multiple times in the
//!   body without changing observable behaviour.
//!
//! The pass leaves the original `HirFunction` slot in place.
//! Codegen still emits the body (with `alwaysinline`) so any
//! call site we missed (recursion, dynamic dispatch, …) still
//! compiles. LLVM removes the unused body via DCE at -O1+.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
    HirStmtKind, ParamId,
};

/// Public entry point: walk every function body and inline trivial
/// callee-bodies in place.
///
/// Each substituted subtree gets fresh `HirNodeId`s drawn from
/// `program.next_node_id` so the program-wide "every node id is
/// unique" invariant holds across inlining. Without re-allocation,
/// `f(x) + f(y)` would produce two subtrees sharing every id from
/// `f`'s body and `validate_references` (debug) / `SpanIndex` (LSP)
/// would observe inconsistent or colliding entries.
pub fn run(program: &mut HirProgram) {
    let candidates: Vec<(FunctionId, HirExpr)> = program
        .functions
        .iter()
        .filter_map(|f| trivial_return_expr(f).map(|e| (f.id, e.clone())))
        .collect();
    if candidates.is_empty() {
        return;
    }
    let trivial_bodies: std::collections::HashMap<u32, HirExpr> =
        candidates.into_iter().map(|(id, e)| (id.0, e)).collect();
    // Snapshot the program's id counter into a local, walk, then
    // write back. The walk borrows `&mut program.functions` which
    // would prevent simultaneous `&mut program.next_node_id`.
    let mut next_id = program.next_node_id;
    let mut inliner = TrivialInliner {
        bodies: &trivial_bodies,
        next_node_id: &mut next_id,
    };
    for f in &mut program.functions {
        inliner.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        inliner.visit_block(&mut l.body);
    }
    program.next_node_id = next_id;
}

/// Return the lone `return <leaf>` payload when the function body
/// matches the trivial-inlining shape, else `None`. Mirrors
/// `axle_codegen::hir_codegen::inline_hint::is_trivial` so a
/// function tagged `alwaysinline` at codegen is the same set we
/// inline at HIR.
fn trivial_return_expr(f: &HirFunction) -> Option<&HirExpr> {
    if f.is_native || f.is_async {
        return None;
    }
    if f.body.stmts.len() != 1 || f.body.result.is_some() {
        return None;
    }
    let HirStmtKind::Return(Some(expr)) = &f.body.stmts[0].kind else {
        return None;
    };
    if !is_trivial_leaf(expr) {
        return None;
    }
    Some(expr)
}

/// `true` when `e` is a pure leaf the inliner may duplicate without
/// changing program behaviour. Side-effecting shapes (calls,
/// allocations, branches) are excluded.
fn is_trivial_leaf(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::This => true,
        HirExprKind::Unary(u) => is_trivial_leaf(&u.operand),
        HirExprKind::ArithBinary(ab) => is_trivial_leaf(&ab.lhs) && is_trivial_leaf(&ab.rhs),
        HirExprKind::CmpBinary(cb) => is_trivial_leaf(&cb.lhs) && is_trivial_leaf(&cb.rhs),
        HirExprKind::BitBinary(bb) => is_trivial_leaf(&bb.lhs) && is_trivial_leaf(&bb.rhs),
        _ => false,
    }
}

struct TrivialInliner<'a> {
    bodies: &'a std::collections::HashMap<u32, HirExpr>,
    next_node_id: &'a mut u32,
}

impl<'a> HirVisitMut for TrivialInliner<'a> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // `spawn fn(args)` requires the immediate inner expression
        // to stay a `Call` — codegen dispatches to the spawn-with-
        // args path by pattern-matching on it. Walk arg sub-trees
        // for the inner Call so deeper inlining still happens, but
        // leave the Call itself untouched.
        if let HirExprKind::Spawn(inner) = &mut expr.kind {
            if let HirExprKind::Call(call) = &mut inner.kind {
                for arg in &mut call.args {
                    self.visit_expr(arg);
                }
                return;
            }
        }
        // Walk children first so nested calls are inlined bottom-up
        // and the substituted shape is what the outer pass sees.
        walk_hir_expr_mut(self, expr);
        try_inline_call(expr, self.bodies, self.next_node_id);
    }
}

/// If `expr` is a `Call(Function(fid), args)` whose callee is in
/// `bodies` AND every arg is pure, replace `expr.kind` with the
/// substituted body. The substituted subtree carries fresh
/// `HirNodeId`s drawn from `next_node_id`.
fn try_inline_call(
    expr: &mut HirExpr,
    bodies: &std::collections::HashMap<u32, HirExpr>,
    next_node_id: &mut u32,
) {
    let HirExprKind::Call(call) = &expr.kind else {
        return;
    };
    let HirCallTarget::Function(fid) = call.target else {
        return;
    };
    let Some(body) = bodies.get(&fid.0) else {
        return;
    };
    if !call.args.iter().all(is_pure_arg) {
        return;
    }
    let inlined = substitute_params(body, &call.args, next_node_id);
    // `substitute_params` → `renumber_in_place` already allocated a
    // fresh `HirNodeId` for the substituted root. Reuse it instead of
    // grabbing yet another id from `next_node_id` (the previous code
    // allocated **two** ids per inlined call site for the same node;
    // half of them ended up assigned to nothing because `inlined.id`
    // was discarded).
    expr.id = inlined.id;
    expr.kind = inlined.kind;
}

/// `true` for arguments cheap to duplicate: no allocation, no
/// call, no branch. Subset of `is_trivial_leaf` because we treat
/// the *callee body* shape (which the inliner controls) and the
/// *argument expressions* (user-supplied) under the same purity
/// rules.
fn is_pure_arg(e: &HirExpr) -> bool {
    is_trivial_leaf(e)
}

/// Clone `body` while replacing every `Param(idx)` with a clone of
/// `args[idx]`, then re-allocate every `HirNodeId` in the resulting
/// subtree from `next_node_id`. Two passes:
///
/// 1. [`rewrite_params_in_place`] swaps `Param(idx)` nodes for
///    cloned arg subtrees. Arg subtrees keep their original ids
///    here — they get fresh ones in the second pass.
/// 2. [`renumber_in_place`] walks the substituted tree and replaces
///    every node id, drawing from `next_node_id`. Both
///    body-original nodes and arg-substituted nodes get unique ids
///    so the program-wide uniqueness invariant holds.
///
/// The body's HIR shape is small (single arith tree) so the
/// recursive walk has bounded depth.
fn substitute_params(body: &HirExpr, args: &[HirExpr], next_node_id: &mut u32) -> HirExpr {
    let mut out = body.clone();
    rewrite_params_in_place(&mut out, args);
    renumber_in_place(&mut out, next_node_id);
    out
}

fn rewrite_params_in_place(expr: &mut HirExpr, args: &[HirExpr]) {
    if let HirExprKind::Param(id) = expr.kind {
        if let Some(arg) = arg_for_param(id, args) {
            *expr = arg.clone();
            return;
        }
    }
    // Recurse through arithmetic / comparison / bitwise / unary
    // children so nested `Param(idx)` references are substituted.
    match &mut expr.kind {
        HirExprKind::Unary(u) => rewrite_params_in_place(&mut u.operand, args),
        HirExprKind::ArithBinary(ab) => {
            rewrite_params_in_place(&mut ab.lhs, args);
            rewrite_params_in_place(&mut ab.rhs, args);
        }
        HirExprKind::CmpBinary(cb) => {
            rewrite_params_in_place(&mut cb.lhs, args);
            rewrite_params_in_place(&mut cb.rhs, args);
        }
        HirExprKind::BitBinary(bb) => {
            rewrite_params_in_place(&mut bb.lhs, args);
            rewrite_params_in_place(&mut bb.rhs, args);
        }
        _ => {}
    }
}

/// Replace every `HirNodeId` in `expr` (and recursively, every
/// trivial-leaf descendant) with a fresh id drawn from
/// `next_node_id`. Match arms mirror `is_trivial_leaf` /
/// `rewrite_params_in_place` — adding a new variant to the
/// trivial-leaf whitelist requires updating all three sites.
fn renumber_in_place(expr: &mut HirExpr, next_node_id: &mut u32) {
    expr.id = HirNodeId::new(*next_node_id);
    *next_node_id += 1;
    match &mut expr.kind {
        HirExprKind::Unary(u) => renumber_in_place(&mut u.operand, next_node_id),
        HirExprKind::ArithBinary(ab) => {
            renumber_in_place(&mut ab.lhs, next_node_id);
            renumber_in_place(&mut ab.rhs, next_node_id);
        }
        HirExprKind::CmpBinary(cb) => {
            renumber_in_place(&mut cb.lhs, next_node_id);
            renumber_in_place(&mut cb.rhs, next_node_id);
        }
        HirExprKind::BitBinary(bb) => {
            renumber_in_place(&mut bb.lhs, next_node_id);
            renumber_in_place(&mut bb.rhs, next_node_id);
        }
        // Leaves in the trivial-leaf whitelist — no children to
        // recurse into; the id reassignment above is enough.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::This => {}
        // Variants outside the trivial-leaf whitelist — `is_trivial_leaf`
        // rejects these upstream so `try_inline_call` never feeds them
        // here. Listed explicitly (no `_ =>`) so adding a new
        // `HirExprKind` variant forces a compile-time decision: if the
        // new variant joins the trivial-leaf whitelist with children,
        // it must move into one of the recursing arms above; otherwise
        // it stays here. Without exhaustivity, a wildcard would
        // silently skip recursion and reintroduce the duplicate-id bug
        // PR2.2 fixed.
        HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::LogicBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::Block(_)
        | HirExprKind::If(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc(_)
        | HirExprKind::RefcountDec(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::Error => {}
    }
}

/// Find the call argument matching a callee `Param(id)`. Sema
/// numbers params sequentially starting at 0, mirroring positional
/// args, so the lookup is `args[id.0]` when present. A miss means
/// the callee referenced a param outside its arity — defensive
/// `None` keeps the inlining safe by not substituting.
fn arg_for_param(id: ParamId, args: &[HirExpr]) -> Option<&HirExpr> {
    args.get(id.0 as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, FunctionId, HirArithBinary, HirBlock, HirCallExpr, HirFunctionKind, HirNodeId,
        HirParameter, HirStmt, HirType,
    };

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn param(idx: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(idx)),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    fn lcg_like(id: FunctionId) -> HirFunction {
        // fn lcg(state : i32) : i32 { return state + 7; }
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(add(param(0), lit(7)))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        HirFunction {
            kind: HirFunctionKind::Free,
            id,
            name: "lcg".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "state".into(),
                ty: HirType::I32,
                ownership: axle_common::OwnershipKind::Borrowed,
                span: Span::dummy(),
                noalias: false,
                slot_class: axle_hir::SlotClass::default(),
            }],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn detects_trivial_function() {
        let f = lcg_like(FunctionId::new(0));
        assert!(trivial_return_expr(&f).is_some());
    }

    #[test]
    fn rejects_non_trivial_function() {
        let mut f = lcg_like(FunctionId::new(0));
        f.is_native = true;
        assert!(trivial_return_expr(&f).is_none());
    }

    #[test]
    fn substitutes_param_with_arg() {
        let body = add(param(0), lit(7));
        let mut next_id = 100;
        let result = substitute_params(&body, &[lit(99)], &mut next_id);
        let HirExprKind::ArithBinary(ab) = &result.kind else {
            panic!("expected arith");
        };
        assert!(matches!(ab.lhs.kind, HirExprKind::IntLiteral(99)));
        assert!(matches!(ab.rhs.kind, HirExprKind::IntLiteral(7)));
        // Renumbering allocated 3 fresh ids: outer ArithBinary, lhs, rhs.
        assert_eq!(next_id, 103);
    }

    #[test]
    fn run_inlines_trivial_call() {
        let lcg = lcg_like(FunctionId::new(0));
        // fn main() : i32 { return lcg(3); }
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![lit(3)],
            }),
        );
        let main_fn = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut program = HirProgram::new();
        program.functions.push(lcg);
        program.functions.push(main_fn);
        run(&mut program);

        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!();
        };
        let HirExprKind::ArithBinary(ab) = &ret.kind else {
            panic!(
                "call should have been replaced by `3 + 7`, got {:?}",
                ret.kind
            );
        };
        assert!(matches!(ab.lhs.kind, HirExprKind::IntLiteral(3)));
        assert!(matches!(ab.rhs.kind, HirExprKind::IntLiteral(7)));
    }
}
