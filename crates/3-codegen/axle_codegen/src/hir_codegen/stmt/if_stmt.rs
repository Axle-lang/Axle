//! `if` / `else` / `else-if` statement lowering.
//!
//! Two shapes, and which one is emitted is the `else` arm's presence. A bare
//! `if` is a one-armed [`CondGuard`]: the false edge branches straight to the
//! merge, so no empty `if.else` block is appended. An `if` with an arm is a
//! two-way [`CondBranch`]. Neither shape is assembled here — what stays is
//! the branch's metadata (weights, `!unpredictable`) and the merge's
//! terminator, which are facts about the *program* the kernel has no view on.

use axle_hir::stmt::BranchPredictability;
use axle_hir::{ColdArm, HirBlock, HirElseRef, HirExpr, HirIfStmt};

use axle_codegen_kernel::ir::{Cond, Instruction};
use axle_codegen_kernel::regions::{
    CondBranch, CondBranchLabels, CondGuard, CondGuardLabels, GuardedEdge,
};

use super::{dispatcher, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::optimization::metadata::unpredictable_md;
use crate::hir_codegen::read;
use crate::labels;

/// What sema stamped about the branch an `if` becomes, both read off the
/// condition's node id and both advisory.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct IfHints {
    /// Which arm leaves the function on every path, weighting the branch away
    /// from it.
    pub cold_arm: ColdArm,
    /// Whether the choice follows the data, asking the optimiser to keep it a
    /// conditional move.
    pub predictability: BranchPredictability,
}

/// Lower an `if` statement, reading both hints sema stamped on its condition
/// node: the cold arm (`cold_fn`) and the predictability (`unpredictable_branch`).
/// An absent key is the neutral value of each.
pub(in crate::hir_codegen) fn lower_if_stmt<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    i: &HirIfStmt,
) -> Result<(), CodegenError> {
    let hints = IfHints {
        cold_arm: read::program::cold_if_arm(cg, i.condition.id),
        predictability: read::program::branch_predictability(cg, i.condition.id),
    };
    lower_if(cg, &i.condition, &i.then_block, i.else_branch(), hints)
}

pub(in crate::hir_codegen) fn lower_if<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    condition: &HirExpr,
    then_block: &HirBlock,
    else_arm: Option<HirElseRef<'_>>,
    hints: IfHints,
) -> Result<(), CodegenError> {
    let cond = cg.lower_cond(condition)?;

    match else_arm {
        Some(arm) => lower_both_arms(cg, cond, then_block, arm, hints)?,
        None => lower_then_only(cg, cond, then_block, hints)?,
    }

    seal_merge(cg)
}

/// `if cond { … }` with no arm — two blocks, the false edge reaching the
/// merge directly.
fn lower_then_only<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: Cond<'ctx>,
    then_block: &HirBlock,
    hints: IfHints,
) -> Result<(), CodegenError> {
    let guard = CondGuard::open(
        &cg.ir(),
        cond,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_IF_THEN,
            join: labels::LL_IF_MERGE,
        },
    )?;
    attach_hints(cg, guard.branch(), hints)?;

    dispatcher::lower_block(cg, then_block)?;
    Ok(guard.close(&cg.ir())?)
}

/// `if cond { … } else …` — three blocks, both arms rejoining at the merge.
fn lower_both_arms<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cond: Cond<'ctx>,
    then_block: &HirBlock,
    else_arm: HirElseRef<'_>,
    hints: IfHints,
) -> Result<(), CodegenError> {
    let region = CondBranch::open(
        &cg.ir(),
        cond,
        CondBranchLabels {
            then: labels::LL_IF_THEN,
            els: labels::LL_IF_ELSE,
            join: labels::LL_IF_MERGE,
        },
    )?;
    attach_hints(cg, region.branch(), hints)?;

    dispatcher::lower_block(cg, then_block)?;
    let region = region.otherwise(&cg.ir(), None)?;

    match else_arm {
        HirElseRef::Block(block) => dispatcher::lower_block(cg, block)?,
        HirElseRef::ElseIf(stmt) => dispatcher::lower(cg, stmt)?,
    }
    Ok(region.close(&cg.ir())?)
}

/// Put sema's verdicts on the `cond_br`: a branch weight when one arm is cold,
/// `!unpredictable` when the choice follows the data. The two never describe
/// the same `if` — an arm that leaves the function is not a cheap assignment.
fn attach_hints(
    cg: &ProgramCodegen<'_, '_>,
    branch: Instruction<'_>,
    hints: IfHints,
) -> Result<(), CodegenError> {
    attach_cold_arm(cg, branch, hints.cold_arm)?;
    match hints.predictability {
        BranchPredictability::Unpredictable => unpredictable_md::attach(cg.md(), branch),
        BranchPredictability::Unknown => Ok(()),
    }
}

