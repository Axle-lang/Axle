//! HIR-level inlining of trivial functions.
//!
//! Replaces a `Call` (or a `Method` call, whose body the method table names)
//! with a substituted clone of the callee's return expression when the whole
//! body is one `return <e>` — `e` a pure arithmetic leaf, or a memory read that
//! writes none and yields a value owning nothing — and every argument is pure,
//! so a parameter read more than once can be duplicated without changing what
//! the program observes.
//!
//! [`substitute`] holds the splice; [`trivial_return_expr`] documents why the
//! shape is narrower than the family `inline_decision` stamps
//! `InlineHint::Always` on.
//!
//! Not for the call overhead: codegen stamps `alwaysinline` off
//! `HirFunction::inline_hint`, so LLVM's `AlwaysInliner` opens these sites anyhow.
//!
//! What LLVM cannot do is hand the **later sema passes** an already-substituted
//! body — `const_fold_cleanup` / `peephole_cleanup` fold the identities it
//! exposes, `licm` / `cse` see through a call they otherwise cannot, and
//! `loop_bounds_hoist` reads the accessor's reads as the loop's own — so the
//! pass is `Optimise` and genuinely off at the floor.
//!
//! The original [`HirFunction`] slot is left untouched, so a skipped site
//! (recursion, dynamic dispatch, an impure argument) still resolves.
//!
//! A `Method` call is inlined the same way, its body named by the method table, so
//! a trivial accessor reached through dispatch collapses without waiting for LLVM
//! to devirtualise.

mod substitute;

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::{FunctionId, HirNodeId, MethodId, TypeId};
use axle_hir_core::verdict::FpMode;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::query::CarriedFloatMode;
use axle_hir::stmt::HirStmtKind;
use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, HirVisit, HirVisitMut};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use substitute::substitute_call;

use super::float_mode::OpenedSite;

/// Public entry point: walk every function body and inline trivial
/// callee-bodies in place.
///
/// Each substituted subtree gets fresh `HirNodeId`s drawn from
/// `program.next_node_id` so the program-wide "every node id is
/// unique" invariant holds across inlining. Without re-allocation,
/// `f(x) + f(y)` would produce two subtrees sharing every id from
/// `f`'s body and `validate_references` (debug) / `SpanIndex` (LSP)
/// would observe inconsistent or colliding entries.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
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
            if receiver.is_none() && body.contains_self_read() {
                return None;
            }
            Some((
                f.id,
                TrivialBody {
                    arity: f.params.len(),
                    receiver,
                    float_mode: f.carried_float_mode(),
                    body: body.clone(),
                },
            ))
        })
        .collect()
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
/// `is_read_only_expr` reject [`HirExprKind::Call`]), so a single bottom-up
/// walk already converges: no substituted subtree can introduce a fresh trivial
/// call site. The budget is the defensive belt — the second round substitutes
/// nothing and stops.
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
    let mut filed = HashSet::new();
    iterate_to_fixpoint(0u32, max_rounds, |rounds| {
        let mut substituted = false;
        for f in &mut program.functions {
            let mut inliner = TrivialInliner {
                callees,
                caller_mode: f.fp_mode,
                ids: &mut *ids,
                filed: &mut filed,
                substituted: false,
            };
            inliner.visit_block(&mut f.body);
            substituted |= inliner.substituted;
        }
        rounds + u32::from(substituted)
    })
    .converged
}

