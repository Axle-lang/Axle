//! Runtime type information for `x is T`.
//!
//! Each class struct ends with a hidden `__type_id : i32` slot
//! (appended by `decl_types::declare_all`). Allocation sites stamp
//! the slot with the class's **runtime tag** immediately after the
//! constructor returns (`allocation::stamp_type_id` for direct
//! `new`; the spawn ctor thunk does the same when run on a worker).
//! `rtti_tag::rtti_tag_value` mints that number for the stamp and for
//! this check alike, so the two cannot spell one class differently —
//! and it is derived from the class's name rather than its `TypeId`,
//! because the object may have been built by another compilation.
//!
//! The check is fully unrolled at codegen time: it loads the
//! receiver's tag and emits an `(tag == c1) || (tag == c2) || …` chain
//! over an **accept set** of concrete classes. No runtime helper, no
//! global table — LLVM folds the chain into a switch / icmp+or sequence
//! under `-O1+`. Two target families share one lowering:
//!
//! * **`x is Class`** — the accept set is `{ C ∪ descendants_of(C) }`,
//!   walked from the codegen `class_bases` index. An empty descendant
//!   set collapses to a single comparison, mirroring the static
//!   `User as User` cast classifier.
//! * **`x is Trait`** — the accept set is the trait's concrete
//!   implementer closure, read off `program.trait_impl_closure(trait)`
//!   (stamped by sema's `hir_analyses::trait_impl_closure`; codegen does
//!   not re-derive it — CONV-001). A value typed as one trait or a base
//!   class is thereby queried at runtime for a *different* trait
//!   capability (`if (m is Flies)`). An empty closure (no implementer)
//!   folds to a constant `false`.
//!
//! The receiver's tag lives at offset 0 for a trait-typed (or otherwise
//! polymorphic) receiver — every trait implementer is a header class
//! (E0609 forbids a throwable implementer), so the tag is the leading
//! i32 readable off the bare object pointer. A class-typed receiver
//! routes through `tag_slot_ptr`, which also places a throwable class's
//! trailing tag correctly.

use axle_codegen_kernel::{expect_int, Addr, Cond};
use axle_hir::{HirExpr, HirTypeDef, TypeId};
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::IntPredicate;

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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let recv_class = expr
        .ty
        .peel_class_id()
        .ok_or_else(|| internal_err(msg::is_check_receiver_not_class(&expr.ty)))?;
    let recv_val = cg.lower_expr(expr)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    let tag_ptr = tag_pointer(cg, recv_class, recv_ptr)?;
    let i32_ty = cg.context.i32_type();
    let tag_loaded = cg.ir().load_at(tag_ptr, labels::LL_RTTI_TAG_LOAD)?;
    // No `!range` on the load. A normal class's tag is derived from its name
    // (`rtti_tag`), so it is a value spread over the whole `i32`, not an index
    // below the program's type count — and a `!range` that claimed otherwise
    // would license LLVM to fold away comparisons that are the whole check.
    invariant_md::attach_to_load_value(cg.context, tag_loaded)?;
    let tag = expect_int(tag_loaded, "RTTI receiver __type_id loads as an i32")?;

    let accept = accept_set(cg, against);
    let mut result: Option<Cond<'ctx>> = None;
    for id in accept {
        // The same value the allocation stamped — `rtti_tag` owns it, so a
        // reader cannot spell the receiver's identity differently from the
        // writer.
        let case = cg
            .ir()
            .const_int_of(i32_ty, u64::from(cg.rtti_tag_value(id)?), false);
        let cmp = cg
            .ir()
            .int_compare(IntPredicate::EQ, tag, case, labels::LL_RTTI_IS_CHECK)?;
        result = Some(match result {
            None => cmp,
            Some(prev) => cg.ir().cond_or(prev, cmp, labels::LL_RTTI_IS_CHECK)?,
        });
    }
    let bool_result = result.unwrap_or_else(|| cg.const_bool(false)).as_int();
    Ok(bool_result.into())
}

/// GEP to the receiver's `__type_id` slot. A class receiver routes
/// through `tag_slot_ptr` (index 0 for a header class — correct even
/// when `recv_class` is a base of the concrete runtime class — the
/// trailing slot for a throwable class); a trait-typed receiver reads
/// the tag as the leading i32 off the bare object pointer.
fn tag_pointer<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    recv_class: TypeId,
    recv_ptr: PointerValue<'ctx>,
) -> Result<Addr<'ctx>, CodegenError> {
    match cg.type_def(recv_class) {
        Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => {
            let receiver_st = cg.resolve_struct_type(recv_class)?;
            cg.tag_slot_ptr(receiver_st, recv_ptr, recv_class)
        }
        // The trait arm reaches no field, so the claim that an i32 lands at
        // the object's own address is the caller's — stated here, where the
        // doc above argues it, rather than left to the load's first argument.
        Some(HirTypeDef::Trait { .. }) => Ok(Addr::assume(recv_ptr, cg.context.i32_type().into())),
        _ => Err(internal_err(msg::IS_CHECK_NON_CLASS_TYPEDEF)),
    }
}

/// The concrete `TypeId`s a runtime tag must match for `x is against`:
/// the trait's implementer closure when `against` is a trait
/// (`program.trait_impl_closure`, sema-stamped), else the class
/// descendant set walked from `class_bases`.
fn accept_set(cg: &ProgramCodegen, against: TypeId) -> Vec<TypeId> {
    match cg.type_def(against) {
        Some(HirTypeDef::Trait { .. }) => read::class::trait_implementers(cg, against),
        _ => collect_descendants(cg, against),
    }
}

/// Static descendant set: every class whose `base` chain reaches
/// `target` (inclusive of `target` itself). Walked from
/// `read::class::base`. Linear in the total number of classes
/// times the average inheritance depth — fine at codegen time.
fn collect_descendants(cg: &ProgramCodegen, target: TypeId) -> Vec<TypeId> {
    let mut out = vec![target];
    for id in read::class::all_classes(cg) {
        if id == target {
            continue;
        }
        if reaches(cg, id, target) {
            out.push(id);
        }
    }
    // `all_classes` sorts what it collects, because the `class_bases` map it
    // reads is a `HashMap` whose key order varies run-to-run, and an emitted
    // `(tag == c1) || …` chain inheriting that order would make the build
    // differ from itself. So this sort has one job left: place `target` —
    // pushed first whatever its id — among the descendants collected after
    // it. The boolean the chain computes is order-independent (`||` is
    // commutative); the IR is not.
    out.sort_unstable();
    out
}

fn reaches(cg: &ProgramCodegen, start: TypeId, target: TypeId) -> bool {
    let mut cur = start;
    let mut depth = 0;
    while depth < axle_common::limits::MAX_INHERITANCE_DEPTH {
        depth += 1;
        match read::class::base(cg, cur) {
            Some(base) if base == target => return true,
            Some(base) => cur = base,
            None => return false,
        }
    }
    false
}
