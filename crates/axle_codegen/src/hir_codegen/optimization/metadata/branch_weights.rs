//! Static `!prof` branch-weight profiles attached to cold-path
//! conditional branches.
//!
//! Each profile maps a [`BranchProfile`] variant to a
//! `(taken, not_taken)` weight pair encoded in an LLVM metadata
//! node and stamped onto the matching `br` instruction. LLVM's CFG
//! layout pass uses the weights to push the cold blocks out of the
//! hot path and to seed `cold` / `hot` codegen decisions on the
//! surrounding region.
//!
//! `NullCheck` encodes "branch tested as `p != null`, true path is
//! hot". Sites whose physical branch is built on `is_null` (true =
//! null = cold) attach via [`attach_flipped`].

use axle_common::abi::llvm_md;
use inkwell::context::Context;
use inkwell::values::InstructionValue;

/// Per-profile branch weight pair. `(true_taken, false_taken)`
/// matches the operand order of `build_conditional_branch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchProfile {
    /// Post-call `axle_has_exception` poll: the throw path is
    /// extremely cold under normal execution. (1 / 2000).
    ExceptionUnwind,
    /// Runtime guards for sdiv/srem INT_MIN / -1, division-by-zero,
    /// `malloc_array` count > 0 — all rare in well-typed code.
    /// (1 / 1000).
    RuntimeErrorGuard,
    /// `while` / `for` back-edge — the continue path dominates the
    /// exit on any non-trivial loop body. (1024 / 1).
    LoopContinuation,
    /// `if (p != null) { … }` after a successful narrowing — the
    /// non-null branch is the common case in idiomatic code.
    /// (256 / 1).
    NullCheck,
    /// A user `if` / `else` arm sema proved always-cold — it leaves via
    /// `throw`, or unconditionally calls a `cold` function, on every path
    /// (`hir_analyses::cold_fn`). The true edge is the cold one; a site
    /// whose *else* arm is the cold one attaches via [`attach_flipped`].
    /// (1 / 1000).
    UserColdArm,
    /// The inlined arena bump pointer overran the active chunk, so the
    /// allocation must call out to the runtime's chunk-swap slow path
    /// (`alloc::arena_inline`). Exhaustion costs one call per chunk's
    /// worth of allocations, and a scope-marked arena rewinds the cursor
    /// on exit rather than consuming a fresh chunk — so on a bump-heavy
    /// loop this is the coldest edge in the function. The true edge is
    /// the exhausted (cold) one; the emission site branches on the
    /// inverse `fits` predicate and attaches via [`attach_flipped`].
    /// (1 / 1000).
    ArenaChunkExhausted,
}

impl BranchProfile {
    /// `(taken_when_true, taken_when_false)` weights. The numeric
    /// values are picked to be one-shot informative for the LLVM
    /// branch-prob analysis: ratios well above 1000:1 saturate the
    /// "always cold" classification, which is what we want for
    /// exception/error paths.
    pub const fn weights(self) -> (u32, u32) {
        match self {
            BranchProfile::ExceptionUnwind => (1, 2000),
            BranchProfile::RuntimeErrorGuard => (1, 1000),
            BranchProfile::LoopContinuation => (1024, 1),
            BranchProfile::NullCheck => (256, 1),
            BranchProfile::UserColdArm => (1, 1000),
            BranchProfile::ArenaChunkExhausted => (1, 1000),
        }
    }
}

/// Attach the `!prof` metadata node corresponding to `profile` onto
/// `branch_inst` (a conditional `br`). Silently no-ops if LLVM's
/// metadata layer rejects the attachment (e.g. the instruction is
/// no longer a terminator); errors are non-fatal — the branch stays
/// valid, just unannotated.
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    branch_inst: InstructionValue<'ctx>,
    profile: BranchProfile,
) {
    let (taken, not_taken) = profile.weights();
    stamp(context, branch_inst, taken, not_taken);
}

