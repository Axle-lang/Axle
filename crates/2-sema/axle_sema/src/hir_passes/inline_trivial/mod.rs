//! HIR-level inlining of trivial functions.
//!
//! Replaces `Call(Function(fid), args)` with a substituted clone of the
//! callee's return expression when both hold:
//!
//! - the callee's whole body is one `return <pure arith leaf>` —
//!   `trivial_return_expr` below documents why that shape is narrower than
//!   the family `hir_analyses::inline_decision` stamps `InlineHint::Always`
//!   on — AND
//! - every argument is pure — literals, local reads, param reads, bare
//!   arithmetic over those. A pure argument can be duplicated when the body
//!   reads its parameter more than once without changing what the program
//!   observes.
//!
//! # What it is for, and what it is not for
//!
//! Not the call overhead: codegen stamps `alwaysinline` off
//! `HirFunction::inline_hint`, so LLVM's `AlwaysInliner` opens these call
//! sites from `-O0` up whether this pass ran or not. What the LLVM inliner
//! cannot do is hand **the later sema passes** an already-substituted body,
//! and that is the whole purchase: `const_fold_cleanup` and
//! `peephole_cleanup` fold the `x + 0` / `2 + 3` identities the substitution
//! exposes, and `licm` / `cse` see through a call they otherwise cannot look
//! into.
//!
//! Which is also why the pass is
//! [`PassTier::Optimise`](axle_sema_kernel::pass::PassTier::Optimise) and is
//! genuinely off at the floor: the calls it did not open are still calls, and
//! every one of them still compiles.
//!
//! # What it leaves behind
//!
//! The original `HirFunction` slot, untouched — so a call site this pass
//! skipped (recursion, dynamic dispatch, an impure argument) still resolves.
//! Codegen emits that body either way; LLVM's DCE is what drops it once every
//! caller has been opened.

mod substitute;

use std::collections::HashMap;

use axle_common::limits;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmtKind,
    NodeIdAllocator,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use substitute::substitute_params;

/// Public entry point: walk every function body and inline trivial
/// callee-bodies in place.
///
/// Each substituted subtree gets fresh `HirNodeId`s drawn from
/// `program.next_node_id` so the program-wide "every node id is
/// unique" invariant holds across inlining. Without re-allocation,
/// `f(x) + f(y)` would produce two subtrees sharing every id from
/// `f`'s body and `validate_references` (debug) / `SpanIndex` (LSP)
/// would observe inconsistent or colliding entries.
pub(super) fn run(program: &mut HirProgram) {
    let trivial_bodies = trivial_body_table(program);
    if trivial_bodies.is_empty() {
        return;
    }
    // Snapshot the program's id counter into a local, walk, then
    // write back. The walk borrows `&mut program.functions` which
    // would prevent simultaneous `&mut program.next_node_id`.
    let mut ids = program.take_node_id_allocator();
    inline_to_fixpoint(
        program,
        &trivial_bodies,
        &mut ids,
        limits::HIR_REWRITE_FIXPOINT_ROUNDS,
    );
    program.restore_node_id_allocator(ids);
}

/// The inlinable callees, keyed by id. Each entry carries its arity alongside
/// the body: `try_inline_call` must refuse a call that supplies fewer
/// arguments than the callee references, or substitution would leave a
/// `Param(idx)` orphan in the caller (see [`TrivialBody`]).
fn trivial_body_table(program: &HirProgram) -> HashMap<FunctionId, TrivialBody> {
    program
        .functions
        .iter()
        .filter_map(|f| {
            trivial_return_expr(f).map(|e| {
                (
                    f.id,
                    TrivialBody {
                        arity: f.params.len(),
                        body: e.clone(),
                    },
                )
            })
        })
        .collect()
}

/// Substitute trivial call sites over the whole program until a round
/// substitutes nothing, or `max_rounds` elapse; returns whether the fixpoint
/// was reached.
///
/// A trivial body is call-free by construction (`is_pure_arith_leaf` rejects
/// `HirExprKind::Call`), so a single bottom-up walk already converges: no
/// substituted subtree can introduce a fresh trivial call site. The budget is
/// the defensive belt — the second round substitutes nothing and stops.
///
/// **A capped run is kept, not discarded.** Each substitution is a
/// semantics-preserving rewrite on its own, so exhausting the budget only
/// leaves a trivial call un-open-coded: it costs the later passes a folded
/// shape, and can never produce a wrong program. The state a *proof* fixpoint
/// leaves behind on the same event is not sound to read at all (see
/// [`limits::HIR_REWRITE_FIXPOINT_ROUNDS`]).
fn inline_to_fixpoint(
    program: &mut HirProgram,
    bodies: &HashMap<FunctionId, TrivialBody>,
    ids: &mut NodeIdAllocator,
    max_rounds: u32,
) -> bool {
    // The state is the number of rounds that substituted something: a round
    // leaving it unchanged is a round that substituted nothing, which is
    // exactly the fixpoint condition.
    iterate_to_fixpoint(0u32, max_rounds, |rounds| {
        let mut inliner = TrivialInliner {
            bodies,
            ids: &mut *ids,
            substituted: false,
        };
        for f in &mut program.functions {
            inliner.visit_block(&mut f.body);
        }
        for l in &mut program.lambdas {
            inliner.visit_block(&mut l.body);
        }
        rounds + u32::from(inliner.substituted)
    })
    .converged
}

