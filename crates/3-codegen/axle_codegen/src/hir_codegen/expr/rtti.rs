//! Runtime type information for `x is T`.
//!
//! Each class struct ends with a hidden `__type_id : i32` slot
//! (appended by `decl_types::declare_all`). Allocation sites stamp
//! the slot with the class's **runtime tag** before the constructor
//! runs, so the constructor body can already observe it
//! (`heap::stamp_type_id` for direct `new`; the spawn ctor thunk stamps
//! when run on a worker).
//! `rtti_tag::rtti_tag_value` mints that number for the stamp and for
//! this check alike, so the two cannot spell one class differently —
//! and it is derived from the class's name rather than its `TypeId`,
//! because the object may have been built by another compilation.
//!
//! The check is fully unrolled at codegen time: it loads the
//! receiver's tag and emits an `(tag == c1) || (tag == c2) || …` chain
//! over an **accept set** of concrete classes. No runtime helper, no
//! global table — LLVM folds the chain into a switch / icmp+or sequence
//! under `-O2+`. Two target families share one lowering:
//!
//! * **`x is Trait`** — the accept set is the trait's concrete
//!   implementer closure, read off `program.trait_impl_closure(trait)`
//!   (stamped by sema's `hir_analyses::trait_impl_closure`; codegen does
//!   not re-derive it — CONV-001). A value typed as one trait or a base
//!   class is thereby queried at runtime for a *different* trait
//!   capability (`if (m is Flies)`). An empty closure (no implementer)
//!   folds to a constant `false`.
//! * **`x is Class`** — the accept set is `{ C ∪ descendants_of(C) }`, read off
//!   `axle_hir::ClassFacts::descendants` (stamped by sema's
//!   `hir_analyses::subclass_closure`, from one inverse-`base` index). Its
//!   strict spelling is why `C` is put back
//!   here; an empty list therefore accepts `C` alone, which rejects a subclass
//!   that should have matched rather than admitting one that should not.
//!   `HirProgram::subclass_closure` beside it is a different set and cannot
//!   stand in: sema fills that one for `HirTypeDef::Exception` carriers only.
//!
//! Either receiver shape reaches the slot through `rtti_tag`, which owns where
//! it sits: `tag_slot_ptr` for a class-typed receiver, `header_tag_ptr` for a
//! trait-typed one.

use axle_hir::{HirExpr, HirTypeDef, TypeId};

use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Addr, Cond, Pointer, Value};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::invariant_md;
use crate::hir_codegen::read;
use crate::labels;

/// `expr is T` — load the receiver's runtime tag and compare against
/// the accept set of `against` (its class-descendant set, or its
/// concrete trait-implementer closure). The `!is` form is lowered
/// upstream as `LogicalNot(TypeCheck(..))`, so this emits the positive
/// check only.
pub(in crate::hir_codegen) fn type_check<'ctx, 'hir>(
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
    // No `!range` on the load. A normal class's tag is derived from its name
    // (`rtti_tag`), so it is a value spread over the whole word, not an index
    // below the program's type count — and a `!range` that claimed otherwise
    // would license LLVM to fold away comparisons that are the whole check.
    invariant_md::attach_to_load_value(cg.md(), tag_loaded)?;
    let tag = downcast::expect_int(tag_loaded, "an RTTI tag slot holds an integer")?;

    let accept = accept_set(cg, against);
    let mut result: Option<Cond<'ctx>> = None;
    for id in accept {
        // The same value the allocation stamped — `rtti_tag` owns it, so a
        // reader cannot spell the receiver's identity differently from the
        // writer.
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

/// The receiver's `__type_id` slot. A class receiver routes through
/// `tag_slot_ptr`, whose index 0 stays correct even when `recv_class` is a
/// base of the concrete runtime class; a trait-typed one through
/// `header_tag_ptr`.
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
        _ => Err(internal_err(msg::IS_CHECK_NON_CLASS_TYPEDEF)),
    }
}

/// The concrete `TypeId`s a runtime tag must match for `x is against`.
///
/// Both halves are one lookup through the reading surface, of the two sets
/// sema stamps for exactly this question: the trait's implementer closure, or
/// the class's descendant set with the target itself put back.
fn accept_set(cg: &ProgramCodegen, against: TypeId) -> Vec<TypeId> {
    match cg.type_def(against) {
        Some(HirTypeDef::Trait { .. }) => read::class::trait_implementers(cg, against),
        _ => class_accept_set(cg, against),
    }
}

/// `{ target } ∪ descendants_of(target)`, in ascending `TypeId` order.
///
/// The sort places `target` among the descendants rather than ahead of them:
/// the boolean the emitted `(tag == c1) || …` chain computes is
/// order-independent, and its IR is not, so a stable order is what keeps a
/// build from differing from itself.
fn class_accept_set(cg: &ProgramCodegen, target: TypeId) -> Vec<TypeId> {
    let mut out = Vec::with_capacity(read::class::descendants(cg, target).len() + 1);
    out.push(target);
    out.extend_from_slice(read::class::descendants(cg, target));
    out.sort_unstable();
    out
}