/// Return the lone `return <leaf>` payload when the function body
/// matches the trivial-inlining shape, else `None`.
///
/// This is the **substitutable** subset: a single `return <pure_arith_leaf>`
/// body whose payload can be spliced into a caller by [`super`]. It is
/// intentionally narrower than `hir_analyses::inline_decision`'s own verdict,
/// which stamps `InlineHint::Always` for a wider shape family (the `if (leaf) {
/// return leaf } return leaf` form, pure-leaf-arg calls, cast chains) that LLVM
/// inlines but this pass does not open-code.
///
/// The `alwaysinline` attribute is applied by codegen purely off that stamp
/// (`optimization::attrs::inline_hint::attr` matches on `f.inline_hint` and
/// looks at nothing else) — codegen derives no trivial-shape fact of its own.
///
/// The second shape a body may take is a struct of reads: `return S { … }`
/// where every field reads memory and writes none — field and element reads,
/// arithmetic over them — and the struct owns nothing. Opened at the call site,
/// the reads run where the call did, after the same arguments, so a guard traps
/// at the same point; and a value with no teardown cannot need the release a
/// call's result would have been given.
///
/// A scalar read keeps its call: the relational and fault analyses model an
/// accessor such as `size()` or `get(i)` at the call, and opening it would hand
/// them a field read they do not. A struct of reads is a shape nothing models
/// across a call.
fn trivial_return_expr<'f>(program: &HirProgram, f: &'f HirFunction) -> Option<&'f HirExpr> {
    if !f.may_be_copied_into_call_site() {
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
/// callee's arity. [`try_inline_call`] checks the call supplies at least
/// `arity` arguments before substituting — otherwise a `Param(idx)` the
/// body references would be left unresolved and hoisted into the caller,
/// where that `ParamId` may not exist (an out-of-bounds parameter read
/// at codegen).
///
/// Sema validates argument counts upstream so the guard never fires, but it
/// makes the "every referenced param is covered" precondition explicit rather
/// than relying on the substitution leaving an uncovered `Param` as it is.
struct TrivialBody {
    arity: usize,
    /// The position of the receiver argument `self` reads, for a method.
    receiver: Option<usize>,
    /// The float mode the body has to be emitted under.
    float_mode: CarriedFloatMode,
    body: HirExpr,
}

struct TrivialInliner<'a> {
    callees: &'a Callees<'a>,
    /// The float mode of the function being walked.
    caller_mode: FpMode,
    ids: &'a mut NodeIdAllocator,
    /// The sites whose refusal is filed already: a later round asks the same
    /// question and gets the same answer.
    filed: &'a mut HashSet<HirNodeId>,
    /// Set to `true` whenever a `Call` is replaced with an inlined
    /// body. The outer fixpoint loop reads this to decide whether
    /// another iteration could expose more inlinings.
    substituted: bool,
}

impl<'a> HirVisitMut for TrivialInliner<'a> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // A spawn's target must stay a `Call` for codegen's spawn-with-args
        // path; only its arguments are inlined into.
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            if let HirExprKind::Call(call) = &mut spawn.call.kind {
                for arg in &mut call.args {
                    self.visit_expr(arg);
                }
                return;
            }
        }
        // Walk children first so nested calls are inlined bottom-up
        // and the substituted shape is what the outer pass sees.
        walk_hir_expr_mut(self, expr);
        if self.try_inline_call(expr) {
            self.substituted = true;
        }
    }
}

