//! `RefcountInc` / `RefcountDec` lowering: increment or decrement the strong
//! count of a `shared<T>` heap pointer.
//!
//! The count is the `i32` at offset 0 of the 16-byte header
//! ([`SHARED_HEADER_SIZE`](axle_common::limits::SHARED_HEADER_SIZE)) that
//! `axle_shared_alloc` places before the user pointer:
//! `[ strong | weak | size ]`. Each node stamps a
//! [`RefcountAtomicity`](axle_hir_core::verdict::RefcountAtomicity) from sema's
//! `hir_analyses::thread_locality`, which this family only transcribes:
//!
//! * `Atomic` — inline guarded `atomicrmw` with the runtime's orderings
//!   (`axle_runtime/src/mem/shared/refcount.rs`): increment `add monotonic`,
//!   decrement `sub release` with a last-drop `fence(Acquire)` before the
//!   destructor.
//! * `Plain` — a class proven never to cross a `spawn`: `load` + `add`/`sub` +
//!   `store`, no fence, since no other thread can race the count.
//!
//! Both keep the null no-op and overflow/underflow-abort guards and the same
//! last-drop diamond, whose hot path is one compare:
//!
//! ```text
//!     %prev = <atomicrmw sub … release | load+sub+store> ptr %strong, i32 1
//!     %at_most_last = icmp ule i32 %prev, 1
//!     br i1 %at_most_last, label %rc.drop, label %rc.end
//! rc.drop:
//!     abort when %prev == 0                ; underflow
//!     fence acquire                        ; Atomic only
//!     call void @T::__dtor(ptr %p)        ; if T has a dtor
//!     call void @axle_shared_free(ptr %p)
//!     br label %rc.end
//! rc.end:
//! ```
//!
//! The `axle_refcount_*` runtime symbols are the cold cross-FFI fallback; codegen
//! emits only the inline path. [`count`] owns the slot and its four atomicity
//! spellings, [`null_guard`] the region both updates run inside, [`inc`] and
//! [`dec`] their guards, split along what a reader checks separately: the
//! orderings against the runtime, the control flow against the diamond.

pub(crate) use axle_hir_core::verdict::PointerNullability;

mod count;
mod dec;
mod inc;
mod null_guard;

pub(crate) use dec::{
    emit_dec_is_last, emit_refcount_dec_with_drop, emit_unconstructed_block_release, refcount_dec,
};
pub(crate) use inc::{emit_refcount_inc_ptr, refcount_inc};
