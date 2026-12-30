//! The function that releases an owned `T[]` no statement of a body reaches: a
//! coroutine frame slot, or a result nobody consumes.
//!
//! The teardown descriptor ([`super::drop_table`]) and the release pair of a
//! result ([`super::result_release`]) each name a release, and the runtime has a
//! primitive for a string, a `Shared<T>` and a single object — not for an array,
//! whose elements may each own something and whose buffer carries a header and an
//! allocator tier. So the array's release is emitted here, as an internal
//! `void (ptr slot_value)` function, and the destructor word points at it
//! (`SLOT_DROP_ARRAY`). The runtime calls it on a non-null slot and nothing more.
//!
//! The body is the one a scope-exit release of the same statement lowers to,
//! transcribed from what sema recorded ([`ArrayRelease`]): `FreeArray` becomes the
//! element walk and the tier-correct free, `DropArray` the buffer free alone. Both
//! open with a null guard, so a slot the body already released and nulled is a
//! no-op even if the caller forgot to test.
//!
//! A function is a function of its release alone, so two slots released the same
//! way share one.
//!
//! Emitted under a fresh state, like every function synthesised in the middle of
//! another's lowering: the launching frame's arena cursor and entry block belong
//! to it, not to this function.

use axle_common::abi::symbol;
use axle_hir_core::verdict::ArrayRelease;

use axle_codegen_llvm_kernel::calls::{self, FnParams};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Function;
use axle_codegen_llvm_kernel::regions::{SynthFn, SynthFnPlan};

use crate::alloc::array_free::lower_free_array_ptr;
use crate::alloc::free::{lower_drop_array_ptr, ArrayHeader};
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// The function releasing an array the way `release` says.
pub(super) fn function_for<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    release: &ArrayRelease,
) -> Result<Function<'ctx>, CodegenError> {
    cg.shared_function(
        |module| &mut module.array_drops,
        release.clone(),
        |cg| emit(cg, release),
    )
}

/// [`function_for`]'s body: `void release(ptr slot_value)`.
fn emit<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    release: &ArrayRelease,
) -> Result<Function<'ctx>, CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::array_drop_thunk_name(cg.mcg.thunk_counter);
    let ptr_ty = cg.pointer_type();
    let signature = FnParams::new().and(ptr_ty).fn_type_void(cg.types());
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: &name,
            signature,
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let array = downcast::expect_ptr(
        calls::nth_param(synth.function(), 0)?,
        msg::THE_ARRAY_RELEASE_TAKES_THE_SLOT_S_POINTER,
    )?;
    match release {
        ArrayRelease::Walked {
            array: array_ty,
            element_cleanup,
        } => lower_free_array_ptr(cg, array, array_ty, element_cleanup)?,
        ArrayRelease::Buffer {
            has_header,
            free_size,
        } => lower_drop_array_ptr(cg, array, ArrayHeader::from_stamp(*has_header), *free_size)?,
    }
    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}
