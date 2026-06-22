//! Runtime type information for `x is T`.
//!
//! Each class struct ends with a hidden `__type_id : i32` slot
//! (appended by `decl_types::declare_all`). Allocation sites stamp
//! the slot with the class's `TypeId.0` immediately after the
//! constructor returns (`allocation::stamp_type_id` for direct
//! `new`; the spawn ctor thunk does the same when run on a worker).
//!
//! The check itself is fully unrolled at codegen time: for `x is C`
//! we collect the static set `{ C ∪ descendants_of(C) }` (walked
//! from the codegen `class_bases` index) and emit an `(tag == c1)
//! || (tag == c2) || …` chain. No runtime helper, no global table
//! — LLVM folds the chain into a switch / icmp+or sequence under
//! `-O1+`. Empty descendant set (no class declares the requested
//! type as base) collapses to a single comparison against the
//! exact id, mirroring the static `User as User` cast classifier.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::{invariant_md, range_md};
use crate::labels;
use axle_hir::{HirExpr, HirTypeDef, TypeId};
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::IntPredicate;

/// `expr is T` — load the receiver's runtime tag and compare against
/// the static descendant set of `against`. The `!is` form is lowered
/// upstream as `LogicalNot(TypeCheck(..))`, so this emits the positive
/// check only.
pub(in crate::hir_codegen) fn type_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    against: TypeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let recv_class = expr
        .ty
        .peel_class_id()
        .ok_or_else(|| internal_err(msg::is_check_receiver_not_class(&expr.ty)))?;
    if !matches!(cg.type_def(recv_class), Some(HirTypeDef::Class { .. })) {
        return Err(internal_err(msg::IS_CHECK_NON_CLASS_TYPEDEF));
    }
    let receiver_st = cg.resolve_struct_type(recv_class)?;

    let recv_val = cg.lower_expr(expr)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    // `tag_slot_ptr` places the load at `recv_class`'s tag offset — index
    // 0 for a normal (header) class, so the read is correct even when
    // `recv_class` is a base of the concrete runtime class (an upcast
    // receiver); the trailing slot for a throwable class.
    let tag_ptr = cg.tag_slot_ptr(receiver_st, recv_ptr, recv_class)?;
    let i32_ty = cg.context.i32_type();
    let tag_loaded = cg
        .mcg
        .builder
        .build_load(i32_ty, tag_ptr, labels::LL_RTTI_TAG_LOAD)?;
    range_md::attach_tag_range(cg.context, tag_loaded, cg.hir.types.len() as u64);
    invariant_md::attach_to_load_value(cg.context, tag_loaded);
    let tag = tag_loaded.into_int_value();

    let accept = collect_descendants(cg, against);
    let mut result: Option<IntValue<'ctx>> = None;
    for id in accept {
        let cmp = cg.mcg.builder.build_int_compare(
            IntPredicate::EQ,
            tag,
            i32_ty.const_int(id.0 as u64, false),
            labels::LL_RTTI_IS_CHECK,
        )?;
        result = Some(match result {
            None => cmp,
            Some(prev) => cg
                .mcg
                .builder
                .build_or(prev, cmp, labels::LL_RTTI_IS_CHECK)?,
        });
    }
    let bool_result = result.unwrap_or_else(|| cg.context.bool_type().const_int(0, false));
    Ok(bool_result.into())
}

/// Static descendant set: every class whose `base` chain reaches
/// `target` (inclusive of `target` itself). Walked from
/// `cg.indices.class_bases`. Linear in the total number of classes
/// times the average inheritance depth — fine at codegen time.
fn collect_descendants(cg: &ProgramCodegen, target: TypeId) -> Vec<TypeId> {
    let mut out = vec![target];
    for &id in cg.indices.class_bases.keys() {
        if id == target {
            continue;
        }
        if reaches(cg, id, target) {
            out.push(id);
        }
    }
    // `class_bases` is a `HashMap`, so its key iteration order varies
    // run-to-run. Sort by `TypeId.0` so the emitted `(tag == c1) || …`
    // chain is deterministic and the build is bit-reproducible —
    // mirroring `interface_dispatch::implementor_rows`, which sorts its
    // switch order for the same reason. The boolean result is
    // order-independent (`||` is commutative).
    out.sort_unstable();
    out
}

fn reaches(cg: &ProgramCodegen, start: TypeId, target: TypeId) -> bool {
    let mut cur = start;
    let mut depth = 0;
    while depth < axle_common::limits::MAX_INHERITANCE_DEPTH {
        depth += 1;
        match cg.indices.class_bases.get(&cur) {
            Some(Some(base)) if *base == target => return true,
            Some(Some(base)) => cur = *base,
            _ => return false,
        }
    }
    false
}
