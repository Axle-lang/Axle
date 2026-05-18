//! `!align` metadata on loads / stores with statically-known alignment.
//!
//! Tells LLVM the pointer operand of a load / store is aligned to at
//! least the advertised number of bytes — without it LLVM falls back
//! to the type's ABI alignment which may be looser than what the
//! source type actually guarantees.
//!
//! Stamping is opportunistic: callers that already know the
//! alignment (typically because they just emitted an `alloca` or a
//! `GEP` over a struct with a known layout) pass it explicitly.
//! Sites without that knowledge stay unattributed — better silent
//! than wrong.

use inkwell::context::Context;
use inkwell::values::InstructionValue;

const KIND_ALIGN: &str = "align";

/// Stamp `!align !{ i64 N }` on the load / store instruction.
/// `alignment_bytes` MUST be a power of two; passing 0 or a
/// non-power-of-two is a programming error and the helper drops
/// the request silently.
///
/// Reserved API: no caller has the static alignment knowledge yet,
/// but the helper is ready for the first emission site to land
/// without a round-trip through review.
#[allow(dead_code)]
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
    alignment_bytes: u32,
) {
    if alignment_bytes == 0 || !alignment_bytes.is_power_of_two() {
        return;
    }
    let i64_ty = context.i64_type();
    let node = context.metadata_node(&[i64_ty.const_int(alignment_bytes as u64, false).into()]);
    let kind = context.get_kind_id(KIND_ALIGN);
    inst.set_metadata(node, kind).ok();
}
