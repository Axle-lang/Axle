//! `match value { arm... }` — the site's control flow and its result slot.
//!
//! One arm per test, chained: a failed test falls to the next arm's block and
//! the last failure reaches a tail that aborts. Every arm that completes stores
//! into one entry-block slot and branches to the merge, where the result is
//! read once.
//!
//! Deciding *whether* an arm is taken is [`super::match_pattern`]'s; this
//! module owns only the blocks that decision routes between.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirMatch};

use axle_codegen_llvm_kernel::ir::{Addr, Block, Value};

use super::match_enum::clear_moved_payload_slots;
use super::match_pattern::{pattern_matches, PatternSubject};
use super::{numeric, slot, ProgramCodegen};
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::runtime::call_builder;

/// The blocks and the slot every arm of one `match` site writes through.
struct MatchLayout<'ctx, 'a> {
    /// Reached by every arm that completes, and where the result is read.
    merge_bb: Block<'ctx>,
    /// Entry-block slot holding the result, carrying the type it is read at.
    ///
    /// No initial store: a non-exhaustive fall-through aborts, so the slot is
    /// only observed through an arm's store. A pre-store would materialise
    /// `""` / `0` / `false` for an unmatched scrutinee and make the match look
    /// successful.
    merge_slot: Addr<'ctx>,
    /// The type every arm's value is coerced to before the store.
    result_ty: &'a HirType,
}

/// One arm and the context it is lowered in.
struct MatchArmSite<'a, 'ctx> {
    arm: &'a axle_hir::expr::HirMatchArm,
    /// The scrutinee expression, read again when an arm takes a payload out of
    /// its storage.
    scrutinee: &'a HirExpr,
    index: usize,
    subject: PatternSubject<'ctx>,
    layout: &'a MatchLayout<'ctx, 'a>,
}

/// An arm's lowered value and the type it was lowered at.
struct ArmValue<'a, 'ctx> {
    value: Value<'ctx>,
    ty: &'a HirType,
}

/// Lowers `match` as a chain of arm tests that store into one result slot,
/// read once at the merge.
pub(crate) fn match_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    m: &HirMatch,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (scrutinee, arms) = (&*m.scrutinee, &m.arms);
    let scrutinee_val = cg.lower_expr(scrutinee)?;
    let llvm_result_ty = cg.mcg.type_mapper.map(result_ty)?;

    let layout = MatchLayout {
        merge_bb: cg.ir().append(labels::LL_MATCH_MERGE)?,
        merge_slot: cg.entry_slot(llvm_result_ty, labels::LL_MATCH_SLOT)?,
        result_ty,
    };

    let subject = PatternSubject::of_type(scrutinee_val, &scrutinee.ty);
    for (index, arm) in arms.iter().enumerate() {
        let site = MatchArmSite {
            arm,
            scrutinee,
            index,
            subject,
            layout: &layout,
        };
        lower_arm(cg, site)?;
    }
    emit_nonexhaustive_abort(cg)?;

    cg.ir().position(layout.merge_bb);
    cg.ir()
        .load_at(layout.merge_slot, labels::LL_MATCH_VAL)
        .map_err(Into::into)
}

