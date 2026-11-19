//! Lowerers for expression nodes whose payload is a struct: each unpacks its
//! node into the argument shape the memory lowerer takes, so the dispatcher keeps
//! one call per arm.
//!
//! Entry: the payload of one node. Exit: the value the memory lowerer yields;
//! every field is copied off the node and nothing is derived.

use axle_hir::{ArrayCountProof, HirArenaAllocation, HirIndexExpr, HirNewArray, HirType};

use axle_codegen_kernel::ir::Value;

use super::{allocation, mem, ProgramCodegen};
use crate::error::CodegenError;

/// `receiver[idx]`: the access facts sema stamped on the node, handed on as one
/// group.
pub(in crate::hir_codegen) fn index<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: &HirIndexExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let access = mem::IndexAccess {
        receiver: &node.receiver,
        idx: &node.idx,
        idx_signedness: node.idx_signedness,
        check: node.check.value,
        len_source: node.len_source,
    };
    mem::index(cg, access, node.bytes, result_ty)
}

/// `new T[count]`.
pub(in crate::hir_codegen) fn new_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: &HirNewArray,
) -> Result<Value<'ctx>, CodegenError> {
    mem::new_array(
        cg,
        &node.elem,
        &node.count,
        node.strategy,
        ArrayCountProof {
            check: node.runtime_check,
            ceiling: *node.count_ceiling,
        },
        node.data_init,
        node.supersedes.as_deref(),
    )
}

/// An arena-bump construction; the node's own constructor disposition says
/// whether `ctor_inline` already spliced the body in.
pub(in crate::hir_codegen) fn arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: &HirArenaAllocation,
) -> Result<Value<'ctx>, CodegenError> {
    allocation::arena_alloc(cg, allocation::AllocSite::arena(node))
}
