//! The self-referential `distinct !{…}` metadata node.
//!
//! LLVM uniques metadata tuples: two structurally identical `!{!"x"}`
//! collapse to one instance. The consumers that identify a node by
//! **identity** rather than by content — `!llvm.loop`, `!llvm.access.group`,
//! the root of a TBAA tree — then cannot tell two loops apart, and the
//! properties of one silently apply to the other. Clang's canonical fix is
//! a node whose first operand is the node itself: LLVM cannot unique a
//! cycle, so the node becomes `distinct` and its identity survives.
//!
//! inkwell 0.9 exposes no `metadata_node_distinct`, so slot 0 is rewritten
//! in place through `llvm-sys`. That is the whole reason this module
//! carries `unsafe`, and the reason it lives here: the alternative is every
//! back-end site that needs a distinct node re-deriving the operand
//! rewrite, its bounds guard, and its own safety argument — the same
//! encapsulation trade `gep.rs` makes.
//!
//! The caller passes **only its properties**. The identity slot is reserved
//! and filled here, so the mistake this shape invites — forgetting the
//! placeholder and having the rewrite eat the first real property — is not
//! expressible.

// The crate is `deny(unsafe_code)`; this module is one of its audited
// exemptions (the crate root lists them and says why `deny` rather than
// `forbid`). No module outside that list may repeat the `allow`.
#![allow(unsafe_code)]

use inkwell::values::{AsValueRef, BasicMetadataValueEnum};

use super::{md_node, md_string, MdNode};
use crate::context::Context;
use crate::ir::{IrError, IrResult};
use crate::metadata::MdOperand;

/// Fills the identity slot until the rewrite replaces it. Its text never
/// reaches the printed IR — it exists only so the node is built with an
/// operand at index 0 for the rewrite to overwrite.
const IDENTITY_PLACEHOLDER: &str = "axle.md.identity";

/// LLVM did not hand back a node-form value for the tuple just built. A
/// `metadata_node` always is one, so this is a belt-and-braces guard on the
/// precondition of the raw operand write — never reached in practice, and
/// the reason the raw write can be applied without a second check.
const NOT_A_NODE: &str = "distinct_self_referential: LLVM returned a non-node metadata value";

impl<'ctx> MdNode<'ctx> {
    /// Build `distinct !{<self>, properties…}` — the node shape LLVM's
    /// identity-keyed metadata consumers require.
    ///
    /// Two calls with identical `properties` yield two *distinct* nodes:
    /// that is the point. A caller that wants one shared node caches the
    /// result itself.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) if the value LLVM returns for the tuple is not a
    /// node carrying at least the identity operand.
    pub fn distinct_self_referential(
        ctx: &'ctx Context,
        properties: &[MdOperand<'ctx>],
    ) -> IrResult<MdNode<'ctx>> {
        let ctx = ctx.llvm();
        let mut operands: Vec<BasicMetadataValueEnum<'ctx>> =
            Vec::with_capacity(properties.len() + 1);
        operands.push(md_string(ctx, IDENTITY_PLACEHOLDER).into());
        operands.extend(properties.iter().map(MdOperand::llvm));
        let node = md_node(ctx, &operands);

        // A non-node value, or a node with no operands, has no slot 0:
        // `LLVMReplaceMDNodeOperandWith(…, 0, …)` would index out of bounds
        // inside LLVM (an assert in a debug build, undefined behaviour in a
        // release one). The placeholder above guarantees one operand; this
        // reads the guarantee back rather than assuming it.
        if node.0.get_node_size().filter(|&n| n > 0).is_none() {
            return Err(IrError::shape(NOT_A_NODE));
        }

        // SAFETY: `node` is the tuple this call just built and has not
        // published, so no other reader can observe the operand rewrite in
        // progress. The guard above proves it is a node-form value with at
        // least one operand, which is the precondition of
        // `LLVMReplaceMDNodeOperandWith` at index 0.
        // `LLVMValueAsMetadata` on a value-form metadata returns its
        // non-null metadata view, which is exactly the replacement operand
        // the self-reference needs.
        unsafe {
            use inkwell::llvm_sys::core::{LLVMReplaceMDNodeOperandWith, LLVMValueAsMetadata};
            let node_ref = node.0.as_value_ref();
            let self_md = LLVMValueAsMetadata(node_ref);
            LLVMReplaceMDNodeOperandWith(node_ref, 0, self_md);
        }
        Ok(node)
    }
}
