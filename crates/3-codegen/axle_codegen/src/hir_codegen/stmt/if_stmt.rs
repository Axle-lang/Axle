//! `if` / `else` / `else-if` statement lowering.
//!
//! Emits a 2-or-3-block diamond. When the source has no `else`
//! and no `else if`, the false-edge branches straight to the
//! merge block — no empty `if.else` BB.

use super::dispatcher;
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;
use axle_hir::{ColdArm, HirBlock, HirExpr, HirStmt};

pub(in crate::hir_codegen) fn lower_if<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    condition: &HirExpr,
    then_block: &HirBlock,
    else_block: Option<&HirBlock>,
    else_if: Option<&HirStmt>,
    cold_arm: ColdArm,
) -> Result<(), CodegenError> {
    let cond = cg.lower_int(condition)?;

    // If the source has no `else` and no `else if` arm, the cond's
    // false-edge can branch directly to the merge BB — there's no
    // body to lower. Saves an empty `if.else` BB whose only
    // instruction would be an unconditional branch to merge.
    let has_else_arm = else_block.is_some() || else_if.is_some();
    // Append the blocks and the conditional branch in one plumbing
    // burst, then release the builder so the branch bodies can lower
    // through `&mut cg`. `merge_bb` is freshly allocated and never
    // shared with a sibling `if` site; the `unreachable` insertion
    // below relies on that ownership.
    let (else_bb, merge_bb, branch_inst) = {
        let fb = cg.ir();
        let then_bb = fb.append(labels::LL_IF_THEN)?;
        let else_bb = if has_else_arm {
            Some(fb.append(labels::LL_IF_ELSE)?)
        } else {
            None
        };
        let merge_bb = fb.append(labels::LL_IF_MERGE)?;
        let branch_inst = fb.cond_br(cond, then_bb, else_bb.unwrap_or(merge_bb))?;
        fb.position(then_bb);
        (else_bb, merge_bb, branch_inst)
    };
    // The `cond_br`'s (true, false) edges are (then, else-or-merge). A
    // `Then`-cold arm makes the true edge cold; an `Else`-cold arm makes
    // the false edge cold, so it attaches the same profile flipped.
    match cold_arm {
        ColdArm::Then => {
            branch_weights::attach(cg.context, branch_inst, BranchProfile::UserColdArm)?
        }
        ColdArm::Else => {
            branch_weights::attach_flipped(cg.context, branch_inst, BranchProfile::UserColdArm)?
        }
        ColdArm::Neither => {}
    }
    dispatcher::lower_block(cg, then_block)?;
    cg.ir().branch_to(merge_bb)?;

    if let Some(else_bb) = else_bb {
        cg.ir().position(else_bb);
        if let Some(eb) = else_block {
            dispatcher::lower_block(cg, eb)?;
        } else if let Some(ei) = else_if {
            dispatcher::lower(cg, ei)?;
        }
        cg.ir().branch_to(merge_bb)?;
    }

    // merge — leave the builder positioned at it even if both
    // branches returned; a later stmt will put instructions in the
    // merge, and if it stays empty LLVM verify will catch an
    // unterminated block. We insert an unreachable if needed.
    let fb = cg.ir();
    fb.position(merge_bb);
    if merge_bb.get_first_use().is_none() {
        fb.unreachable()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Compiler;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        ColdArm, HirBlock, HirElse, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirNodeId,
        HirParameter, HirProgram, HirStmt, HirStmtKind, HirType, ParamId,
    };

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
                slot_class: axle_hir::SlotClass::Direct,
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
                container_move: Default::default(),
                rc_convention: Default::default(),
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
}
