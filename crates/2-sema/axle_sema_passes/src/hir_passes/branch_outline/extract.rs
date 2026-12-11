//! Moving an admitted region into a function of its own, and calling it where
//! it stood.
//!
//! The new function takes the region's captures as parameters, in
//! [`Capture`] order: the receiver as the caller's own receiver parameter
//! was — first, and declared as a receiver through `self_abi` — a caller
//! parameter as it was, a caller local by value. Its body is the
//! region, with every capture read as the parameter it became, and the locals
//! the region declares move with it — the same `LocalId`s, now in its table
//! and no longer in the caller's. Node ids are untouched: every node moves,
//! none is copied.

use std::collections::HashMap;

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SelfAbiKind;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use super::region::{Capture, Region, RegionAt};

/// Move `region` out of the function at `index` into a new function, and
/// leave a call to it in its place.
pub(super) fn split(
    program: &mut HirProgram,
    index: usize,
    region: &Region,
    ids: &mut NodeIdAllocator,
) {
    let Some(bound) = program.functions.get(index).and_then(|caller| {
        region
            .captures
            .iter()
            .map(|capture| bind(caller, *capture))
            .collect::<Option<Vec<_>>>()
    }) else {
        return;
    };
    let Some(caller) = program.functions.get_mut(index) else {
        return;
    };
    let parent = caller.id;
    let Some(stmts) = take_region(caller, region.at) else {
        return;
    };
    let span = stmts.first().map_or(caller.span, |s| s.span);
    let (moved, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut caller.locals)
        .into_iter()
        .partition(|l| region.declared.contains(&l.id));
    caller.locals = kept;

    let mut params = Vec::with_capacity(bound.len());
    let mut args = Vec::with_capacity(bound.len());
    let mut map = CaptureMap {
        receiver: caller.receiver_param(),
        params: HashMap::new(),
    };
    for (id, (capture, Bound { param, arg })) in (0u32..)
        .map(ParamId::new)
        .zip(region.captures.iter().zip(bound))
    {
        map.params.insert(*capture, id);
        args.push(HirExpr::new(ids.fresh(), span, param.ty.clone(), arg));
        params.push(HirParameter { id, ..param });
    }
    let mut body = HirBlock::new(stmts, span);
    map.visit_block(&mut body);

    let outlined = HirFunction {
        name: naming::outlined_tail(&caller.name),
        crate_id: caller.crate_id,
        params,
        body,
        locals: moved,
        next_local_id: caller.next_local_id,
        span: caller.span,
        fp_mode: caller.fp_mode,
        self_abi: if region.captures.first() == Some(&Capture::SelfValue) {
            caller.self_abi
        } else {
            SelfAbiKind::None
        },
        split_from: Some(parent),
        ..Default::default()
    };
    let callee = program.push_function(outlined);
    let call = call_stmt(callee, args, span, ids);
    // The push appends, so the caller's index still names it.
    if let Some(caller) = program.functions.get_mut(index) {
        put_back(caller, region.at, call);
    }
}

/// Take the region's statements out of `caller`, leaving the place they held
/// empty. The block's parked result closes the region as the statement it was
/// written as: nobody reads its value, the function returning nothing or the
/// block belonging to an `if` statement.
fn take_region(caller: &mut HirFunction, at: RegionAt) -> Option<Vec<HirStmt>> {
    let block = block_at(caller, at)?;
    let start = match at {
        RegionAt::Tail { start } => start,
        RegionAt::Then { .. } | RegionAt::Else { .. } => 0,
    };
    let mut stmts = block.stmts.split_off(start);
    stmts.extend(block.result.take().map(|r| expression_stmt(*r)));
    Some(stmts)
}

/// Put `call` where the region was.
fn put_back(caller: &mut HirFunction, at: RegionAt, call: HirStmt) {
    if let Some(block) = block_at(caller, at) {
        block.stmts.push(call);
    }
}

