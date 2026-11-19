//! `if` / `else` / `else-if` statement lowering.
//!
//! The `else` arm's presence picks the shape. A bare `if` is a one-armed
//! [`CondGuard`]: the false edge branches straight to the merge, so no empty
//! `if.else` block is appended. An `if` with an arm is a two-way [`CondBranch`].
//!
//! Neither is assembled here; what stays is the branch's metadata (weights,
//! `!unpredictable`) and the merge's terminator, facts about the *program* the
//! kernel has no view on.

use axle_hir::stmt::BranchPredictability;
use axle_hir::{ColdArm, HirBlock, HirElseRef, HirIfStmt};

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

/// The part of an `if` both arm shapes share: the lowered condition, the
/// `then` block and the branch hints.
struct IfBranch<'a, 'ctx> {
    cond: Cond<'ctx>,
    then_block: &'a HirBlock,
    hints: IfHints,
}

/// Lowers an `if` statement, reading both hints sema stamped on its condition
/// node: the cold arm (`cold_if_arms`) and the predictability
/// (`unpredictable_branches`). An absent key is the neutral value of each.
pub(in crate::hir_codegen) fn lower_if_stmt<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    i: &HirIfStmt,
) -> Result<(), CodegenError> {
    let hints = IfHints {
        cold_arm: read::program::cold_if_arm(cg, i.condition.id),
        predictability: read::program::branch_predictability(cg, i.condition.id),
    };
    let branch = IfBranch {
        cond: cg.lower_cond(&i.condition)?,
        then_block: &i.then_block,
        hints,
    };

    match i.else_branch() {
        Some(arm) => lower_both_arms(cg, branch, arm)?,
        None => lower_then_only(cg, branch)?,
    }

    seal_merge(cg)
}

/// `if cond { … }` with no arm: two blocks, the false edge reaching the merge
/// directly.
fn lower_then_only<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    branch: IfBranch<'_, 'ctx>,
) -> Result<(), CodegenError> {
    let guard = CondGuard::open(
        &cg.ir(),
        branch.cond,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_IF_THEN,
            join: labels::LL_IF_MERGE,
        },
    )?;
    attach_hints(cg, guard.branch(), branch.hints)?;

    dispatcher::lower_block(cg, branch.then_block)?;
    Ok(guard.close(&cg.ir())?)
}

/// `if cond { … } else …`: three blocks, both arms rejoining at the merge.
fn lower_both_arms<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    branch: IfBranch<'_, 'ctx>,
    else_arm: HirElseRef<'_>,
) -> Result<(), CodegenError> {
    let region = CondBranch::open(
        &cg.ir(),
        branch.cond,
        CondBranchLabels {
            then: labels::LL_IF_THEN,
            els: labels::LL_IF_ELSE,
            join: labels::LL_IF_MERGE,
        },
    )?;
    attach_hints(cg, region.branch(), branch.hints)?;

    dispatcher::lower_block(cg, branch.then_block)?;
    let region = region.otherwise(&cg.ir(), None)?;

    match else_arm {
        HirElseRef::Block(block) => dispatcher::lower_block(cg, block)?,
        HirElseRef::ElseIf(stmt) => dispatcher::lower(cg, stmt)?,
    }
    Ok(region.close(&cg.ir())?)
}

/// Puts sema's verdicts on the `cond_br`: a branch weight when one arm is cold,
/// `!unpredictable` when the choice follows the data. The two never describe the
/// same `if`, since an arm that leaves the function is not a cheap assignment.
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

/// Weights the `cond_br` when sema stamped one arm cold. The `(true, false)`
/// edges are `(then, else-or-merge)`: a `Then`-cold arm weights the true edge,
/// an `Else`-cold arm the same profile flipped.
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

