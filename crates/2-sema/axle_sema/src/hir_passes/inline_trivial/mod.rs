//! HIR-level inlining of trivial functions.
//!
//! Replaces `Call(Function(fid), args)` — or a `Method` call, whose body is
//! the one the class's method table names — with a substituted clone of the
//! callee's return expression when both hold:
//!
//! - the callee's whole body is one `return <e>` where `e` is a pure
//!   arithmetic leaf, or reads memory and writes none and yields a value that
//!   owns nothing (`return Pair { a: self.xs[p], b: self.ys[p] }`) —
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
//! into — and `loop_bounds_hoist` sees the accessor's reads as the loop's own,
//! so a precheck covers them instead of a guard per call.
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
use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, HirVisit, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmtKind,
    MethodId, NodeIdAllocator, TypeId,
};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use crate::hir_analyses::inline_decision::kept_out_of_line;
use substitute::substitute_call;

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
    let methods = trivial_method_targets(program, &trivial_bodies);
    // Snapshot the program's id counter into a local, walk, then
    // write back. The walk borrows `&mut program.functions` which
    // would prevent simultaneous `&mut program.next_node_id`.
    let mut ids = program.take_node_id_allocator();
    inline_to_fixpoint(
        program,
        &Callees {
            bodies: &trivial_bodies,
            methods: &methods,
        },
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
            let body = trivial_return_expr(program, f)?;
            let receiver = f
                .receiver_param()
                .and_then(|p| f.params.iter().position(|q| q.id == p));
            if receiver.is_none() && reads_self(body) {
                return None;
            }
            Some((
                f.id,
                TrivialBody {
                    arity: f.params.len(),
                    receiver,
                    body: body.clone(),
                },
            ))
        })
        .collect()
}

/// Whether `e` reads `self`. A body that does, with no receiver parameter to
/// substitute, would carry its `self` into the caller, where it names the
/// caller's receiver or nothing at all.
fn reads_self(e: &HirExpr) -> bool {
    struct Reads(bool);
    impl HirVisit for Reads {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0 |= matches!(e.kind, HirExprKind::SelfExpr);
            walk_hir_expr(self, e);
        }
    }
    let mut reads = Reads(false);
    reads.visit_expr(e);
    reads.0
}

/// Every `Method` target in the program whose body is in `bodies`, resolved
/// once through the class's method table ([`HirProgram::resolve_call_fid`]) —
/// the resolution the rewriting walk cannot make while it holds the bodies
/// mutably.
fn trivial_method_targets(
    program: &HirProgram,
    bodies: &HashMap<FunctionId, TrivialBody>,
) -> HashMap<(TypeId, MethodId), FunctionId> {
    struct Targets<'p> {
        program: &'p HirProgram,
        bodies: &'p HashMap<FunctionId, TrivialBody>,
        found: HashMap<(TypeId, MethodId), FunctionId>,
    }
    impl HirVisit for Targets<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                if let HirCallTarget::Method { class, method } = call.target {
                    if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                        if self.bodies.contains_key(&fid) {
                            self.found.insert((class, method), fid);
                        }
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut targets = Targets {
        program,
        bodies,
        found: HashMap::new(),
    };
    for f in &program.functions {
        targets.visit_block(&f.body);
    }
    for l in &program.lambdas {
        targets.visit_block(&l.body);
    }
    targets.found
}

/// What the rewriting walk may open: the bodies, and the `Method` targets
/// that name one of them.
struct Callees<'a> {
    bodies: &'a HashMap<FunctionId, TrivialBody>,
    methods: &'a HashMap<(TypeId, MethodId), FunctionId>,
}

impl Callees<'_> {
    /// The body `target` runs, when it is one this pass opens.
    fn body_of(&self, target: &HirCallTarget) -> Option<&TrivialBody> {
        let fid = match target {
            HirCallTarget::Function(fid) => *fid,
            HirCallTarget::Method { class, method } => *self.methods.get(&(*class, *method))?,
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => return None,
        };
        self.bodies.get(&fid)
    }
}