impl TrivialInliner<'_> {
    /// If `expr` is a call whose callee is one `callees` opens AND every arg is
    /// pure, replace `expr.kind` with the substituted body. The substituted
    /// subtree carries fresh `HirNodeId`s drawn from `next_node_id`.
    fn try_inline_call(&mut self, expr: &mut HirExpr) -> bool {
        let HirExprKind::Call(call) = &expr.kind else {
            return false;
        };
        let Some(trivial) = self.callees.body_of(&call.target) else {
            return false;
        };

        // The call must cover every param the body can reference, or a `Param(idx)`
        // with `idx >= args.len()` survives substitution as an orphan in the caller.
        // Abort rather than emit corrupt IR — the conservative miss: a real call
        // still compiles via the un-inlined body.
        if call.args.len() < trivial.arity {
            return false;
        }
        let site = OpenedSite {
            pass: "inline_trivial",
            node: expr.id,
            caller_mode: self.caller_mode,
        };
        if let Err(refusal) = site.admits(&call.args, trivial.float_mode) {
            if self.filed.insert(expr.id) {
                refusal.file();
            }
            return false;
        }
        let inlined = substitute_call(&trivial.body, &call.args, trivial.receiver, self.ids);

        // `kind` travels to the call but `ty` does not: a root typed differently
        // would weld a kind and a type that describe different values.
        if inlined.ty != expr.ty {
            return false;
        }

        // `substitute_call` (through `splice_expr`) already allocated a
        // fresh `HirNodeId` for the substituted root, so reuse it rather
        // than minting a second id from `next_node_id` for the same node
        // (which would waste an id and leave `inlined.id` unassigned).
        expr.id = inlined.id;
        expr.kind = inlined.kind;
        true
    }
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{HirFunctionKind, SelfAbiKind};

    use axle_hir::expr::{HirArithBinary, HirCallExpr, HirSpawn};
    use axle_hir::program::HirParameter;
    use axle_hir::stmt::{HirBlock, HirStmt};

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
    /// Load-bearing inter-layer contract.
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
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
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
        let HirExprKind::Spawn(spawn) = &ret.kind else {
            panic!("spawn must survive inlining, got {:?}", ret.kind);
        };
        assert!(
            matches!(spawn.call.kind, HirExprKind::Call(_)),
            "the spawn's immediate inner Call must NOT be inlined, got {:?}",
            spawn.call.kind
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
        // A one-round budget cannot see the confirming round, so the fixpoint is
        // reported unreached. What it already substituted stays — each
        // substitution is sound on its own, so the truncation costs a folded
        // shape, never a wrong program. A proof fixpoint's capped state is
        // refused outright instead.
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
    /// `Free` — the shape a primitive impl-block body takes — declaring its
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
            Table() { self.xs = new i32[4]; self.label = \"t\"; }
            pub(file) fn at(self, p : i32) : Pair { return Pair { a: self.xs[p], b: self.xs[p] }; }
            pub(file) fn name(self) : string { return self.label; }
            pub(file) fn first(self) : i32 { return self.xs[0]; }
}
            fn main() : i32 {
    var t : Table = new Table();
            var q : Pair = t.at(1);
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

    /// The callees the decline and positive fixtures share: `sq` is a trivial
    /// body, `g` has a second statement and so keeps its call.
    const SQUARE_AND_OPAQUE_CALLEES: &str = "
fn sq(x : i32) : i32 { return x * x; }
fn g(x : i32) : i32 { let y : i32 = x + 1; return y; }
";

    /// A pure-leaf argument is the one shape a trivial call may be duplicated
    /// over, so the call to `sq` opens. This is the positive twin of the
    /// declines below: without it, a pass that never fires passes them all.
    #[test]
    fn test_inline_trivial_pure_argument_call_opens_to_its_body() {
        let source = format!("{SQUARE_AND_OPAQUE_CALLEES}fn main() : i32 {{ return sq(3); }}");
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            !calls.iter().any(|c| c == "sq"),
            "the pure-argument call is opened: {calls:?}"
        );
    }

    /// `sq(g(2))` would evaluate `g` twice once `x * x` reads its parameter
    /// twice, so the call to `sq` stays.
    #[test]
    fn test_inline_trivial_impure_argument_keeps_the_call() {
        let source = format!("{SQUARE_AND_OPAQUE_CALLEES}fn main() : i32 {{ return sq(g(2)); }}");
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            calls.iter().any(|c| c == "sq"),
            "a call argument must not be duplicated into the body: {calls:?}"
        );
    }

    /// A body that is a single `return` of a call is not a pure leaf, so a
    /// self-call is never substituted into the caller.
    #[test]
    fn test_inline_trivial_self_recursive_body_keeps_its_call() {
        let source = "
fn spin(x : i32) : i32 { return spin(x); }
fn main() : i32 { return spin(1); }
";
        let program = crate::tests::analyze_code(source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            calls.iter().any(|c| c == "spin"),
            "a recursive callee is never opened at its call site: {calls:?}"
        );
    }

    /// `g` declares a `let` before its `return`, so its body is not the one
    /// expression the substitution splices; its call stays.
    #[test]
    fn test_inline_trivial_two_statement_body_keeps_its_call() {
        let source = format!("{SQUARE_AND_OPAQUE_CALLEES}fn main() : i32 {{ return g(2); }}");
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            calls.iter().any(|c| c == "g"),
            "a body with a `let` is not substituted: {calls:?}"
        );
    }

    /// Nested trivial calls open from the inside out: the inner `sq(2)`
    /// becomes the arithmetic leaf `2 * 2`, which is itself a pure argument
    /// for the outer call. Only literal arguments would stop the outer one.
    #[test]
    fn test_inline_trivial_nested_trivial_calls_open_from_the_inside() {
        let source = format!("{SQUARE_AND_OPAQUE_CALLEES}fn main() : i32 {{ return sq(sq(2)); }}");
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            !calls.iter().any(|c| c == "sq"),
            "both nested calls are opened: {calls:?}"
        );
    }

    /// A struct of reads with pure arguments is opened at the call site: the
    /// positive twin of the decline below.
    #[test]
    fn test_inline_trivial_struct_reader_with_pure_argument_opens() {
        let source = "
struct Pair {
    pub a : i32;
    pub b : i32;
}
fn mk(p : i32) : Pair { return Pair { a: p, b: p }; }
fn main() : i32 {
    var q : Pair = mk(2);
    return q.a;
}
";
        let program = crate::tests::analyze_code(source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            !calls.iter().any(|c| c == "mk"),
            "a struct of pure reads opens: {calls:?}"
        );
    }

    /// The same struct-of-reads callee, reached with an argument that is a
    /// call: the argument would run once per read, so `mk` keeps its call.
    #[test]
    fn test_inline_trivial_struct_reader_with_impure_argument_keeps_its_call() {
        let source = format!(
            "{SQUARE_AND_OPAQUE_CALLEES}
struct Pair {{
    pub a : i32;
    pub b : i32;
}}
fn mk(p : i32) : Pair {{ return Pair {{ a: p, b: p }}; }}
fn main() : i32 {{
    var q : Pair = mk(g(2));
    return q.a;
}}
"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            calls.iter().any(|c| c == "mk"),
            "a call argument keeps the struct reader's call: {calls:?}"
        );
    }

    /// A class with one trivial method, shared by the receiver cases below.
    const TOKEN_CLASS: &str = "
