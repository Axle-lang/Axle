//! Making the copy, pointing its calls at the other copies, and opening the
//! original with the switches into them.

use std::collections::HashMap;

use axle_hir_core::ids::{BuiltinId, FunctionId, MethodId, ParamId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FpMode, HirFunctionKind};

use axle_hir::build::id_refresh::refresh_block_ids;
use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// `original`'s body as a function of its own, to be compiled for the level
/// `name_of` names (`naming::x86_v3_copy` or `naming::x86_v4_copy`) once `run`
/// records it in `HirProgram::x86_v3_copies` or `x86_v4_copies`.
///
/// Every node gets a fresh id: the bodies are separate sets of nodes, and an
/// id-keyed table answering one with another's stamp would be a fact taken for
/// a node it was never proven of.
///
/// The copy answers what the original answers, bit for bit, on every host: see
/// [`Contraction`] for what keeps its FMA unit from fusing what the original
/// rounds twice.
///
/// A method's copy is a free function under the same receiver ABI: no method
/// table or vtable names it, only the switch and the other copies call it, and
/// its body reads the receiver as the parameter it is.
pub(super) fn tier_copy(
    original: &HirFunction,
    ids: &mut NodeIdAllocator,
    name_of: fn(&str) -> String,
) -> HirFunction {
    let mut duplicate = original.clone();
    let receiver = original.receiver_param();
    duplicate.kind = HirFunctionKind::Free;

    if let Some(receiver) = receiver {
        ReceiverAsParam { receiver }.visit_block(&mut duplicate.body);
    }
    duplicate.name = name_of(&original.name);
    duplicate.link_symbol = original.link_symbol.as_deref().map(name_of);
    refresh_block_ids(&mut duplicate.body, ids);
    duplicate
}

/// Whether an `a * b + c` may be fused into one rounding.
///
/// The default [`FpMode::Contract`] licenses it, and an FMA unit takes the
/// licence: a build compiled without one rounds twice, its `x86-64-v3` copy
/// once. The licence is not the copy's alone, because a callee the copy inlines
/// keeps its own mode, so the whole program gives it up: a build that cannot
/// fuse loses nothing, and every level answers the same bits. An explicit `fma`
/// is exact at every level and `@float(fast)` has accepted a host-dependent
/// answer, so neither is touched.
pub(super) struct Contraction;

impl Contraction {
    /// Hold every function of `program` that licenses a fusion to one rounding
    /// per operation.
    pub(super) fn forbid_in(program: &mut HirProgram) {
        for function in &mut program.functions {
            function.fp_mode = match function.fp_mode {
                FpMode::Contract | FpMode::Strict => FpMode::Strict,
                FpMode::Fast => FpMode::Fast,
            };
        }
    }
}

/// Every `self` read as the receiver parameter it is.
struct ReceiverAsParam {
    receiver: ParamId,
}

impl HirVisitMut for ReceiverAsParam {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if matches!(expr.kind, HirExprKind::SelfExpr) {
            expr.kind = HirExprKind::Param(self.receiver);
            return;
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Point every call `duplicate` makes to a copied function at that function's
/// copy, so a copy calls copies. `ladder` lists the copy tables the body may
/// call into, highest level first: a v4 body takes a callee's v4 copy and,
/// where it has none, its v3 one, which a 256-bit vector reaches in the same
/// register; a v3 body is given the v3 table alone.
///
/// A method call is pointed at the callee's copy too: the copy is a free
/// function over the same receiver, and the call already holds the receiver
/// first, as the switch forwards it. `methods` resolves a `(class, method)`
/// pair to its body.
pub(super) fn call_copies(
    duplicate: &mut HirFunction,
    ladder: &[&HashMap<FunctionId, FunctionId>],
    methods: &MethodBodies,
) {
    let mut retarget = Retarget { ladder, methods };
    retarget.visit_block(&mut duplicate.body);
}

/// The body each `(class, method)` pair of the program names.
pub(super) type MethodBodies = HashMap<(TypeId, MethodId), FunctionId>;

struct Retarget<'a> {
    ladder: &'a [&'a HashMap<FunctionId, FunctionId>],
    methods: &'a MethodBodies,
}

impl HirVisitMut for Retarget<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            let named = call
                .target
                .named_function(|class, method| self.methods.get(&(class, method)).copied());
            let copied =
                named.and_then(|callee| self.ladder.iter().find_map(|copies| copies.get(&callee)));
            if let Some(copied) = copied {
                call.target = HirCallTarget::Function(*copied);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// One test at the head of an original: when the host runs the level
/// `host_runs` asks about, the call enters `copy`.
#[derive(Debug, Clone, Copy)]
pub(super) struct CopySwitch {
    /// The function the test enters.
    pub(super) copy: FunctionId,
    /// The builtin that answers whether the host is at the copy's level.
    pub(super) host_runs: BuiltinId,
}

/// Put `if (simd_host_runs_vN()) { return copy(params…); }` first in
/// `original`'s body for each of `switches`, which list the highest level
/// first so a host at several levels takes the highest copy. The host is asked
/// once per entry, before any statement of the body runs, so the bodies never
/// share a frame.
pub(super) fn open_with_switches(
    original: &mut HirFunction,
    switches: &[CopySwitch],
    ids: &mut NodeIdAllocator,
) {
    // Inserted last-first at the head, so the first of `switches` ends up first.
    for switch in switches.iter().rev() {
        let test = switch_stmt(original, *switch, ids);
        original.body.stmts.insert(0, test);
    }
}

/// `if (host_runs()) { return copy(params…); }` for `original`.
fn switch_stmt(original: &HirFunction, switch: CopySwitch, ids: &mut NodeIdAllocator) -> HirStmt {
    let CopySwitch { copy, host_runs } = switch;
    let span = original.span;
    let condition = HirExpr::new(
        ids.fresh(),
        span,
        HirType::Bool,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Builtin(host_runs),
            args: Vec::new(),
            callee_span: span,
            effect: Default::default(),
        }),
    );
    let forwarded = original
        .params
        .iter()
        .map(|p| HirExpr::new(ids.fresh(), span, p.ty.clone(), HirExprKind::Param(p.id)))
        .collect();
    let call = HirExpr::new(
        ids.fresh(),
        span,
        original.return_type.clone(),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(copy),
            args: forwarded,
            callee_span: span,
            effect: Default::default(),
        }),
    );
    let enter_the_copy = match original.body_yields_value() {
        false => vec![
            HirStmt::new(HirStmtKind::Expression(call), span),
            HirStmt::new(HirStmtKind::Return(None), span),
        ],
        true => vec![HirStmt::new(HirStmtKind::Return(Some(call)), span)],
    };
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition,
            then_block: HirBlock::new(enter_the_copy, span),
            else_arm: None,
        }),
        span,
    )
}
