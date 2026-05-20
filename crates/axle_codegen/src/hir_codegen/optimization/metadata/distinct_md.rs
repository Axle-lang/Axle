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
    // SAFETY: `node` is a freshly-built MDNode-as-value we own.
    // `LLVMValueAsMetadata` returns a non-null `LLVMMetadataRef`
    // for a Value-form metadata. `LLVMReplaceMDNodeOperandWith`
    // on a non-distinct MDNode in LLVM 18 mutates the operand in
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