/// Substitute trivial call sites over the whole program until a round
/// substitutes nothing, or `max_rounds` elapse; returns whether the fixpoint
/// was reached.
///
/// A trivial body is call-free by construction (both `is_pure_arith_leaf` and
/// `is_read_only_expr` reject `HirExprKind::Call`), so a single bottom-up walk
/// already converges: no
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
    callees: &Callees<'_>,
    ids: &mut NodeIdAllocator,
    max_rounds: u32,
) -> bool {
    // The state is the number of rounds that substituted something: a round
    // leaving it unchanged is a round that substituted nothing, which is
    // exactly the fixpoint condition.
    iterate_to_fixpoint(0u32, max_rounds, |rounds| {
        let mut inliner = TrivialInliner {
            callees,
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
///
/// The second shape a body may take is a struct of reads: `return S { … }`
/// where every field reads memory and writes none — field and element reads,
/// arithmetic over them — and the struct owns nothing. Opened at the call site,
/// the reads run where the call did, after the same arguments, so a guard traps
/// at the same point; and a value with no teardown cannot need the release a
/// call's result would have been given. A scalar read keeps its call: the
/// relational and fault analyses model an accessor such as `size()` or
/// `get(i)` at the call, and opening it would hand them a field read they do
/// not. A struct of reads is a shape nothing models across a call.
fn trivial_return_expr<'f>(program: &HirProgram, f: &'f HirFunction) -> Option<&'f HirExpr> {
    if f.is_native || f.is_async || kept_out_of_line(f) {
        return None;
    }
    if f.body.stmts.len() != 1 || f.body.result.is_some() {
        return None;
    }
    let HirStmtKind::Return(Some(expr)) = &f.body.stmts[0].kind else {
        return None;
    };
    if expr.is_pure_arith_leaf() {
        return Some(expr);
    }
    let HirExprKind::StructInit(init) = &expr.kind else {
        return None;
    };
    let reads = init.fields.iter().all(|f| f.value.is_read_only_expr());
    (reads && program.is_inert_value_ty(&expr.ty)).then_some(expr)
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
    /// The position of the receiver argument `self` reads, for a method.
    receiver: Option<usize>,
    body: HirExpr,
}

struct TrivialInliner<'a> {
    callees: &'a Callees<'a>,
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
        if try_inline_call(expr, self.callees, self.ids) {
            self.substituted = true;
        }
    }
}

