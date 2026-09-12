//! `match value { arm... }` — the site's control flow and its result slot.
//!
//! One arm per test, chained: a failed test falls to the next arm's block and
//! the last failure reaches a tail that aborts, because sema's exhaustiveness
//! check is still queued. Every arm that completes stores into one entry-block
//! slot and branches to the merge, where the result is read once.
//!
//! Deciding *whether* an arm is taken is [`super::match_pattern`]'s; this
//! module owns only the blocks that decision routes between.

use axle_hir::{HirExpr, HirType};

use axle_codegen_kernel::ir::{Addr, Block, Value};

use super::match_pattern::pattern_matches;
use super::{numeric, slot, ProgramCodegen};
use crate::error::{msg, CodegenError};
use crate::hir_codegen::runtime::call_builder;
use crate::labels;

/// The blocks and the slot every arm of one `match` site writes through.
///
/// They travel together from the site's opening to its last arm, so they are
/// one named group rather than four positionals of which two are blocks
/// (CONV-014).
struct MatchLayout<'ctx, 'a> {
    /// Reached by every arm that completes, and where the result is read.
    merge_bb: Block<'ctx>,
    /// Entry-block slot holding the result, carrying the type it is read at.
    ///
    /// No initial `zero_of` store: a non-exhaustive fall-through is routed to
    /// `unreachable`, so the slot is only ever observed through an arm's
    /// store. A pre-store would silently materialise `""` / `0` / `false` for
    /// an unmatched scrutinee, making the match look like it had succeeded.
    merge_slot: Addr<'ctx>,
    /// The type every arm's value is coerced to before the store.
    result_ty: &'a HirType,
}

pub(in crate::hir_codegen) fn match_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: &HirExpr,
    arms: &[axle_hir::HirMatchArm],
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let scrutinee_val = cg.lower_expr(scrutinee)?;
    let llvm_result_ty = cg.mcg.type_mapper.map(result_ty)?;

    let layout = MatchLayout {
        merge_bb: cg.ir().append(labels::LL_MATCH_MERGE)?,
        merge_slot: cg.entry_slot(llvm_result_ty, labels::LL_MATCH_SLOT)?,
        result_ty,
    };

    for (index, arm) in arms.iter().enumerate() {
        lower_arm(cg, arm, index, scrutinee_val, &layout)?;
    }
    emit_nonexhaustive_abort(cg)?;

    cg.ir().position(layout.merge_bb);
    cg.ir()
        .load_at(layout.merge_slot, labels::LL_MATCH_VAL)
        .map_err(Into::into)
}

/// One arm: test the pattern, run its guard if it has one, lower its body into
/// the merge slot, and leave the builder on the block the next arm tests in.
fn lower_arm<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arm: &axle_hir::HirMatchArm,
    index: usize,
    scrutinee_val: Value<'ctx>,
    layout: &MatchLayout<'ctx, '_>,
) -> Result<(), CodegenError> {
    let arm_body_bb = cg.ir().append(&labels::ll_match_arm(index))?;
    let next_bb = cg.ir().append(&labels::ll_match_next(index))?;

    // Pattern-matching emission also discovers the arm's bindings — a
    // top-level `Binding` plus any nested inside a struct pattern. Each entry
    // records the `LocalId` and whatever slot was bound to it before, so the
    // arm's exit can put those back and keep every binding scoped to this arm.
    let mut bindings: Vec<(u32, Option<slot::LocalSlot<'ctx>>)> = Vec::new();
    let matches = pattern_matches(cg, &arm.pattern, scrutinee_val, &mut bindings)?;

    // A guarded arm evaluates its guard *after* the bindings are in scope and
    // before the body runs, so the matched case routes through a block of its
    // own. The bindings are already in `cg.state.bindings.locals`, which is how
    // the guard expression resolves them.
    let guard_bb = match arm.guard {
        Some(_) => Some(cg.ir().append(&labels::ll_match_guard(index))?),
        None => None,
    };
    let on_match_bb = guard_bb.unwrap_or(arm_body_bb);
    cg.ir().cond_br(matches, on_match_bb, next_bb)?;

    if let Some(guard) = &arm.guard {
        cg.ir().position(on_match_bb);
        let guard_val = cg.lower_cond(guard)?;
        cg.ir().cond_br(guard_val, arm_body_bb, next_bb)?;
    }

    cg.ir().position(arm_body_bb);
    let body_val = cg.lower_expr(&arm.body)?;
    store_arm_result(cg, body_val, layout)?;
    restore_bindings(cg, bindings);

    cg.ir().position(next_bb);
    Ok(())
}

/// Coerce the arm's value to the match's result type and store it, unless the
/// body already terminated its block.
///
/// The body may terminate itself through an inner `return` / `throw` /
/// `break` reached from a `Block` expression; storing and branching there
/// would emit a second terminator, which the verifier rejects. The coercion
/// sits inside that guard so no cast lands in a terminated block either.
///
/// Sema accepts arms narrower than the match's result type — a
/// `let x : i64 = match n { 0 => 1, _ => 2 }` whose literals are `i32` — and
/// unifies them to `result_ty`; the store needs the value at that exact width.
fn store_arm_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_val: Value<'ctx>,
    layout: &MatchLayout<'ctx, '_>,
) -> Result<(), CodegenError> {
    if cg.current_block_is_terminated() {
        return Ok(());
    }
    let stored = match layout.result_ty {
        // A match that yields nothing still reaches the merge through the
        // slot, so the arms have to agree on what they leave in it. The arm's
        // own value is dropped rather than coerced: an arm body ending in an
        // expression computes something, and asking that `bool` to become the
        // unit's `i8` is not a conversion, it is a store of the wrong thing.
        HirType::Unit => cg.unit_placeholder(),
        ty => numeric::coerce_numeric(cg, body_val, ty)?,
    };
    cg.ir().store_at(layout.merge_slot, stored)?;
    cg.ir().br(layout.merge_bb)?;
    Ok(())
}

/// Put each binding's prior slot back, in reverse order so nested bindings
/// unwind in the order they were shadowed.
fn restore_bindings<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    bindings: Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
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

/// The tail reached when no arm matched.
///
/// Routed through `axle_panic_msg`, which prints the diagnostic and aborts.
/// Falling through to the merge instead would load whatever the uninitialised
/// slot held, and a bare `unreachable` lowers to `ud2` at `-O0` and `undef`
/// above it — neither tells the user what went wrong. Sema's exhaustiveness
/// check is queued; landing it would make this tail dead.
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
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirMatch, HirMatchArm, HirNodeId, HirPattern,
        HirProgram, HirStmt, HirStmtKind, HirType,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::expr::compile_hir_to_module;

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