/// Weight the `cond_br` when sema stamped one of the arms cold.
///
/// The branch's `(true, false)` edges are `(then, else-or-merge)`, so a
/// `Then`-cold arm weights the true edge and an `Else`-cold arm the same
/// profile flipped.
fn attach_cold_arm(
    cg: &ProgramCodegen<'_, '_>,
    branch: Instruction<'_>,
    cold_arm: ColdArm,
) -> Result<(), CodegenError> {
    match cold_arm {
        ColdArm::Then => branch_weights::attach(cg.md(), branch, BranchProfile::UserColdArm),
        ColdArm::Else => {
            branch_weights::attach_flipped(cg.md(), branch, BranchProfile::UserColdArm)
        }
        ColdArm::Neither => Ok(()),
    }
}

/// Terminate the merge when nothing reaches it.
///
/// Both regions (`CondGuard`, `CondBranch`) leave the builder there. An `if` whose arms all returned
/// leaves it with no predecessors and no terminator, which `verify()` rejects
/// — and the block is this site's own, never shared with a sibling `if`, so
/// an `unreachable` here cannot cut a live edge.
fn seal_merge(cg: &mut ProgramCodegen<'_, '_>) -> Result<(), CodegenError> {
    let fb = cg.ir();
    let merge = fb
        .insert_block()
        .ok_or_else(|| internal_err(msg::IF_MERGE_NOT_POSITIONED))?;
    if merge.is_unreferenced() {
        fb.unreachable()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        ColdArm, HirBlock, HirElse, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirNodeId,
        HirParameter, HirProgram, HirStmt, HirStmtKind, HirType, ParamAbiAttrs, ParamId, SlotClass,
    };

    use crate::Compiler;

    const COND_ID: u32 = 5;

    fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    /// `fn f(p : bool) : i32 { if p { return 1; } else { return 2; } }`.
    /// The condition is a runtime parameter (not a constant) so the branch
    /// survives to carry metadata, and its node id is fixed at [`COND_ID`]
    /// so a test can stamp its arm.
    fn if_function() -> HirFunction {
        let ret = |v: i128| {
            HirStmt::new(
                HirStmtKind::Return(Some(expr(0, HirType::I32, HirExprKind::IntLiteral(v)))),
                Span::dummy(),
            )
        };
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: expr(COND_ID, HirType::Bool, HirExprKind::Param(ParamId::new(0))),
                then_block: HirBlock::new(vec![ret(1)], Span::dummy()),
                else_arm: Some(HirElse::Block(HirBlock::new(vec![ret(2)], Span::dummy()))),
            }),
            Span::dummy(),
        );
        HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::Bool,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                slot_class: SlotClass::Direct,
                abi_attrs: ParamAbiAttrs::default(),
                container_move: Default::default(),
                rc_convention: Default::default(),
                nullability: Default::default(),
            }],
            return_type: HirType::I32,
            body: HirBlock::new(vec![if_stmt], Span::dummy()),
            effective_return_type: HirType::I32,
            ..Default::default()
        }
    }

    /// An `if` stamped `ColdArm::Else` (the else edge is cold) must carry a
    /// flipped `branch_weights` node — the false edge weighted 1 vs 1000 —
    /// and the module must still verify.
    #[test]
    fn test_lower_if_cold_else_arm_emits_flipped_branch_weights() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());
        hir.cold_if_arms
            .insert(HirNodeId::new(COND_ID), ColdArm::Else);

        let ir = Compiler::new("cold_if")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        // Else-cold → attach_flipped(UserColdArm=(1,1000)) → (1000, 1).
        assert!(
            ir.contains("!\"branch_weights\", i32 1000, i32 1"),
            "expected cold-else branch weights `i32 1000, i32 1`; IR:\n{ir}"
        );
    }

    /// The same `if` with no cold-arm hint carries no `!prof` at all — a
    /// plain returning `if` has no other branch-weight source.
    #[test]
    fn test_lower_if_neutral_arm_emits_no_branch_weights() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());
        // No `cold_if_arms` entry → `Neither` → no metadata.

        let ir = Compiler::new("neutral_if")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        assert!(
            !ir.contains("branch_weights"),
            "a neutral if must carry no branch weights; IR:\n{ir}"
        );
    }

    /// An `if` whose condition id sema listed as data-dependent carries
    /// `!unpredictable` on its branch and no branch weight.
    #[test]
    fn test_lower_if_unpredictable_condition_emits_unpredictable_metadata() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());
        hir.set_unpredictable_branches(HashSet::from([HirNodeId::new(COND_ID)]));

        let ir = Compiler::new("unpredictable_if")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        assert!(
            ir.contains("!unpredictable"),
            "a stamped condition must carry !unpredictable; IR:
{ir}"
        );
        assert!(
            !ir.contains("branch_weights"),
            "the hint is not a weight; IR:
{ir}"
        );
    }

    /// Without the stamp the branch carries no `!unpredictable` — the metadata
    /// is a claim, so it must come only from the verdict.
    #[test]
    fn test_lower_if_unstamped_condition_emits_no_unpredictable_metadata() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());

        let ir = Compiler::new("plain_if")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        assert!(
            !ir.contains("unpredictable"),
            "an unstamped if must not claim unpredictability; IR:
{ir}"
        );
    }
}
