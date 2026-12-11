//! `!unpredictable` metadata on a conditional branch — a claim that no pattern
//! the hardware could learn decides which way it goes.
//!
//! LLVM reads it twice. `SimplifyCFG` folds a diamond whose arms are cheap into
//! a `select` and, seeing the claim, spends a larger speculation budget on it,
//! carrying the node onto the `select` it builds. The x86 conditional-move
//! converter then leaves that `select` alone instead of rebuilding the branch
//! it judges cheaper when the value sits on a loop-carried chain. The node
//! carries no operands: its presence is the assertion.
//!
//! The claim is a hint and never a promise LLVM must keep, so attaching it to a
//! branch that turns out to be predictable costs speed and nothing else.

use axle_common::abi::llvm_md;

use axle_codegen_llvm_kernel::annotate::MdBuilder;
use axle_codegen_llvm_kernel::ir::Instruction;

use crate::error::CodegenError;

/// Attach `!unpredictable !{}` to `branch_inst`, a conditional `br`.
pub(in crate::hir_codegen) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    branch_inst: Instruction<'ctx>,
) -> Result<(), CodegenError> {
    md.stamp(branch_inst, llvm_md::KIND_UNPREDICTABLE, &[])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
    use axle_codegen_llvm_kernel::ir::{Context, Value};
    use axle_codegen_llvm_kernel::widths::SignFill;

    use super::*;

    /// A conditional branch carries the node, and the module still verifies.
    #[test]
    fn test_attach_stamps_an_empty_unpredictable_node_on_a_conditional_branch() {
        let context = Context::new();
        let module = context.open_module("unpredictable_md_test");
        let builder = context.open_builder();

        let i64_ty = context.types().int(IntBits::B64);
        let fn_ty = FnParams::new().and(i64_ty).fn_type(i64_ty);
        let f = module.declare_function("choose", fn_ty, None);
        let ir = builder.ir();
        let entry = ir.append_in(f, "entry");
        let then = ir.append_in(f, "then");
        let other = ir.append_in(f, "other");
        ir.position(entry);
        let operand = f
            .param(0)
            .and_then(Value::as_int)
            .expect("an i64 parameter");
        let condition = ir
            .int_compare(
                IntCmp::signed(OrderRel::Lt),
                operand,
                i64_ty.const_bits(0, SignFill::Zeroed),
                "negative",
            )
            .expect("a comparison builds");
        let branch = ir
            .cond_br(condition, then, other)
            .expect("a conditional branch builds");
        attach(MdBuilder::new(&context), branch).expect("attach unpredictable");
        for block in [then, other] {
            ir.position(block);
            ir.ret(Some(operand.into())).expect("ret");
        }

        let text = module.ir_text();
        assert!(
            module.verify().is_ok(),
            "the module must verify:
{text}"
        );
        assert!(
            text.contains("!unpredictable"),
            "the branch must carry !unpredictable; got:
{text}"
        );
        assert!(
            text.contains("= !{}"),
            "the node must carry no operands; got:
{text}"
        );
    }
}
