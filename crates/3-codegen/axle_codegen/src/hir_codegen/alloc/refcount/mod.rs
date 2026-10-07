//! `RefcountInc` / `RefcountDec` lowering — increment / decrement the
//! strong count of a `shared<T>` heap pointer.
//!
//! The strong count lives in the 16-byte header
//! ([`SHARED_HEADER_SIZE`](axle_common::limits::SHARED_HEADER_SIZE)) that
//! `axle_shared_alloc` places immediately **before** the user pointer:
//! `[ strong: AtomicU32 | weak: AtomicU32 | size: u64 ]`. The `strong`
//! field is at offset 0, so `user_ptr - SHARED_HEADER_SIZE` is the address
//! of the `i32` strong count. Every node stamps a
//! [`RefcountAtomicity`](axle_hir::RefcountAtomicity) — sema's
//! `hir_analyses::thread_locality` decides, this family only transcribes
//! (CONV-001):
//!
//! * [`RefcountAtomicity::Atomic`] — inline guarded `atomicrmw`, reproducing
//!   the runtime orderings (`axle_runtime/src/mem/shared/refcount.rs`): increment
//!   `atomicrmw add … monotonic` (Relaxed); decrement `atomicrmw sub … release`
//!   (Release), with a last-drop `fence(Acquire)` before the destructor.
//! * [`RefcountAtomicity::Plain`] — a class proven never to cross a `spawn`:
//!   plain `load` + `add`/`sub` + `store`, no last-drop fence (no other thread
//!   can observe or race the count).
//!
//! Both shapes keep the same null no-op / overflow-underflow-abort guards
//! and the same last-drop diamond, whose hot path is one compare:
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
//!     ; control resumes here
//! ```
//!
//! The `axle_refcount_*` runtime symbols remain the cold cross-FFI fallback;
//! the inline path is the only one codegen emits.
//!
//! # The three pieces
//!
//! [`count`] owns the slot and the four atomicity spellings; [`inc`] and
//! [`dec`] each own their guards. The split is along what a reader checks
//! separately: the orderings against the runtime, and the control flow against
//! the diamond above. The `pub(in crate::hir_codegen)` surface is re-exported
//! here, so every consumer still names `alloc::refcount::<entry>`.

pub(in crate::hir_codegen) use axle_hir::PointerNullability;

mod count;
mod dec;
mod inc;

pub(in crate::hir_codegen) use dec::{emit_dec_is_last, emit_refcount_dec_with_drop, refcount_dec};
pub(in crate::hir_codegen) use inc::{emit_refcount_inc_ptr, refcount_inc};