/// Return the lone `return <leaf>` payload when the function body
/// matches the trivial-inlining shape, else `None`.
///
/// This is the **substitutable** subset: a single `return
/// <pure_arith_leaf>` body whose payload can be spliced into a caller by
/// [`super`]. It is intentionally narrower than
/// `hir_analyses::inline_decision`'s own verdict, which stamps
/// `InlineHint::Always` for a wider shape family (the
/// `if (leaf) { return leaf } return leaf` form, pure-leaf-arg calls,
/// cast chains) that LLVM inlines but this pass does not open-code. The
/// `alwaysinline` attribute is applied by codegen purely off that stamp
/// (`optimization::attrs::inline_hint::attr` matches on `f.inline_hint` and
/// looks at nothing else) — codegen derives no trivial-shape fact of its own.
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

/// A trivial callee's inlinable return expression, paired with the
/// callee's arity. `try_inline_call` checks the call supplies at least
/// `arity` arguments before substituting — otherwise a `Param(idx)` the
/// body references would be left unresolved and hoisted into the caller,
/// where that `ParamId` may not exist (an out-of-bounds parameter read
/// at codegen). Today sema validates argument counts upstream so the
/// guard never fires, but it makes the "every referenced param is
/// covered" precondition explicit rather than relying on a silent no-op
/// in `rewrite_params_in_place`.
struct TrivialBody {
    arity: usize,
    body: HirExpr,
}

struct TrivialInliner<'a> {
    bodies: &'a HashMap<FunctionId, TrivialBody>,
    ids: &'a mut NodeIdAllocator,
    /// Set to `true` whenever a `Call` is replaced with an inlined
    /// body. The outer fixpoint loop reads this to decide whether
    /// another iteration could expose more inlinings.
    substituted: bool,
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
        if try_inline_call(expr, self.bodies, self.ids) {
            self.substituted = true;
        }
    }
}

/// If `expr` is a `Call(Function(fid), args)` whose callee is in
/// `bodies` AND every arg is pure, replace `expr.kind` with the
/// substituted body. The substituted subtree carries fresh
/// `HirNodeId`s drawn from `next_node_id`.
fn try_inline_call(
    expr: &mut HirExpr,
    bodies: &HashMap<FunctionId, TrivialBody>,
    ids: &mut NodeIdAllocator,
) -> bool {
    let HirExprKind::Call(call) = &expr.kind else {
        return false;
    };
    let HirCallTarget::Function(fid) = call.target else {
        return false;
    };
    let Some(trivial) = bodies.get(&fid) else {
        return false;
    };
    // The call must cover every param the body can reference, or a
    // `Param(idx)` with `idx >= args.len()` would survive substitution as
    // an orphan in the caller. Abort the inlining rather than emit
    // corrupt IR (the conservative miss: a real call still compiles via
    // the un-inlined body).
    if call.args.len() < trivial.arity {
        return false;
    }
    if !call.args.iter().all(is_pure_arg) {
        return false;
    }
    let inlined = substitute_params(&trivial.body, &call.args, ids);
    // `substitute_params` → `renumber_in_place` already allocated a
    // fresh `HirNodeId` for the substituted root, so reuse it rather
    // than minting a second id from `next_node_id` for the same node
    // (which would waste an id and leave `inlined.id` unassigned).
    expr.id = inlined.id;
    expr.kind = inlined.kind;
    true
}

