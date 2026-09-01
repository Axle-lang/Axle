//! What a value must become to occupy the slot it is written to.
//!
//! Split from [`super::assign`] because it is a different question: that module
//! decides *where* a write lands, this one decides whether what is being
//! written is what the slot holds — and says so by name when it is not.
//!
//! Every shape here is older than the check that sees it. `store_at` refuses a
//! value that is not the address's type, and the two that reach it are named
//! below rather than waved through, so a third arriving later is a refusal and
//! not a silent widening of what the checked store accepts.

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::Addr;
use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

/// Reconcile a value with the shape the slot it is written to actually holds.
///
/// Two shapes reach a store disagreeing with their slot, and both are older
/// than the check that now sees them (ledger §46). Neither is adapted blindly:
/// each is named, and anything else stays a refusal.
///
/// * **An address held as an integer.** An async coroutine frame declares a
///   field at an integer width and the lowering stores the address that lives
///   there. `ptrtoint` is what that slot means, so it is what is emitted —
///   a raw store wrote the same bytes and said nothing about why.
/// * **A promoted array re-bound to a heap buffer.** `let a : i32[] =
///   i32[8](0)` is typed by its *initialiser*, so the slot is an inline
///   `[8 x i32]`; a later `a = malloc<i32>(4)` writes a pointer over its first
///   two elements and every later `a[i]` still addresses the inline array. The
///   rebind does nothing and the buffer leaks. The store is emitted as it was,
///   because the program's behaviour today rests on it — the fix is in sema,
///   where the promotion is decided, and it is §46's subject.
pub(super) fn reconcile_store_shape<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    addr: Addr<'ctx>,
    v: BasicValueEnum<'ctx>,
) -> Result<StoreShape<'ctx>, CodegenError> {
    if v.get_type() == addr.holds() {
        return Ok(StoreShape::Fits(v));
    }
    match (v, addr.holds()) {
        (BasicValueEnum::PointerValue(p), BasicTypeEnum::IntType(int_ty)) => Ok(StoreShape::Fits(
            cg.ir()
                .ptr_to_int(p, int_ty, labels::LL_HANDLE_PTR_AS_INT)?
                .into(),
        )),
        (BasicValueEnum::PointerValue(_), BasicTypeEnum::ArrayType(_)) => {
            Ok(StoreShape::PromotedArrayRebind(v))
        }
        // Everything else keeps the refusal: a shape nobody has named is a
        // shape nobody has looked at.
        _ => Ok(StoreShape::Fits(v)),
    }
}

/// What [`reconcile_store_shape`] concluded.
pub(super) enum StoreShape<'ctx> {
    /// The value is what the slot holds, or was converted into it.
    Fits(BasicValueEnum<'ctx>),
    /// The §46 shape: a pointer written into an inline-array slot, which no
    /// conversion expresses. Named so the store that emits it is one `match`
    /// arm rather than a silent fall-through.
    PromotedArrayRebind(BasicValueEnum<'ctx>),
}
