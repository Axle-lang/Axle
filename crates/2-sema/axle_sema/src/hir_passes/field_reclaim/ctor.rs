//! The constructor path — reclaiming a field value the same constructor placed.
//!
//! Split from [`super::emit`] because the rule is not the same one. That module
//! walks every other function under the general rule: a field's prior content is
//! a value, so a store displaces it and the displaced value is reclaimed. In a
//! constructor that premise does not hold — before a field's first store the
//! slot holds whatever `zero_init` left, and an elided memset leaves garbage.
//!
//! So this path reclaims under the one rule that needs no such premise: a store
//! is reclaimed only when a **previous store to the same field sits earlier in
//! the same statement list**. The predecessor therefore ran unconditionally,
//! and what it left is a value this constructor is seen to place.
//!
//! Straight-line, and deliberately only that. A store under an `if` is not a
//! predecessor — it may not have run — and a store nested in a branch is never
//! itself reclaimed. Both refusals leak rather than free a slot whose content
//! is unknown, the direction every clause in this pass runs in.
//!
//! What it releases: a class field's `= expr` initialiser is prepended to every
//! constructor body, so `buf : i64[] = malloc<i64>(4);` beside a constructor
//! that assigns `self.buf` is two stores into one slot, and the first value has
//! no other reference.

use std::collections::HashSet;
use std::mem;

use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use axle_hir::{NodeIdAllocator, TypeId};
use axle_sema_kernel::ownership::Claim;

use super::eligibility::FieldPlan;
use super::emit::{is_pure_place, reads_field};
use super::ledger::{Accounting, Decline, Displaced, Verdict};
use crate::hir_builder::synth_dtor::field_cleanup::{field_cleanup_stmt_with_receiver, OwnedField};

/// Rewrite `body`, splicing a reclaim ahead of each store that supersedes one
/// this same statement list already made.
///
/// The rule and why it is not the general walk's are the module's; `stored`
/// carries it — a field already in the set has a predecessor here.
pub(super) fn restores(
    body: &mut HirBlock,
    plan: &FieldPlan,
    ids: &mut NodeIdAllocator,
    acct: &mut Accounting,
) {
    let mut stored: HashSet<(TypeId, u32)> = HashSet::new();
    let mut out: Vec<HirStmt> = Vec::with_capacity(body.stmts.len());
    for stmt in mem::take(&mut body.stmts) {
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if let Some(reclaim) = superseded_reclaim(
                    e.id,
                    &a.target,
                    &a.value,
                    &mut stored,
                    plan,
                    ids,
                    acct,
                    stmt.span,
                ) {
                    out.push(reclaim);
                }
            }
        }
        out.push(stmt);
    }
    // The block's tail expression is a store like any other, and the one the
    // shape that motivates this pass lands in: sema parks a body's last
    // statement in `result`, so `constructor() { self.b = a; self.b = c }`
    // arrives as one statement plus a tail. Reading only `stmts` sees a
    // single store and reclaims nothing — the whole leak, intact.
    if let Some(result) = body.result.as_deref() {
        if let HirExprKind::Assign(a) = &result.kind {
            if let Some(reclaim) = superseded_reclaim(
                result.id,
                &a.target,
                &a.value,
                &mut stored,
                plan,
                ids,
                acct,
                result.span,
            ) {
                out.push(reclaim);
            }
        }
    }
    body.stmts = out;
}

/// The reclaim for a `<pure place>.field = V` store whose field this list has
/// already stored, or `None` — not an eligible field, not a pure place, a
/// first store, or a value that reads the field it would free.
#[allow(clippy::too_many_arguments)]
fn superseded_reclaim(
    site: HirNodeId,
    target: &HirLValue,
    value: &HirExpr,
    stored: &mut HashSet<(TypeId, u32)>,
    plan: &FieldPlan,
    ids: &mut NodeIdAllocator,
    acct: &mut Accounting,
    span: axle_diagnostics::Span,
) -> Option<HirStmt> {
    let HirLValue::Field {
        receiver,
        index,
        origin,
    } = target
    else {
        return None;
    };
    let verdict = ctor_verdict(receiver, value, *index, *origin, stored, plan, ids, span);
    let resource = Displaced::of(target, site);
    match (acct.record(resource, &verdict), verdict) {
        (Claim::Granted(_), Verdict::Reclaim(stmt)) => Some(*stmt),
        _ => None,
    }
}

/// The constructor path's verdict for one store — [`Emitter::decide`]'s sibling
/// under the narrower rule this path applies, and a [`Verdict`] for the same
/// reason: a clause that concludes nothing does not compile.
#[allow(clippy::too_many_arguments)]
fn ctor_verdict(
    receiver: &HirExpr,
    value: &HirExpr,
    index: u32,
    origin: TypeId,
    stored: &mut HashSet<(TypeId, u32)>,
    plan: &FieldPlan,
    ids: &mut NodeIdAllocator,
    span: axle_diagnostics::Span,
) -> Verdict {
    if !is_pure_place(receiver) {
        return Verdict::Declined(Decline::ImpureReceiver);
    }
    // `insert` answers false when the field was already stored in this list:
    // the predecessor is one of these statements, so the slot holds a value
    // this constructor put there rather than whatever `zero_init` left.
    if stored.insert((origin, index)) {
        return Verdict::Declined(Decline::FirstStore);
    }
    if reads_field(value, origin, index) {
        return Verdict::Declined(Decline::ValueReadsField);
    }
    let Some(info) = plan.lookup(origin, index) else {
        return Verdict::Declined(Decline::NotEligible);
    };
    let field = OwnedField {
        index,
        ty: info.ty.clone(),
        cleanup: info.cleanup.clone(),
    };
    let mut recv = receiver.clone();
    axle_hir::refresh_subtree_ids(&mut recv, ids);
    Verdict::Reclaim(Box::new(field_cleanup_stmt_with_receiver(
        ids, recv, origin, span, &field,
    )))
}
