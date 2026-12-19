//! Which libc call a `new T[n]` buffer takes once its fill contract is known.
//!
//! Entry: the tier [`super::strategy::decide_new_array`] picked from the size and
//! the confinement. Exit: that tier, with the plain libc one narrowed to its
//! zeroing flavour when the buffer must start zeroed.

use axle_common::DataInit;
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::HirNewArray;

/// A zeroed buffer on the libc tier is one `calloc`, where `malloc` plus a
/// `memset` is two calls: one allocation call to emit and to count, and a large
/// block comes from fresh pages that need no writing. A buffer that a `realloc`
/// grows is the exception: it never reaches the allocator, and its tail is
/// cleared where it is grown.
pub(super) fn zeroed_libc_buffer_takes_calloc(
    strategy: HirAllocStrategy,
    m: &HirNewArray,
) -> HirAllocStrategy {
    match strategy {
        HirAllocStrategy::LibcUnzeroed
            if m.data_init == DataInit::Zeroed && m.supersedes.is_none() =>
        {
            HirAllocStrategy::LibcZeroed
        }
        other => other,
    }
}
