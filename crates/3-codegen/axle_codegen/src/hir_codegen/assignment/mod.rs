//! Assignment family: `=`, compound (`+=`, …), inc/dec, AddrOf, Deref.
//!
//! Every `HirLValue` variant produces an LLVM pointer. `Field` emits a
//! struct-GEP against the user-type layout; `Index` emits an array-or-pointer
//! GEP matching the rvalue path in `mem::index`.
//!
//! One question per sub-module:
//!
//! | Module | Answers |
//! |---|---|
//! | `lvalue.rs` | *where* — the `HirLValue` → typed `Addr` resolver |
//! | `store_shape.rs` | *what it must become* to occupy that slot |
//! | `assign.rs` | `=` and compound assignment, plus the arith dispatch |
//! | `inc_dec.rs` | the increment / decrement single-step special case |
//! | `after_store.rs` | what the write then owes the caches and the metadata |
//!
//! `addr_of` and `deref` stay in `mod.rs`: two sibling memory ops too small
//! to carry a file each.

mod after_store;
mod assign;
mod inc_dec;
mod lvalue;
mod store_shape;

pub(super) use assign::{assign, compound};
pub(super) use inc_dec::inc_dec;
pub(super) use lvalue::FieldRef;

use axle_hir::{HirExpr, HirExprKind, HirType};

use axle_codegen_llvm_kernel::ir::Value;

use super::mem::IndexAccess;
use super::{allocation, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::labels;

/// Writes to a field whose child sema folded **into** its parent
/// (`inline_fields`): constructs the child in the sub-object's storage instead
/// of allocating one and storing a pointer to it.
///
/// The field is a `%T.Child` in the parent, so there is no pointer to store, and
/// the gate that chose this field guarantees the assigned value is a fresh
/// `new Child(…)`, and `field_inline` has cleared the finalizer an arena child
/// would have registered, the parent's own teardown covering the sub-object. Running the allocation pipeline's initialisation half over
/// the GEP makes the sub-object indistinguishable from the separate object it
/// replaces.
///
/// Unpacking the allocation variant is why this lives in `mod.rs` (a declared
/// variant unpacker, not a shape decision). Any other shape means the
/// `field_inline` promise broke upstream and is an internal error, not a
/// different lowering. `SharedAlloc` lands in that arm on purpose: a `Shared<T>`
/// field is refcounted and never inlinable.
pub(super) fn assign_into_inlined_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    field: FieldRef,
    value: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let origin = field.origin;
    let dest_addr = lvalue::field_place_ptr(cg, receiver, field)?;
    let site = match &value.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => allocation::AllocSite::new(a),
        HirExprKind::ArenaAlloc(a) => allocation::AllocSite::arena(a),
        _ => return Err(internal_err(msg::inlined_field_write_is_not_fresh(origin))),
    };
    allocation::construct_in_place(cg, dest_addr.ptr(), site)?;
    after_store::invalidate_after_in_place_construct(cg);
    // The sub-object's address is its value, as for a read of the field, so
    // `let w = (p.a = new Wrap(1))` and a later `p.a` name one location.
    Ok(dest_addr.ptr().into())
}

/// Lowers `&operand` to the address of the operand's storage; a by-value
/// operand with no storage gets a fresh entry-block temporary.
pub(super) fn addr_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    // Whoever holds the pointer can write through it, invalidating cached
    // loads; the whole cache goes rather than guessing which local was taken.
    cg.clear_local_load_cache();
    // A place operand uses the write path's resolvers, so `&p` and a store to
    // `p` name one location; only a by-value operand gets a temporary.
    // `as_alloca` refuses a `Direct` slot instead of silently materialising one.
    match &operand.kind {
        HirExprKind::Local(id) => cg
            .resolve_local(*id, ctx_hint::ADDR_OF)?
            .as_alloca()
            .map(|a| a.ptr().into()),
        HirExprKind::Param(id) => cg
            .resolve_param(*id, ctx_hint::ADDR_OF)?
            .as_alloca()
            .map(|a| a.ptr().into()),
        // `&arr[i]` / `&obj.f` project into existing storage; every GEP fact is
        // read off the node sema stamped.
        HirExprKind::Index(i) => lvalue::index_place_ptr(
            cg,
            IndexAccess {
                receiver: &i.receiver,
                idx: &i.idx,
                idx_signedness: i.idx_signedness,
                check: i.check.value,
                len_source: i.len_source,
            },
        )
        .map(|p| p.ptr().into()),
        HirExprKind::Field(f) => {
            let field = FieldRef {
                index: f.index,
                origin: f.origin,
            };
            lvalue::field_place_ptr(cg, &f.receiver, field).map(|p| p.ptr().into())
        }
        // `&*p` is `p`: the operand already *is* the address, so
        // re-loading through it would hand back the pointee.
        HirExprKind::Deref(inner) => {
            let v = cg.lower_expr(inner)?;
            if v.as_pointer().is_none() {
                return Err(internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER));
            }
            Ok(v)
        }
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {
            // A by-value operand (`&42`, `&(a + b)`, a call result) owns no storage:
            // evaluate into a fresh entry alloca and hand back its address.
            let v = cg.lower_expr(operand)?;
            let ty = cg.mcg.type_mapper.map(&operand.ty)?;
            let tmp = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?;
            Ok(tmp.ptr().into())
        }
    }
}

/// Lowers the rvalue `*operand` as a byte-aligned load through the pointer.
pub(super) fn deref<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &HirExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    // Sema's `pointer_ops::dereference` gate guarantees a pointer operand.
    let ptr = cg
        .lower_expr(operand)?
        .as_pointer()
        .ok_or_else(|| internal_err(msg::DEREF_LVALUE_OPERAND_NOT_POINTER))?;
    let ty = cg.mcg.type_mapper.map(result_ty)?;
    // `p` is program-computed, so nothing proves natural alignment for the
    // pointee, nor an alias tag (`tbaa::AliasTag`).
    cg.ir()
        .load_unaligned(ty, ptr, labels::LL_DEREF)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests;