class Token {
    pub(file) v : i32;
    Token(v : i32) { self.v = v; }
    pub(file) fn plus(self, k : i32) : i32 { return k + 1; }
}
fn make_token() : Token { return new Token(1); }
";

    /// A method whose receiver is a local is opened: the receiver is a pure
    /// leaf, so duplicating it into the body changes nothing.
    #[test]
    fn test_inline_trivial_accessor_method_on_a_local_receiver_opens() {
        let source = format!(
            "{TOKEN_CLASS}fn main() : i32 {{ let t : Token = new Token(1); return t.plus(2); }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        assert!(
            !calls.iter().any(|c| c == "Token.plus"),
            "a method on a local receiver is opened: {calls:?}"
        );
    }

    /// The same method on a call's result: the receiver is then an argument that
    /// is not a pure leaf, and duplicating it would run the call once per read.
    #[test]
    fn test_inline_trivial_accessor_method_on_a_call_receiver_keeps_its_call() {
        let source = format!("{TOKEN_CLASS}fn main() : i32 {{ return make_token().plus(2); }}");
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let calls = callees_in(&program, "main");
        let receiver_evaluations = calls.iter().filter(|c| *c == "make_token").count();
        assert_eq!(
            receiver_evaluations, 1,
            "the receiver call runs exactly once whether or not the method opens: {calls:?}"
        );
    }

    /// The callee's body types the substitution; a call expression of a
    /// different type would take a value its own type does not describe, so
    /// the call stays.
    #[test]
    fn test_run_call_typed_differently_from_its_body_keeps_the_call() {
        let mut program = lcg_caller_program();
        let HirStmtKind::Return(Some(ret)) = &mut program.functions[1].body.stmts[0].kind else {
            panic!("main returns the call");
        };
        ret.ty = HirType::I64;
        run(&mut program);
        let HirStmtKind::Return(Some(ret)) = &program.functions[1].body.stmts[0].kind else {
            panic!("main still returns the call");
        };
        assert!(
            matches!(ret.kind, HirExprKind::Call(_)),
            "a call of another type is not opened, got {:?}",
            ret.kind
        );
    }

    /// Every expression of `function`'s body, in visiting order.
    fn expr_ids_in(program: &HirProgram, function: &str) -> Vec<HirNodeId> {
        struct Ids(Vec<HirNodeId>);
        impl HirVisit for Ids {
            fn visit_expr(&mut self, e: &HirExpr) {
                self.0.push(e.id);
                walk_hir_expr(self, e);
            }
        }
        let mut ids = Ids(Vec::new());
        ids.visit_block(&crate::tests::user_fn(program, function).body);
        ids.0
    }

    /// Two substitutions of one body must not share the body's node ids: the
    /// spliced subtrees are renumbered, or the program-wide uniqueness that
    /// validation and the span index rely on breaks. The constant and peephole
    /// folds are left out so both substituted subtrees survive to be counted.
    #[test]
    fn test_inline_trivial_fresh_ids_keep_every_expression_id_unique() {
        let source =
            format!("{SQUARE_AND_OPAQUE_CALLEES}fn main() : i32 {{ return sq(3) + sq(4); }}");
        let program = crate::tests::analyze_code_without_transforms(
            &source,
            &[crate::Transform::ConstFold, crate::Transform::Peephole],
        )
        .expect("the fixture compiles");
        let ids = expr_ids_in(&program, "main");
        let duplicated = ids
            .iter()
            .enumerate()
            .any(|(i, id)| ids[i + 1..].contains(id));
        assert!(
            !duplicated,
            "every expression of `main` has its own node id: {ids:?}"
        );
    }
}