/// Terminates the merge when nothing reaches it.
///
/// Both regions ([`CondGuard`], [`CondBranch`]) leave the builder there. An
/// `if` whose arms all returned leaves it with no predecessors and no
/// terminator, which `verify()` rejects; the block is this site's own, so an
/// `unreachable` cannot cut a live edge.
fn seal_merge(cg: &mut ProgramCodegen<'_, '_>) -> Result<(), CodegenError> {
    let ir = cg.ir();
    let merge = ir
        .insert_block()
        .ok_or_else(|| internal_err(msg::IF_MERGE_NOT_POSITIONED))?;
    if merge.is_unreferenced() {
        ir.unreachable()?;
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

    /// `return <value>;` as a statement.
    fn return_const(value: i128) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(expr(0, HirType::I32, HirExprKind::IntLiteral(value)))),
            Span::dummy(),
        )
    }

    /// `if p { return 1; }` followed by `else_arm`, the condition a runtime
    /// parameter (not a constant) so the branch survives to carry metadata. Its
    /// node id is `condition_id`, so a test can stamp its arm.
    fn if_stmt(condition_id: u32, else_arm: Option<HirElse>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: expr(
                    condition_id,
                    HirType::Bool,
                    HirExprKind::Param(ParamId::new(0)),
                ),
                then_block: HirBlock::new(vec![return_const(1)], Span::dummy()),
                else_arm,
            }),
            Span::dummy(),
        )
    }

    /// `fn f(p : bool) : i32 { body }` with the condition parameter `p`.
    fn function_with_body(body: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                caller_elements: Default::default(),
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::Bool,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                slot_class: SlotClass::Direct,
                abi_attrs: ParamAbiAttrs::default(),
                container_move: Default::default(),
                rc_convention: Default::default(),
                body_keep: Default::default(),
                nullability: Default::default(),
                passing: Default::default(),
            }],
            return_type: HirType::I32,
            body: HirBlock::new(body, Span::dummy()),
            effective_return_type: HirType::I32,
            ..Default::default()
        }
    }

    /// `fn f(p : bool) : i32 { if p { return 1; } else { return 2; } }`.
    fn if_function() -> HirFunction {
        function_with_body(vec![if_stmt(
            COND_ID,
            Some(HirElse::Block(HirBlock::new(
                vec![return_const(2)],
                Span::dummy(),
            ))),
        )])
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

    /// `ColdArm::Then` weights the true edge as the cold one, the unflipped order
    /// that the else-arm test inverts.
    #[test]
    fn test_lower_if_cold_then_arm_emits_unflipped_branch_weights() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());
        hir.cold_if_arms
            .insert(HirNodeId::new(COND_ID), ColdArm::Then);

        let ir = Compiler::new("cold_then_if")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        assert!(
            ir.contains("!\"branch_weights\", i32 1, i32 1000"),
            "expected cold-then branch weights `i32 1, i32 1000`; IR:\n{ir}"
        );
    }

    /// A bare `if` has no else block: its false edge is the merge itself, and the
    /// true edge enters the `then` block.
    #[test]
    fn test_lower_if_without_else_branches_the_false_edge_to_the_merge() {
        let mut hir = HirProgram::new();
        hir.push_function(function_with_body(vec![
            if_stmt(COND_ID, None),
            return_const(0),
        ]));

        let ir = Compiler::new("then_only_if")
            .compile_hir_to_ir_str_raw(&hir)
            .expect("must compile");

        assert!(
            ir.contains("label %if.then, label %if.merge"),
            "the false edge must reach the merge directly; IR:\n{ir}"
        );
        assert!(
            !ir.contains("if.else"),
            "a bare if has no else block; IR:\n{ir}"
        );
    }

    /// An `if` with an else arm branches to both arms, the true edge to `then` and
    /// the false edge to `else`.
    #[test]
    fn test_lower_if_with_else_branches_to_the_then_and_else_arms() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());

        let ir = Compiler::new("two_arm_if")
            .compile_hir_to_ir_str_raw(&hir)
            .expect("must compile");

        assert!(
            ir.contains("label %if.then, label %if.else"),
            "the condition must choose between the two arms; IR:\n{ir}"
        );
        assert!(ir.contains("if.else:"), "IR:\n{ir}");
    }

    /// Both arms return, so nothing reaches the merge: it is sealed `unreachable`
    /// instead of being left without a terminator.
    #[test]
    fn test_lower_if_with_both_arms_returning_seals_the_merge_unreachable() {
        let mut hir = HirProgram::new();
        hir.push_function(if_function());

        let ir = Compiler::new("returning_if")
            .compile_hir_to_ir_str_raw(&hir)
            .expect("must compile");

        assert!(ir.contains("if.merge:"), "IR:\n{ir}");
        assert!(
            ir.contains("unreachable"),
            "a merge no edge reaches must be sealed; IR:\n{ir}"
        );
    }

    /// An `else if` is a nested `if` in the else arm, so a chain of two conditions
    /// emits one conditional branch per condition.
    #[test]
    fn test_lower_else_if_chain_emits_one_conditional_branch_per_condition() {
        let inner = if_stmt(
            COND_ID + 1,
            Some(HirElse::Block(HirBlock::new(
                vec![return_const(4)],
                Span::dummy(),
            ))),
        );
        let mut hir = HirProgram::new();
        hir.push_function(function_with_body(vec![if_stmt(
            COND_ID,
            Some(HirElse::ElseIf(Box::new(inner))),
        )]));

        let ir = Compiler::new("else_if_chain")
            .compile_hir_to_ir_str_raw(&hir)
            .expect("must compile");

        assert_eq!(ir.matches("br i1 ").count(), 2, "IR:\n{ir}");
    }
}
