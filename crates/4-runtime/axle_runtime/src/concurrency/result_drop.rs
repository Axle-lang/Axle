//! How a value sema stamped a drop kind for is released on a teardown path no
//! in-body release reaches.
//!
//! Entry: the `axle_common::abi` discriminant (and the class destructor codegen
//! resolved beside it) a coroutine, a spawned task, a join element or an inbox
//! loan carries. Exit: [`ResultDrop`], decoded once, whose `release` frees the
//! value exactly once. It sits above the coroutine engine, the task side and the
//! carrier inbox so each can release a result without naming the others.

use core::ffi;

use axle_common::abi;

use crate::task::tcb::ResultRelease;
use crate::{marshal, module_release, refcount};

/// How to release a *value* sema stamped a kind for, on a teardown path no
/// in-body release reaches: a resolved `Future<T>` result `axle_coro_cancel`
/// discards unawaited, an owned coroutine frame field still live at teardown,
/// or a join's collected element result it will never hand on. The kind is
/// sema's (`axle_hir_core::verdict::SlotDropKind`, read by codegen and passed as its
/// `axle_common::abi` discriminant); the runtime never re-derives it.
///
/// A join frame's collector box is not a value of any `T` and has its own
/// variant in `SlotDrop` (in `coro::types`), so a result or element kind can never be decoded
/// as one.
///
/// The `Shared`/`Owned` variants carry the class destructor codegen resolved
/// (`None` when the class has none).
#[derive(Clone, Copy)]
pub enum ResultDrop {
    /// A plain value (a scalar `i64`), or a shape this classification does
    /// not cover — an array or another composite `Future<T>` result: nothing
    /// to release. Leak-safe, never a double-free.
    None,
    /// `result` is an owned `AxleString` pointer (`Future<string>`).
    String,
    /// `result` is a `Shared<T>` strong pointer (`Future<Shared<T>>`).
    Shared(Option<extern "C" fn(*mut u8)>),
    /// `result` is a single owned heap object pointer (`Future<T>` for a
    /// plain class `T`).
    Owned(Option<extern "C" fn(*mut u8)>),
    /// The value is a word a native minted, such as the handle of a socket, and
    /// the native names the function that takes it back. A null word is the
    /// answer of a native that raised, and the function is not called on it.
    Native(fn(i64)),
}

impl ResultDrop {
    /// The value release a discriminant names, with the class destructor codegen
    /// resolved beside it.
    ///
    /// Read wherever a kind describes a value: a coroutine's result, a join's
    /// element, and — through [`SlotDrop::from_abi`] — a frame slot.
    ///
    /// The array and collector kinds describe a frame slot, never a value, so a
    /// value decodes them as [`Self::None`]. A discriminant outside the ABI also
    /// releases nothing: a runtime paired with a newer codegen leaks, where
    /// dispatching on a number it cannot interpret could free a value that is
    /// not owned. Codegen writes only the `axle_common::abi` discriminants, so
    /// no valid program reaches that arm.
    pub(crate) fn from_abi(kind: i64, dtor: Option<extern "C" fn(*mut u8)>) -> Self {
        match kind {
            abi::SLOT_DROP_STRING => Self::String,
            abi::SLOT_DROP_SHARED => Self::Shared(dtor),
            abi::SLOT_DROP_OWNED => Self::Owned(dtor),
            abi::SLOT_DROP_NONE | abi::SLOT_DROP_JOIN_STATE | abi::SLOT_DROP_ARRAY => Self::None,
            _unrecognised => Self::None,
        }
    }

    /// The release a spawned task's block carries — the same ABI pair, decoded
    /// by the same rule as a coroutine's result.
    pub(crate) fn of_task(release: ResultRelease) -> Self {
        Self::from_abi(release.kind, release.dtor)
    }

    /// Release `result` (the raw `i64` the resume function returned)
    /// exactly once, dispatching on the classification codegen stamped at
    /// creation. Every branch is null-safe, so a result still holding its
    /// zero-init sentinel (the machine threw before its `return`) is a no-op.
    ///
    /// # Safety
    /// `result` must be the exact value a completed resume function
    /// returned for this entry, and this must be the *only* call that will
    /// ever observe it: the caller removes the `Done` entry from the task
    /// table under the borrow before calling this, so a second `await` or
    /// a second `cancel` can never race it (each consumption verb takes the
    /// entry at most once — see `TaskTable::remove`).
    pub(crate) unsafe fn release(self, result: i64) {
        match self {
            ResultDrop::None => {}
            ResultDrop::String => {
                // SAFETY: `result` is the owned `AxleString` pointer a
                // `Future<string>` resume fn returned; the release is
                // null-safe and header-aware.
                unsafe { marshal::axle_string_free(result as *const ffi::c_char) };
            }
            ResultDrop::Shared(dtor) => {
                let ptr = result as *mut u8;
                // `axle_refcount_decrement` null-checks internally and
                // returns `1` only on the strong count's last drop.
                if refcount::axle_refcount_decrement(ptr) == 1 {
                    // `dtor` is the class's `__dtor(self)` codegen resolved at
                    // create time — a safe `extern "C" fn(*mut u8)`, needing no
                    // `unsafe`; `ptr` is non-null here, owning a live payload.
                    if let Some(dtor) = dtor {
                        dtor(ptr);
                    }
                    refcount::axle_shared_free(ptr);
                }
            }
            ResultDrop::Owned(dtor) => {
                let ptr = result as *mut u8;
                if !ptr.is_null() {
                    // Same contract as the `Shared` arm: `dtor` is the
                    // resolved class destructor, a safe fn-pointer call.
                    if let Some(dtor) = dtor {
                        dtor(ptr);
                    }
                    // SAFETY: `ptr` is the raw `malloc` allocation a
                    // `HeapOwned<T>`-returning resume fn produced (no
                    // `[capacity|length]` header, unlike an array), freed
                    // exactly once under the same contract as this whole
                    // method (see the `# Safety` section above).
                    unsafe { module_release::release_module_block(ptr as *mut libc::c_void) };
                }
            }
            ResultDrop::Native(release) => {
                if result != 0 {
                    release(result);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A native's word goes back to the function it named, and the null of one that
    /// raised goes nowhere.
    #[test]
    fn test_release_of_a_native_word_calls_its_function_unless_null() {
        thread_local! {
            static TAKEN_BACK: Cell<(i64, u32)> = const { Cell::new((0, 0)) };
        }
        const HANDLE: i64 = 0x40;

        let release = ResultDrop::Native(|word| {
            TAKEN_BACK.set((word, TAKEN_BACK.get().1 + 1));
        });
        // SAFETY: the recording release reads nothing behind the word.
        unsafe {
            release.release(HANDLE);
            release.release(0);
        }
        assert_eq!(TAKEN_BACK.get(), (HANDLE, 1));
    }
}
