//! Build `distinct !{}` LLVM metadata nodes.
//!
//! LLVM's `!llvm.loop` / `!tbaa` / `!llvm.access.group` consumers
//! identify nodes by *identity*, not by structural equality — two
//! syntactically-identical non-distinct MDNodes get uniqued into a
//! single instance and the consumers can't tell them apart. Clang
//! emits the canonical
//!
//! ```text
//!   !4 = distinct !{!4, !"foo"}
//! ```
//!
//! shape, where the first operand is a self-reference that pins
//! identity per allocation site even when two property tuples have
//! identical operands.
//!
//! inkwell 0.9 doesn't expose `metadata_node_distinct`, so we patch
//! the self-reference in via the `llvm-sys` raw API
//! (`LLVMReplaceMDNodeOperandWith`), which is re-exported through
//! `inkwell::llvm_sys` and doesn't require a separate dependency.
//!
//! [`patch_self_reference`] is the entry point — pass it an MDNode
//! value built by `Context::metadata_node` whose first operand is a
//! placeholder ; the patch overwrites slot 0 with a metadata
//! reference to the node itself.

use inkwell::values::MetadataValue;

/// Replace operand 0 of `node` with a metadata reference to the
/// node itself, producing the canonical
/// `distinct !{<node>, <other operands…>}` shape LLVM consumers
/// recognise.
///
/// # Safety
///
/// `node` must be a freshly-constructed `MDNode` value owned by
/// the caller — `LLVMReplaceMDNodeOperandWith` mutates the operand
/// in place, so any other reader holding the same `MetadataValue`
/// would see a torn write. The standard pattern is :
///
/// ```text
///   let placeholder = ctx.metadata_string("axle.identity");
///   let mut ops = vec![placeholder.into(), …rest…];
///   let node = ctx.metadata_node(&ops);
///   distinct_md::patch_self_reference(node);
/// ```
///
/// The placeholder must occupy slot 0 ; subsequent operands are
/// preserved.
pub(in crate::hir_codegen) fn patch_self_reference(node: MetadataValue<'_>) {
    // A non-node (MDString) or a node with no operands has no
    // slot 0 to overwrite; `LLVMReplaceMDNodeOperandWith(node, 0,
    // …)` would index out of bounds inside LLVM (assert in a debug
    // LLVM build, UB in release). `get_node_size` returns `None`
    // for a non-node and the operand count for a node. The sole
    // production caller always pushes a placeholder into slot 0
    // first, so this never bites today — the guard makes the
    // documented precondition mechanically sound for any future
    // caller instead of purely advisory.
    if node.get_node_size().filter(|&n| n > 0).is_none() {
        return;
    }
    // SAFETY: `node` is a freshly-built MDNode-as-value we own,
    // guaranteed above to carry at least one operand (slot 0).
    // `LLVMValueAsMetadata` returns a non-null `LLVMMetadataRef`
    // for a Value-form metadata. `LLVMReplaceMDNodeOperandWith`
    // on a non-distinct MDNode in LLVM 18 mutates operand 0 in
    // place ; the caller hasn't published the value yet, so no
    // other reader sees a torn write.
    unsafe {
        use inkwell::llvm_sys::core::{LLVMReplaceMDNodeOperandWith, LLVMValueAsMetadata};
        use inkwell::values::AsValueRef;
        let node_ref = node.as_value_ref();
        let self_md = LLVMValueAsMetadata(node_ref);
        LLVMReplaceMDNodeOperandWith(node_ref, 0, self_md);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    /// Build a function with one unconditional branch and attach
    /// `node` to it under the `llvm.loop` kind (mirroring the
    /// production caller), then return the printed module IR.
    fn attach_loop_md_and_ir(context: &Context, node: MetadataValue<'_>) -> String {
        // Module name must not contain the substring "distinct" — the
        // no-op test asserts the IR is free of it, and a polluting name
        // would always match.
        let module = context.create_module("dmd_probe");
        let builder = context.create_builder();
        let void_ty = context.void_type();
        let fn_ty = void_ty.fn_type(&[], false);
        let f = module.add_function("loop_fn", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        let body = context.append_basic_block(f, "body");
        builder.position_at_end(entry);
        let br = builder
            .build_unconditional_branch(body)
            .expect("build_branch must succeed");
        builder.position_at_end(body);
        builder.build_return(None).expect("build_return");
        let kind = context.get_kind_id("llvm.loop");
        br.set_metadata(node, kind).ok();
        module.print_to_string().to_string()
    }

    /// After patching, the canonical `distinct !{!N, …}` shape must
    /// appear: a self-referential MDNode prints with the `distinct`
    /// keyword and lists its own id as operand 0.
    #[test]
    fn patch_self_reference_produces_distinct_self_referential_node() {
        let context = Context::create();
        let placeholder = context.metadata_string("axle.identity");
        let marker = context.metadata_string("axle.loop.unroll.disable");
        let node = context.metadata_node(&[placeholder.into(), marker.into()]);
        patch_self_reference(node);
        let ir = attach_loop_md_and_ir(&context, node);
        assert!(
            ir.contains("distinct !{"),
            "patched node must print as `distinct`; got:\n{ir}"
        );
    }

    /// A node with a placeholder in slot 0 carries at least one
    /// operand, so the guard does not bite and the patch runs — the
    /// resulting module must still verify.
    #[test]
    fn patched_node_keeps_module_valid() {
        let context = Context::create();
        let placeholder = context.metadata_string("axle.identity");
        let node = context.metadata_node(&[placeholder.into()]);
        patch_self_reference(node);
        let module = context.create_module("distinct_md_verify");
        let builder = context.create_builder();
        let void_ty = context.void_type();
        let f = module.add_function("f", void_ty.fn_type(&[], false), None);
        let entry = context.append_basic_block(f, "entry");
        let body = context.append_basic_block(f, "body");
        builder.position_at_end(entry);
        let br = builder
            .build_unconditional_branch(body)
            .expect("build_branch");
        builder.position_at_end(body);
        builder.build_return(None).expect("build_return");
        br.set_metadata(node, context.get_kind_id("llvm.loop")).ok();
        module
            .verify()
            .expect("module with patched loop md must verify");
    }

    /// The slot-0 guard: patching a node with zero operands is a
    /// no-op (no out-of-bounds operand write into LLVM). The node
    /// stays an empty `!{}` and the module still verifies.
    #[test]
    fn patch_self_reference_empty_node_is_noop() {
        let context = Context::create();
        let node = context.metadata_node(&[]);
        // Must not reach the raw FFI operand write.
        patch_self_reference(node);
        let ir = attach_loop_md_and_ir(&context, node);
        assert!(
            !ir.contains("distinct"),
            "empty node must not be made self-referential; got:\n{ir}"
        );
    }
}
