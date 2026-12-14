//! Moving an admitted region into a function of its own, and calling it where
//! it stood.
//!
//! The new function takes the region's captures as parameters, in
//! capture order, bound by `outlining::capture`: the receiver first, declared
//! as a receiver through `self_abi`, then the caller's parameters and locals. Its body is the
//! region, with every capture read as the parameter it became, and the locals
//! the region declares move with it — the same `LocalId`s, now in its table
//! and no longer in the caller's. Node ids are untouched: every node moves,
//! none is copied.

use std::collections::HashMap;

use axle_hir_core::ids::ParamId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SelfAbiKind;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirParameter, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisitMut;

use super::region::{Region, RegionAt};
use crate::hir_passes::outlining::capture::{self, Bound, CaptureMap, Captured, Written};
use crate::hir_passes::outlining::scan::Capture;

/// Move `region` out of the function at `index` into a new function, and
/// leave a call to it in its place.
pub(super) fn split(
    program: &mut HirProgram,
    index: usize,
    region: &Region,
    ids: &mut NodeIdAllocator,
) {
    let Some(bound) = program.functions.get(index).and_then(|caller| {
        let captures = region.captures.iter().map(|capture| Captured {
            capture: *capture,
            written: Written::No,
        });
        captures
            .map(|captured| captured.bind(caller))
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
    let mut taken = HashMap::new();
    for (id, (capture, Bound { param, arg })) in (0u32..)
        .map(ParamId::new)
        .zip(region.captures.iter().zip(bound))
    {
        taken.insert(*capture, id);
        args.push(HirExpr::new(ids.fresh(), span, param.ty.clone(), arg));
        params.push(HirParameter { id, ..param });
    }

    let mut body = HirBlock::new(stmts, span);
    CaptureMap::new(caller.receiver_param(), taken).visit_block(&mut body);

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
    let call = expression_stmt(capture::call(callee, args, HirType::Unit, span, ids));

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
