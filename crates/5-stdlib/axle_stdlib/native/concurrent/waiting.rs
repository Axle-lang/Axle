//! The path every waiting native of `std/concurrent` takes to its primitive.
//!
//! A waiting call first tries to answer at once on a borrow of the registered
//! primitive, which costs no share; only a call that has to wait takes one
//! ([`share`] explains why a parked wait must hold a share rather than a
//! borrow). A lock or a latch taken without contention therefore touches no
//! reference count.
//!
//! An unknown handle is answered in the class the verb declares, since a
//! raise of an undeclared class reaches no `catch` and no poll after the call:
//! `InterruptedException` for the verbs declaring it. A verb declaring nothing
//! raises nothing, and the release paired with it — which declares
//! `IllegalStateException` — reports the handle instead.
//!
//! Entry: a handle registered as `Arc<T>`, or null. Exit: the call answered or
//! waited through on a share, or [`Reached::NullHandle`] with nothing raised.

use std::sync::Arc;

use axle_common::lang::exception_name;

use axle_runtime::marshal::AxleException;

use crate::native::{diagnostics, handles};

/// What a waiting native found behind its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reached {
    /// A live primitive, taken or waited through.
    Primitive,
    /// The null handle: no primitive to take or wait on.
    NullHandle,
}

/// Take the primitive behind `handle` at once when `try_take` can, on a borrow;
/// otherwise wait on a share of it with `wait`.
pub(super) fn take_or_wait<T: 'static>(
    handle: i64,
    try_take: impl FnOnce(&T) -> bool,
    wait: impl FnOnce(&T),
) -> Reached {
    match handles::with::<Arc<T>, bool>(handle, |primitive| try_take(Arc::as_ref(primitive))) {
        None => Reached::NullHandle,
        Some(true) => Reached::Primitive,
        Some(false) => match share::<T>(handle) {
            Some(primitive) => {
                wait(&primitive);
                Reached::Primitive
            }
            None => Reached::NullHandle,
        },
    }
}

/// A share of the primitive behind `handle`, raising nothing on the null one.
///
/// A parked call must hold no borrow of the handle: the owner's `__release` may
/// run while it waits. It then drops only the registration's share, and this
/// one keeps the primitive alive for the wait.
pub(super) fn share<T: 'static>(handle: i64) -> Option<Arc<T>> {
    handles::with::<Arc<T>, Arc<T>>(handle, Arc::clone)
}

/// Raise the null handle of a `class` whose waiting verb declares
/// `InterruptedException`.
pub(super) fn raise_null_handle_as_interrupted(class: &str) {
    AxleException::raise(
        exception_name::INTERRUPTED,
        &diagnostics::invalid_handle_for(class),
    );
}
