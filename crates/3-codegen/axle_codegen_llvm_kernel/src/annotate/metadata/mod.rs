//! LLVM metadata construction & attachment — the raw inkwell plumbing a
//! back-end repeats to stamp `!range` / `!tbaa` / `!prof` / … onto its
//! instructions, kept out of the lowerers.
//!
//! Mechanism only: the kernel *builds* the metadata tuple a caller
//! describes and *attaches* it to an instruction, surfacing an attach
//! failure as [`IrError::Shape`] instead of swallowing it. *Which*
//! metadata a back-end stamps, on which instruction, and why it is sound,
//! stays the back-end's decision — this module names no Axle concept
//! (R-09: the L0 kernel depends only on inkwell).
//!
//! The door is [`MdBuilder`]: it holds the context, builds the operands and the
//! node, resolves the kind and performs the attach in one call. The primitives
//! it is built on — [`md_string`] / [`md_node`] / [`kind_id`] /
//! [`set_metadata`] / [`branch_weights_node`] — stay crate-private, because a
//! back end reaching past the door would assemble a node the door never checked
//! and pair it with a kind chosen somewhere else. `set_metadata` also returns
//! the failure the raw `inst.set_metadata(..).ok()` idiom drops, typed so a
//! caller can `?` it.
//!
//! [`MdNode::distinct_self_referential`] (in `distinct.rs`) builds the one
//! node shape LLVM will not unique, for the consumers that key on identity.
//!
//! `Module::overwrite_named_metadata_strings` (in `rewrite.rs`) changes the
//! text a named metadata carries, the one edit to it LLVM's C API allows.

mod distinct;
mod labels;
mod node;
mod rewrite;
mod writer;

pub use node::MdNode;
pub(crate) use node::{branch_weights_node, kind_id, md_node, md_string, set_metadata};
pub use writer::{MdBuilder, MdOperand};

#[cfg(test)]
mod tests;
