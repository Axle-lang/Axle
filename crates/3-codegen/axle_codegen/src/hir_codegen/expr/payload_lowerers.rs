//! Lowerers for expression nodes whose payload is a struct: each unpacks its
//! node into the argument shape the memory lowerer takes, so the dispatcher keeps
//! one call per arm.
//!
//! Entry: the payload of one node. Exit: the value the memory lowerer yields;
//! every field is copied off the node and nothing is derived.

use axle_hir::{HirArenaAllocation, HirIndexExpr, HirMallocArray, HirType};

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
        check: node.check,
        len_source: node.len_source,
    };
    mem::index(cg, access, node.bytes, result_ty)
}

/// `malloc<T>(count)`.
pub(in crate::hir_codegen) fn malloc_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: &HirMallocArray,
) -> Result<Value<'ctx>, CodegenError> {
    mem::malloc_array(
        cg,
        &node.elem,
        &node.count,
        node.strategy,
        node.runtime_check,
        mem::DataInit::zeroed_if(node.zero_data),
        node.supersedes.as_deref(),
    )
}

/// An arena-bump construction. `HirArenaAllocation` carries no splice
/// disposition (`ctor_inline` never rewrites an arena site), so its constructor
/// is always invoked.
pub(in crate::hir_codegen) fn arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: &HirArenaAllocation,
) -> Result<Value<'ctx>, CodegenError> {
    let site =
        allocation::AllocSite::invoked(node.ty, &node.args, node.unwind.replay(), node.ctor_fid)
            .with_finalizer(node.finalizer);
    allocation::arena_alloc(cg, site)
}