/// The block the region ends: the body for a tail, the branch for a block.
fn block_at(caller: &mut HirFunction, at: RegionAt) -> Option<&mut HirBlock> {
    let stmt = match at {
        RegionAt::Tail { .. } => return Some(&mut caller.body),
        RegionAt::Then { stmt } | RegionAt::Else { stmt } => stmt,
    };
    let HirStmtKind::If(branch) = &mut caller.body.stmts.get_mut(stmt)?.kind else {
        return None;
    };
    match (at, &mut branch.else_arm) {
        (RegionAt::Then { .. }, _) => Some(&mut branch.then_block),
        (_, Some(HirElse::Block(block))) => Some(block),
        (_, Some(HirElse::ElseIf(_)) | None) => None,
    }
}

fn expression_stmt(expr: HirExpr) -> HirStmt {
    let span = expr.span;
    HirStmt::new(HirStmtKind::Expression(expr), span)
}

/// What one capture becomes: the new function's parameter (its id still to
/// be assigned) and the caller-side expression the call passes for it.
struct Bound {
    param: HirParameter,
    arg: HirExprKind,
}

/// The parameter `capture` becomes, or `None` when the caller does not hold
/// what the region reads — the split is then not made, rather than made with
/// a parameter of the wrong type. The receiver is passed as the caller's own
/// receiver parameter, which every caller can name, whichever of its kind or
/// its `self_abi` declares it.
fn bind(caller: &HirFunction, capture: Capture) -> Option<Bound> {
    let param_named = |p: ParamId| caller.params.iter().find(|q| q.id == p).cloned();
    match capture {
        Capture::SelfValue => {
            let receiver = caller.receiver_param()?;
            Some(Bound {
                param: param_named(receiver)?,
                arg: HirExprKind::Param(receiver),
            })
        }
        Capture::Param(p) => Some(Bound {
            param: param_named(p)?,
            arg: HirExprKind::Param(p),
        }),
        Capture::Local(l) => {
            let local = caller.locals.iter().find(|x| x.id == l)?;
            Some(Bound {
                param: HirParameter {
                    name: local.name.clone(),
                    ty: local.ty.clone(),
                    ownership: OwnershipKind::Borrowed,
                    span: local.span,
                    ..Default::default()
                },
                arg: HirExprKind::Local(l),
            })
        }
    }
}

fn call_stmt(
    callee: FunctionId,
    args: Vec<HirExpr>,
    span: Span,
    ids: &mut NodeIdAllocator,
) -> HirStmt {
    let call = HirExpr::new(
        ids.fresh(),
        span,
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(callee),
            args,
            callee_span: span,
            effect: Default::default(),
        }),
    );
    expression_stmt(call)
}

/// Every capture read as the parameter it became.
struct CaptureMap {
    /// The caller's receiver parameter, which a region reads as
    /// [`Capture::SelfValue`] however it is spelled.
    receiver: Option<ParamId>,
    params: HashMap<Capture, ParamId>,
}

impl CaptureMap {
    /// The parameter a read of a capture became; `None` for every other node.
    fn param_of(&self, kind: &HirExprKind) -> Option<ParamId> {
        let capture = if let HirExprKind::Param(p) = kind {
            if Some(*p) == self.receiver {
                Capture::SelfValue
            } else {
                Capture::Param(*p)
            }
        } else if let HirExprKind::Local(l) = kind {
            Capture::Local(*l)
        } else if matches!(kind, HirExprKind::SelfExpr) {
            Capture::SelfValue
        } else {
            return None;
        };
        self.params.get(&capture).copied()
    }
}

impl HirVisitMut for CaptureMap {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(param) = self.param_of(&expr.kind) {
            expr.kind = HirExprKind::Param(param);
            return;
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Param(p) = lvalue {
            if let Some(param) = self.params.get(&Capture::Param(*p)) {
                *p = *param;
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}
