//! Runtime type information for `x is T`.
//!
//! A class that needs one carries a hidden `__type_id` slot (declared by
//! `decl_types::declare_all`, placed and valued by `rtti_tag`). Allocation sites
//! stamp it with the class's **runtime tag** before the constructor runs
//! (`heap::construct_into` for a direct `new`; the spawn ctor thunk on a worker).
//!
//! `rtti_tag` mints the number for the stamp and for this check alike, so the two
//! cannot spell one class differently, and derives it from the class's name
//! rather than its `TypeId` because the object may have been built by another
//! compilation.
//!
//! The check is unrolled at codegen time: it loads the receiver's tag and emits
//! an `(tag == c1) || (tag == c2) || …` chain over an **accept set** of concrete
//! classes, with no runtime helper or global table. Two target families share
//! one lowering:
//!
//! * **`x is Trait`**: the accept set is the trait's concrete implementers,
//!   read through `read::class::trait_implementers` (the
//!   `HirProgram::trait_impl_closure` stamped by
//!   `hir_analyses::trait_impl_closure`). A value typed as one trait or a base
//!   class is thereby queried for a *different* trait capability
//!   (`if (m is Flies)`). No implementer folds to a constant `false`.
//! * **`x is Class`**: the accept set is `{ C ∪ descendants_of(C) }`, the
//!   descendants read through `read::class::descendants` (stamped by sema from
//!   one inverse-`base` index) with `C` put back because the stamp is strict.
//!   An empty descendant list therefore accepts `C` alone, which errs towards
//!   rejecting a subclass that should have matched rather than admitting one
//!   that should not. `HirProgram::subclass_closure` is a different set (filled
//!   for [`HirTypeDef::Exception`] carriers only) and cannot stand in.
//!
//! The receiver reaches the slot through `rtti_tag`: `tag_slot_ptr` for a
//! class-typed receiver, `header_tag_ptr` for a trait-typed one.

use axle_hir_core::ids::TypeId;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirTypeDef;

use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Addr, Cond, Pointer, Value};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::invariant_md;
use crate::read;

/// `expr is T`: loads the receiver's runtime tag and compares it against the
/// accept set of `against` (its class-descendant set or its trait-implementer
/// closure). `!is` is `LogicalNot(TypeCheck(..))` upstream, so only the positive
/// check is emitted here.
pub(crate) fn type_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    against: TypeId,
) -> Result<Value<'ctx>, CodegenError> {
    let recv_class = expr
        .ty
        .peel_class_id()
        .ok_or_else(|| internal_err(msg::is_check_receiver_not_class(&expr.ty)))?;
    let recv_val = cg.lower_expr(expr)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    let tag_ptr = tag_pointer(cg, recv_class, recv_ptr)?;
    let tag_loaded = cg.ir().load_at(tag_ptr, labels::LL_RTTI_TAG_LOAD)?;
    // No `!range`: a normal class's tag is name-derived and spread over the whole
    // word, not an index below the type count, and a `!range` claiming otherwise
    // would let LLVM fold away the comparisons that are the check.
    invariant_md::attach_to_load_value(cg.md(), tag_loaded)?;
    let tag = downcast::expect_int(tag_loaded, "an RTTI tag slot holds an integer")?;

    let accept = accept_set(cg, against);
    let mut result: Option<Cond<'ctx>> = None;
    for id in accept {
        // The value the allocation stamped, from the same owner.
        let case = cg.rtti_tag_const(id)?;
        let cmp = cg
            .ir()
            .int_compare(IntCmp::Eq, tag, case, labels::LL_RTTI_IS_CHECK)?;
        result = Some(match result {
            None => cmp,
            Some(prev) => cg.ir().cond_or(prev, cmp, labels::LL_RTTI_IS_CHECK)?,
        });
    }
    let bool_result = result.unwrap_or_else(|| cg.const_bool(false)).as_int();
    Ok(bool_result.into())
}

/// The receiver's `__type_id` slot: `tag_slot_ptr` for a class receiver (index 0
/// stays correct when `recv_class` is a base of the concrete runtime class),
/// `header_tag_ptr` for a trait-typed one.
fn tag_pointer<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    recv_class: TypeId,
    recv_ptr: Pointer<'ctx>,
) -> Result<Addr<'ctx>, CodegenError> {
    match cg.type_def(recv_class) {
        Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => {
            let receiver_st = cg.resolve_struct_type(recv_class)?;
            cg.tag_slot_ptr(receiver_st, recv_ptr, recv_class)
        }
        Some(HirTypeDef::Trait { .. }) => Ok(cg.header_tag_ptr(recv_ptr)),
        Some(HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. })
        | None => Err(internal_err(msg::IS_CHECK_NON_CLASS_TYPEDEF)),
    }
}

/// The concrete `TypeId`s a runtime tag must match for `x is against`: the
/// trait's implementer closure, or the class's descendant set with the target
/// put back, both stamped by sema for exactly this question.
fn accept_set(cg: &ProgramCodegen, against: TypeId) -> Vec<TypeId> {
    match cg.type_def(against) {
        Some(HirTypeDef::Trait { .. }) => read::class::trait_implementers(cg, against),
        Some(
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. },
        )
        | None => class_accept_set(cg, against),
    }
}

/// `{ target } ∪ descendants_of(target)`, in ascending `TypeId` order.
///
/// The `(tag == c1) || …` chain computes the same boolean in any order but emits
/// different IR, so a stable order keeps a build from differing from itself.
fn class_accept_set(cg: &ProgramCodegen, target: TypeId) -> Vec<TypeId> {
    let mut out = Vec::with_capacity(read::class::descendants(cg, target).len() + 1);
    out.push(target);
    out.extend_from_slice(read::class::descendants(cg, target));
    out.sort_unstable();
    out
}