/// Tests one arm's pattern, runs its guard if any, lowers its body into the
/// merge slot, and leaves the builder on the block the next arm tests in.
fn lower_arm<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: MatchArmSite<'_, 'ctx>,
) -> Result<(), CodegenError> {
    let MatchArmSite {
        arm,
        scrutinee,
        index,
        subject,
        layout,
    } = site;
    let arm_body_bb = cg.ir().append(&labels::ll_match_arm(index))?;
    let next_bb = cg.ir().append(&labels::ll_match_next(index))?;

    // The pattern also yields the arm's bindings (top-level or nested in a
    // struct pattern) as `(LocalId, prior slot)`, so the arm's exit can put the
    // prior slots back and keep every binding scoped to this arm.
    let mut bindings: Vec<(LocalId, Option<slot::LocalSlot<'ctx>>)> = Vec::new();
    let matches = pattern_matches(cg, &arm.pattern, subject, &mut bindings)?;

    // A guard runs after the bindings are in scope and before the body, in a
    // block of its own; it resolves them through `cg.state.bindings.locals`.
    let guard_bb = arm
        .guard
        .as_ref()
        .map(|_| cg.ir().append(&labels::ll_match_guard(index)))
        .transpose()?;
    let on_match_bb = guard_bb.unwrap_or(arm_body_bb);
    cg.ir().cond_br(matches, on_match_bb, next_bb)?;

    if let Some(guard) = &arm.guard {
        cg.ir().position(on_match_bb);
        let guard_val = cg.lower_cond(guard)?;
        cg.ir().cond_br(guard_val, arm_body_bb, next_bb)?;
    }

    cg.ir().position(arm_body_bb);
    // The arm has matched and its guard, if any, has passed: this is the first
    // point a stamped payload move is committed, and the last before the body
    // reads the binder.
    clear_moved_payload_slots(cg, &arm.pattern, scrutinee)?;
    let body_val = cg.lower_expr(&arm.body)?;
    let body = ArmValue {
        value: body_val,
        ty: &arm.body.ty,
    };
    store_arm_result(cg, body, layout)?;
    restore_bindings(cg, bindings);

    cg.ir().position(next_bb);
    Ok(())
}

/// Coerces the arm's value to the match's result type and stores it, unless the
/// body already terminated its block.
///
/// A body can terminate itself through an inner `return` / `throw` / `break`;
/// storing and branching there would emit a second terminator, and the coercion
/// sits inside the same guard so no cast lands in a terminated block.
///
/// Sema accepts arms narrower than the result type (`let x : i64 = match n { 0
/// => 1, _ => 2 }` with `i32` literals); the store needs that exact width.
fn store_arm_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body: ArmValue<'_, 'ctx>,
    layout: &MatchLayout<'ctx, '_>,
) -> Result<(), CodegenError> {
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    let stored = match layout.result_ty {
        // The arms must agree on what they leave in the slot; the arm's own
        // value is dropped, since a `bool` is no conversion to the unit's `i8`.
        HirType::Unit => cg.unit_placeholder(),
        ty => numeric::coerce_numeric(cg, body.value, body.ty, ty)?,
    };
    cg.ir().store_at(layout.merge_slot, stored)?;
    cg.ir().br(layout.merge_bb)?;
    Ok(())
}

/// Puts each binding's prior slot back, in reverse so nested bindings unwind in
/// the order they were shadowed.
fn restore_bindings<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    bindings: Vec<(LocalId, Option<slot::LocalSlot<'ctx>>)>,
) {
    for (id, prev) in bindings.into_iter().rev() {
        match prev {
            Some(slot) => {
                cg.state.bindings.locals.insert(id, slot);
            }
            None => {
                cg.state.bindings.locals.remove(&id);
            }
        }
    }
}

/// The tail reached when no arm matched, routed through `axle_panic_msg` to
/// print the diagnostic and abort. Falling through to the merge would load the
/// uninitialised slot, and a bare `unreachable` is `ud2` at `-O0` and `undef`
/// above it; neither tells the user what went wrong.
fn emit_nonexhaustive_abort<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    call_builder::emit_panic_msg(
        cg,
        msg::NONEXHAUSTIVE_MATCH_PANIC,
        labels::LL_MATCH_NONEXHAUSTIVE_ABORT,
    )
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::expr::compile_hir_to_module;

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// An arm body that terminates the block (an inner `return`) must
    /// not get a trailing store + branch appended — that would put a
    /// second terminator in the block and fail LLVM verification.
    #[test]
    fn match_arm_with_returning_body_verifies() {
        // arm 0 body: `{ return 1; }` — a block expr that terminates.
        let returning_body = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Block(Box::new(HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(int(1))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ))),
        );
        let m = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(int(0)),
                arms: vec![
                    HirMatchArm {
                        pattern: HirPattern::IntLiteral(0),
                        guard: None,
                        body: returning_body,
                        span: Span::dummy(),
                    },
                    HirMatchArm {
                        pattern: HirPattern::Wildcard,
                        guard: None,
                        body: int(2),
                        span: Span::dummy(),
                    },
                ],
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(m)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }
}