/// Like [`attach`] but with the (true, false) weights swapped. Used
/// at sites whose conditional was built on the inverse predicate
/// (e.g. `is_null` where `cond=true` is the cold null path).
pub(in crate::hir_codegen) fn attach_flipped<'ctx>(
    context: &'ctx Context,
    branch_inst: InstructionValue<'ctx>,
    profile: BranchProfile,
) {
    let (taken, not_taken) = profile.weights();
    stamp(context, branch_inst, not_taken, taken);
}

fn stamp<'ctx>(
    context: &'ctx Context,
    branch_inst: InstructionValue<'ctx>,
    taken: u32,
    not_taken: u32,
) {
    let i32_ty = context.i32_type();
    let weights_node = context.metadata_node(&[
        context.metadata_string(llvm_md::BRANCH_WEIGHTS).into(),
        i32_ty.const_int(taken as u64, false).into(),
        i32_ty.const_int(not_taken as u64, false).into(),
    ]);
    let kind = context.get_kind_id(llvm_md::KIND_PROF);
    branch_inst.set_metadata(weights_node, kind).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_directional() {
        assert_eq!(BranchProfile::ExceptionUnwind.weights(), (1, 2000));
        assert!(BranchProfile::LoopContinuation.weights().0 > 1);
    }

    #[test]
    fn cold_paths_skewed_toward_not_taken() {
        let (taken, not_taken) = BranchProfile::ExceptionUnwind.weights();
        assert!(not_taken > taken * 1000, "exception path must be cold");

        let (taken, not_taken) = BranchProfile::RuntimeErrorGuard.weights();
        assert!(not_taken > taken * 100, "runtime guard must be cold");
    }

    #[test]
    fn hot_paths_skewed_toward_taken() {
        let (taken, not_taken) = BranchProfile::LoopContinuation.weights();
        assert!(taken > not_taken * 100, "loop back-edge must be hot");

        let (taken, not_taken) = BranchProfile::NullCheck.weights();
        assert!(taken > not_taken * 100, "non-null branch must be hot");
    }

    /// `attach_flipped` must IR-stamp the (true, false) pair swapped
    /// vs `attach` for the same profile. Locks the API for sites
    /// built on `is_null` (cold-when-true) such as `??` and `?.`.
    #[test]
    fn flipped_attachment_emits_inverse_weights_in_ir() {
        use crate::Compiler;
        use axle_common::OwnershipKind;
        use axle_diagnostics::Span;
        use axle_hir::{
            HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram,
            HirStmt, HirStmtKind, HirType, ParamId,
        };

        let sp = Span::dummy();
        let f = HirFunction {
            name: "coalesce".into(),
            params: vec![
                HirParameter {
                    id: ParamId::new(0),
                    name: "p".into(),
                    ty: HirType::Nullable(Box::new(HirType::String)),
                    ownership: OwnershipKind::Borrowed,
                    span: sp,
                    slot_class: axle_hir::SlotClass::Direct,
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                    container_move: Default::default(),
                    rc_convention: Default::default(),
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "fallback".into(),
                    ty: HirType::String,
                    ownership: OwnershipKind::Borrowed,
                    span: sp,
                    slot_class: axle_hir::SlotClass::Direct,
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                    container_move: Default::default(),
                    rc_convention: Default::default(),
                },
            ],
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp,
                        HirType::String,
                        HirExprKind::NullCoalesce(axle_hir::HirNullCoalesce {
                            lhs: Box::new(HirExpr::new(
                                HirNodeId::new(1),
                                sp,
                                HirType::Nullable(Box::new(HirType::String)),
                                HirExprKind::Param(ParamId::new(0)),
                            )),
                            rhs: Box::new(HirExpr::new(
                                HirNodeId::new(2),
                                sp,
                                HirType::String,
                                HirExprKind::Param(ParamId::new(1)),
                            )),
                            branchless: false,
                        }),
                    ))),
                    sp,
                )],
                sp,
            ),
            effective_return_type: HirType::String,
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);

        let ir = Compiler::new("nc")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        let (taken, not_taken) = BranchProfile::NullCheck.weights();
        let expected = format!("!\"branch_weights\", i32 {}, i32 {}", not_taken, taken);
        assert!(
            ir.contains(&expected),
            "expected flipped branch_weights `{}`; IR:\n{}",
            expected,
            ir
        );
    }
}