/// If `expr` is a call whose callee is one `callees` opens AND every arg is
/// pure, replace `expr.kind` with the substituted body. The substituted
/// subtree carries fresh `HirNodeId`s drawn from `next_node_id`.
fn try_inline_call(expr: &mut HirExpr, callees: &Callees<'_>, ids: &mut NodeIdAllocator) -> bool {
    let HirExprKind::Call(call) = &expr.kind else {
        return false;
    };
    let Some(trivial) = callees.body_of(&call.target) else {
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
    let inlined = substitute_call(&trivial.body, &call.args, trivial.receiver, ids);
    // `substitute_call` → `renumber_in_place` already allocated a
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
        HirParameter, HirStmt, HirType, ParamId, ScalarSignedness, SelfAbiKind,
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
        assert!(trivial_return_expr(&HirProgram::new(), &f).is_some());
    }

    #[test]
    fn rejects_non_trivial_function() {
        let mut f = lcg_like(FunctionId::new(0));
        f.is_native = true;
        assert!(trivial_return_expr(&HirProgram::new(), &f).is_none());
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
            trivial_return_expr(&HirProgram::new(), &f).is_some(),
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
        let methods = HashMap::new();
        let callees = Callees {
            bodies: &bodies,
            methods: &methods,
        };
        let converged = inline_to_fixpoint(&mut program, &callees, &mut ids, max_rounds);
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

    fn self_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::SelfExpr,
        )
    }

    /// `fn bump(self) : i32 { return self + 1; }` as a function whose kind is
    /// `Free` — the shape a primitive `impl Self` body takes — declaring its
    /// receiver through `self_abi` or not at all.
    fn free_body_reading_self(self_abi: SelfAbiKind) -> HirFunction {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(add(self_expr(), lit(1)))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "bump".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "self".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                ..Default::default()
            }],
            self_abi,
            return_type: HirType::I32,
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// A receiver declared through `self_abi` rather than the kind is still
    /// the receiver: `self` reads the argument in its position, and the call
    /// opens to `3 + 1`.
    #[test]
    fn test_inline_trivial_self_of_a_free_kind_receiver_reads_its_argument() {
        let mut program = lcg_caller_program();
        program.functions[0] = free_body_reading_self(SelfAbiKind::Value);
        let bodies = trivial_body_table(&program);
        assert_eq!(
            bodies.get(&FunctionId::new(0)).and_then(|b| b.receiver),
            Some(0)
        );
        let mut ids = program.take_node_id_allocator();
        let methods = HashMap::new();
        let callees = Callees {
            bodies: &bodies,
            methods: &methods,
        };
        inline_to_fixpoint(
            &mut program,
            &callees,
            &mut ids,
            limits::HIR_REWRITE_FIXPOINT_ROUNDS,
        );
        program.restore_node_id_allocator(ids);
        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main body should be a single `return <expr>`");
        };
        let HirExprKind::ArithBinary(sum) = &ret.kind else {
            panic!("the call must be opened, got {:?}", ret.kind);
        };
        assert!(
            matches!(sum.lhs.kind, HirExprKind::IntLiteral(3)),
            "`self` must read the receiver argument, not stay `self`: {:?}",
            sum.lhs.kind
        );
    }

    /// A body reading `self` with no receiver declared has nothing to put in
    /// its place: opened, its `self` would name the caller's receiver.
    #[test]
    fn test_inline_trivial_refuses_a_self_read_without_a_receiver() {
        let mut program = lcg_caller_program();
        program.functions[0] = free_body_reading_self(SelfAbiKind::None);
        assert!(
            trivial_body_table(&program).is_empty(),
            "an orphan `self` must keep its call"
        );
    }

    /// Which callees the call sites in `function` still resolve to.
    fn callees_in(program: &HirProgram, function: &str) -> Vec<String> {
        struct Calls<'p> {
            program: &'p HirProgram,
            names: Vec<String>,
        }
        impl HirVisit for Calls<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(call) = &e.kind {
                    if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                        self.names.push(self.program.function(fid).name.clone());
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture defines the function");
        let mut calls = Calls {
            program,
            names: Vec::new(),
        };
        calls.visit_block(&f.body);
        calls.names
    }

    /// A method reading two elements into a plain struct is opened at its
    /// call site; one returning a `string` — a value with a teardown — keeps
    /// its call, and so does a scalar read, which the relational analyses
    /// model at the call.
    #[test]
    fn test_inline_trivial_opens_a_struct_read_accessor_and_keeps_scalar_and_owning_ones() {
        let src = "struct Pair {
    pub a : i32;
    pub b : i32;
}
            class Table {
    pub(file) xs : i32[];
    pub(file) label : string;
            constructor() { self.xs = malloc<i32>(4); self.label = \"t\"; }
            pub(file) fn at(self, p : i32) : Pair { return Pair { a: self.xs[p], b: self.xs[p] }; }
            pub(file) fn name(self) : string { return self.label; }
            pub(file) fn first(self) : i32 { return self.xs[0]; }
}
            fn main() : i32 {
    let t : Table = new Table();
            let q : Pair = t.at(1);
    return q.a + t.name().length + t.first();
}
";
        let program = crate::tests::analyze_code(src).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            !calls.iter().any(|c| c == "Table.at"),
            "the plain accessor is opened: {calls:?}"
        );
        assert!(
            calls.iter().any(|c| c == "Table.name"),
            "the string accessor keeps its call: {calls:?}"
        );
        assert!(
            calls.iter().any(|c| c == "Table.first"),
            "the scalar accessor keeps its call: {calls:?}"
        );
    }
}
