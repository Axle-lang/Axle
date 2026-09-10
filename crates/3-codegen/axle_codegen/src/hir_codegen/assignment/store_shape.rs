//! What a value must become to occupy the slot it is written to.
//!
//! Split from [`super::assign`] because it is a different question: that module
//! decides *where* a write lands, this one decides whether what is being
//! written is what the slot holds — and says so by name when it is not.
//!
//! Every shape here is older than the check that sees it. The verdict this
//! module returns is *which store emits it* — the checked one, which refuses a
//! value that is not the address's type, or the raw one, which does not. Only
//! the shape that no conversion expresses takes the second door, and it is
//! named. Anything unrecognised goes to the checked store and is refused there,
//! which is what keeps a new mismatch from being waved through in silence.

use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::ir::Addr;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Reconcile a value with the shape the slot it is written to actually holds.
///
/// Two shapes reach a store disagreeing with their slot, and both are older
/// than the check that now sees them (ledger §46). Neither is adapted blindly:
/// each is named. Anything else is routed to the **checked** store, whose
/// refusal is where an unrecognised mismatch surfaces.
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
        return Ok(StoreShape::Checked(v));
    }
    match (v, addr.holds()) {
        (BasicValueEnum::PointerValue(p), BasicTypeEnum::IntType(int_ty)) => {
            Ok(StoreShape::Checked(
                cg.ir()
                    .ptr_to_int(p, int_ty, labels::LL_HANDLE_PTR_AS_INT)?
                    .into(),
            ))
        }
        (BasicValueEnum::PointerValue(_), BasicTypeEnum::ArrayType(_)) => {
            Ok(StoreShape::PromotedArrayRebind(v))
        }
        // Handed to the checked store *unconverted*, so its refusal is what
        // reports the mismatch. A shape nobody has named is a shape nobody has
        // looked at, and the diagnostic belongs where the type is compared —
        // not in a silent adaptation here.
        _ => Ok(StoreShape::Checked(v)),
    }
}

/// Which store emits the write — the verdict [`reconcile_store_shape`] reaches.
///
/// Named for the door, not for the value's fitness: the two arms differ in
/// whether the type is compared before the write, and a variant claiming the
/// value "fits" would be a false claim on the fall-through, where it plainly
/// does not and the refusal is the point.
pub(super) enum StoreShape<'ctx> {
    /// Emit through the **checked** store. Either the value is what the slot
    /// holds, was converted into it — or it is neither, and `store_at`'s type
    /// comparison is what refuses it.
    Checked(BasicValueEnum<'ctx>),
    /// Emit through the **raw** store. The §46 shape: a pointer written into an
    /// inline-array slot, which no conversion expresses and whose bytes the
    /// program's behaviour rests on today. One `match` arm rather than a silent
    /// fall-through, so the exception is visible where it is taken.
    PromotedArrayRebind(BasicValueEnum<'ctx>),
}
