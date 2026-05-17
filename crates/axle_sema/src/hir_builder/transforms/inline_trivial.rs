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
    if !expr.is_pure_arith_leaf() {
        return None;
    }
    Some(expr)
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
/// call, no branch. The callee body and the call args share the
/// same purity gate — both consult [`HirExpr::is_pure_arith_leaf`].
fn is_pure_arg(e: &HirExpr) -> bool {
    e.is_pure_arith_leaf()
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
    // The trivial-leaf whitelist + its child shape lives on
    // `HirExpr::trivial_leaf_children_mut`. `try_inline_call` already
    // rejected expressions outside the whitelist via
    // `is_pure_arith_leaf`, so an `Option::None` here means the
    // callee body included a non-whitelisted variant — defensive
    // no-op keeps the inlining safe.
    if let Some(children) = expr.trivial_leaf_children_mut() {
        for child in children {
            rewrite_params_in_place(child, args);
        }
    }
}

/// Replace every `HirNodeId` in `expr` (and recursively, every
/// trivial-leaf descendant) with a fresh id drawn from
/// `next_node_id`. The whitelist + recursion shape is centralised
/// on [`HirExpr::trivial_leaf_children_mut`] — a new variant joining
/// the whitelist updates a single match arm there, not three
/// scattered visitors.
fn renumber_in_place(expr: &mut HirExpr, next_node_id: &mut u32) {
    expr.id = HirNodeId::new(*next_node_id);
    *next_node_id += 1;
    if let Some(children) = expr.trivial_leaf_children_mut() {
        for child in children {
            renumber_in_place(child, next_node_id);
        }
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
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
            }],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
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

    fn hash_step_like(id: FunctionId) -> HirFunction {
        // fn hashStep(h : i32, v : i32) : i32 { return h * 31 + v; }
        let h_mul_31 = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Mul,
                lhs: Box::new(param(0)),
                rhs: Box::new(lit(31)),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(add(h_mul_31, param(1)))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        HirFunction {
            kind: HirFunctionKind::Free,
            id,
            name: "hashStep".into(),
            params: vec![
                HirParameter {
                    id: ParamId::new(0),
                    name: "h".into(),
                    ty: HirType::I32,
                    ownership: axle_common::OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    noalias: false,
                    slot_class: axle_hir::SlotClass::default(),
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "v".into(),
                    ty: HirType::I32,
                    ownership: axle_common::OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    noalias: false,
                    slot_class: axle_hir::SlotClass::default(),
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                },
            ],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
        }
    }

    /// `N2-HIGH-01` regression — the audit suspected that multi-param
    /// trivial functions (like `hashStep(h, v) → h*31 + v`) were
    /// rejected. Confirm here that the inliner accepts them: the
    /// `is_pure_arith_leaf` gate is shape-based, not arity-based.
    #[test]
    fn detects_trivial_multi_param_function() {
        let f = hash_step_like(FunctionId::new(0));
        assert!(
            trivial_return_expr(&f).is_some(),
            "hashStep-shaped function should be inlinable"
        );
    }

    #[test]
    fn run_inlines_multi_param_trivial_call() {
        let hash_step = hash_step_like(FunctionId::new(0));
        // fn main() : i32 { return hashStep(5, 9); }
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![lit(5), lit(9)],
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
        };
        let mut program = HirProgram::new();
        program.functions.push(hash_step);
        program.functions.push(main_fn);
        run(&mut program);

        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!();
        };
        // Expect substituted shape `Add(Mul(5, 31), 9)` — Param(0)
        // replaced by `5`, Param(1) by `9`.
        let HirExprKind::ArithBinary(outer) = &ret.kind else {
            panic!(
                "call should have been inlined to arith tree, got {:?}",
                ret.kind
            );
        };
        assert!(matches!(outer.op, ArithOp::Add));
        let HirExprKind::ArithBinary(inner) = &outer.lhs.kind else {
            panic!("expected Mul(5, 31) on lhs");
        };
        assert!(matches!(inner.op, ArithOp::Mul));
        assert!(matches!(inner.lhs.kind, HirExprKind::IntLiteral(5)));
        assert!(matches!(inner.rhs.kind, HirExprKind::IntLiteral(31)));
        assert!(matches!(outer.rhs.kind, HirExprKind::IntLiteral(9)));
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
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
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