/// `true` for arguments cheap to duplicate: no allocation, no
/// call, no branch. The callee body and the call args share the
/// same purity gate — both consult [`HirExpr::is_pure_arith_leaf`].
fn is_pure_arg(e: &HirExpr) -> bool {
    e.is_pure_arith_leaf()
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, FunctionId, HirArithBinary, HirBlock, HirCallExpr, HirFunctionKind, HirNodeId,
        HirParameter, HirStmt, HirType, ParamId, ScalarSignedness,
    };

    use super::*;

    fn lit(v: i128) -> HirExpr {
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
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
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
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                ..Default::default()
            }],
            return_type: HirType::I32,
            body,
            span: Span::dummy(),
            ..Default::default()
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

    fn hash_step_like(id: FunctionId) -> HirFunction {
        // fn hashStep(h : i32, v : i32) : i32 { return h * 31 + v; }
        let h_mul_31 = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Mul,
                lhs: Box::new(param(0)),
                rhs: Box::new(lit(31)),
                unified_ty: HirType::I32,
                exactness: Default::default(),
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
                    ownership: OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    ..Default::default()
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "v".into(),
                    ty: HirType::I32,
                    ownership: OwnershipKind::Borrowed,
                    span: Span::dummy(),
                    ..Default::default()
                },
            ],
            return_type: HirType::I32,
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// Multi-param trivial functions (`hashStep(h, v) → h*31 + v`)
    /// must be detected: `is_pure_arith_leaf` gates on shape, not
    /// arity.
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
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let main_fn = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.functions.push(hash_step);
        program.functions.push(main_fn);
        run(&mut program);

        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main body should be a single `return <expr>` after inlining");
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
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let main_fn = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.functions.push(lcg);
        program.functions.push(main_fn);
        run(&mut program);

        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main body should be a single `return <expr>` after inlining");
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

    /// A call supplying fewer arguments than the callee's arity must NOT
    /// be inlined: substituting would leave the body's `Param(1)` orphaned
    /// in the caller (a parameter that may not exist there → out-of-bounds
    /// codegen read). The call is left as a `Call` (the conservative miss).
    /// Guards INLINE_TRIVIAL F1.
    #[test]
    fn run_does_not_inline_call_with_too_few_args() {
        // `hashStep(h, v) → h*31 + v` (arity 2) called with one arg.
        let hash_step = hash_step_like(FunctionId::new(0));
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![lit(5)],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let main_fn = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.functions.push(hash_step);
        program.functions.push(main_fn);
        run(&mut program);

        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main body should be a single `return <expr>`");
        };
        assert!(
            matches!(ret.kind, HirExprKind::Call(_)),
            "an under-supplied call must be left un-inlined, got {:?}",
            ret.kind
        );
    }

    /// `spawn lcg(args)` must keep its immediate inner `Call` — codegen
    /// dispatches the spawn-with-args path by pattern-matching on it.
    /// Inlining the inner call would break that contract. The args are
    /// still walked (deeper inlining happens) but the `Call` survives.
    /// Guards INLINE_TRIVIAL F4 (load-bearing inter-layer contract).
    #[test]
    fn run_does_not_inline_spawn_immediate_call() {
        let lcg = lcg_like(FunctionId::new(0));
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![lit(3)],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Spawn(Box::new(call)),
        );
        let main_fn = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(spawn)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.functions.push(lcg);
        program.functions.push(main_fn);
        run(&mut program);

        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main body should be a single `return <expr>`");
        };
        let HirExprKind::Spawn(inner) = &ret.kind else {
            panic!("spawn must survive inlining, got {:?}", ret.kind);
        };
        assert!(
            matches!(inner.kind, HirExprKind::Call(_)),
            "the spawn's immediate inner Call must NOT be inlined, got {:?}",
            inner.kind
        );
    }

    /// `fn lcg(state) { return state + 7 } fn main() { return lcg(3) }` — one
    /// substitutable call site, so the first round substitutes and the second
    /// finds nothing left.
    fn lcg_caller_program() -> HirProgram {
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![lit(3)],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let main_fn = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut program = HirProgram::new();
        program.functions.push(lcg_like(FunctionId::new(0)));
        program.functions.push(main_fn);
        program
    }

    /// Run the substitution fixpoint under `max_rounds` and report whether it
    /// settled, alongside whether the call site was open-coded.
    fn fixpoint_under(max_rounds: u32) -> (bool, bool) {
        let mut program = lcg_caller_program();
        let bodies = trivial_body_table(&program);
        let mut ids = program.take_node_id_allocator();
        let converged = inline_to_fixpoint(&mut program, &bodies, &mut ids, max_rounds);
        program.restore_node_id_allocator(ids);
        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main body should be a single `return <expr>`");
        };
        (converged, matches!(ret.kind, HirExprKind::ArithBinary(_)))
    }

    #[test]
    fn test_inline_to_fixpoint_converges_when_a_round_substitutes_nothing() {
        let (converged, inlined) = fixpoint_under(limits::HIR_REWRITE_FIXPOINT_ROUNDS);
        assert!(converged, "the second round substitutes nothing");
        assert!(inlined, "the call site was open-coded");
    }

    #[test]
    fn test_inline_to_fixpoint_reports_the_cap_and_keeps_the_substitutions_it_made() {
        // A one-round budget cannot see the confirming round, so the fixpoint
        // is reported unreached. What it already substituted stays: each
        // substitution is sound on its own, so the truncation costs a folded
        // shape and never a wrong program — the opposite of a proof fixpoint,
        // whose capped state is refused outright.
        let (converged, inlined) = fixpoint_under(1);
        assert!(!converged, "one round cannot confirm stability");
        assert!(inlined, "a capped rewrite fixpoint keeps what it rewrote");
    }
}
