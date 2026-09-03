//! Direct-pointer handles for opaque stdlib class instances.
//!
//! A handle is the **raw pointer** to a heap-`Box`ed Rust value,
//! widened to `i64` for the FFI ABI. There is no registry, no
//! lock, no hash lookup, no `Arc`, no `downcast`: `with` casts the
//! handle straight back to `*const T` and dereferences it. `0` is
//! the null / invalid sentinel so zero-initialised memory never
//! points at a real resource.
//!
//! The handle IS the object's address, so a collection / IO / socket
//! operation resolves its object with a single pointer cast — no
//! global read-lock, hash lookup, `Arc` clone, `downcast`, or `Arc`
//! drop just to *find* the object.
//!
//! ## Safety model
//!
//! - **Type safety** — the Axle type system guarantees a `HashMap`
//!   handle is only ever passed to `HashMap` methods: codegen
//!   emits the typed FFI symbol (`__axle_stdlib_..._HashMap_..._put`)
//!   from the receiver's *static* type. A wrong-`T` handle is only
//!   reachable through a compiler bug, never user code — the same
//!   trust level codegen already places in every other lowering.
//! - **Lifetime** — `release::<T>` reconstructs and drops the
//!   `Box<T>`, so it must run exactly once. It is therefore unreachable
//!   from Axle source: a handle class exposes it as `__release`, and
//!   `axle_sema`'s `drop_insertion` stamps one call at the sole owner's
//!   scope exit. A class's `close()` releases the *resource* and never the
//!   registration — the split is what makes the idempotence the `Closeable`
//!   contract promises true rather than merely stated.
//! - **Null** — every accessor null-checks the handle first, so a
//!   default-constructed (`handle = 0`) instance fails cleanly
//!   instead of dereferencing null.

use crate::native::diagnostics;
use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};

/// Heap-`Box` `value` and return its address as an `i64` handle.
/// Never returns `0` for a real allocation.
///
/// `T: Send + Sync` because a handle can be carried across the
/// `spawn` boundary into another OS thread; the boxed value (most
/// stdlib classes wrap their state in a `Mutex<_>`) must stay
/// sound there.
pub fn register<T: Send + Sync + 'static>(value: T) -> i64 {
    Box::into_raw(Box::new(value)) as i64
}

/// Register `value` wrapped in a `Mutex`, returning its `i64` handle —
/// the conventional shape for a stdlib class whose methods mutate shared
/// state. Collapses the repeated `register(Mutex::new(state))`.
///
/// The stored type is `Mutex<T>`, NOT `T`: the handle must be read back
/// through [`with_locked`] / [`with_mut`] (which take the lock). Reading
/// it with `with::<T, _>` / `with_or_default::<T, _>` would reinterpret
/// the `Mutex<T>` header as a `T` — immediate UB. Pair `register_locked`
/// only with the locking accessors.
pub fn register_locked<T: Send + 'static>(value: T) -> i64 {
    register(parking_lot::Mutex::new(value))
}

/// Run `f` with a shared reference to the `T` behind `handle`.
/// Returns `None` only for the null handle.
///
/// # Safety contract
///
/// `handle` must be a live pointer produced by `register::<T>`
/// with the *same* `T`, not yet `release`d. Established for every
/// user-reachable call site by codegen emitting the
/// receiver-typed FFI symbol.
pub fn with<T: 'static, R>(handle: i64, f: impl FnOnce(&T) -> R) -> Option<R> {
    if handle == 0 {
        return None;
    }
    // SAFETY: see the function contract — `handle` is a live
    // `Box<T>` address for the matching `T`.
    let value: &T = unsafe { &*(handle as *const T) };
    Some(f(value))
}

/// Run `f` on the stored value. Returns `default` when the handle
/// is null (no exception raised — caller has chosen the silent
/// fallback path, e.g. `size()` returning 0 on a null handle).
pub fn with_or_default<T, R>(handle: i64, default: R, f: impl FnOnce(&T) -> R) -> R
where
    T: 'static,
{
    with::<T, R>(handle, f).unwrap_or(default)
}

/// Exception specification for invalid-handle paths in
/// [`with_or_raise`] / [`with_some_or_raise`].
///
/// Construct via the named factories — `HandleRaise::io("File")`,
/// `HandleRaise::no_such_element("HashMap")`, … — so call sites
/// never pass two raw strings positionally and can't swap the
/// exception kind with the class name.
#[derive(Clone, Copy)]
pub struct HandleRaise<'a> {
    /// One of `exception_class_name::*` — the exception kind raised
    /// on invalid-handle paths (or `Err` for `with_or_raise`).
    exception_class: &'a str,
    /// User-facing class name used to build the
    /// `"invalid <class> handle"` diagnostic.
    class: &'a str,
}

impl<'a> HandleRaise<'a> {
    /// Raise `IOException` on invalid handle. Default for I/O,
    /// network, concurrency primitives.
    pub fn io(class: &'a str) -> Self {
        Self {
            exception_class: exception_class_name::IO_EXCEPTION,
            class,
        }
    }

    /// Raise `IllegalArgumentException` on invalid handle. Used by
    /// methods whose contract documents the handle as a parameter
    /// the caller is responsible for vetting.
    pub fn illegal_argument(class: &'a str) -> Self {
        Self {
            exception_class: exception_class_name::ILLEGAL_ARGUMENT,
            class,
        }
    }

    /// Raise `NoSuchElementException` on invalid handle. Used by
    /// container-like FFI (`get`, `remove`, …) where the invalid
    /// handle and the missing-element paths share semantics.
    pub fn no_such_element(class: &'a str) -> Self {
        Self {
            exception_class: exception_class_name::NO_SUCH_ELEMENT,
            class,
        }
    }

    /// Raise `ParseException` on invalid handle. Used by parsers
    /// that hold a parser-state handle.
    pub fn parse(class: &'a str) -> Self {
        Self {
            exception_class: exception_class_name::PARSE_EXCEPTION,
            class,
        }
    }

    /// Raise `IndexOutOfBoundsException` on invalid handle.
    pub fn index_out_of_bounds(class: &'a str) -> Self {
        Self {
            exception_class: exception_class_name::INDEX_OUT_OF_BOUNDS,
            class,
        }
    }

    /// Escape hatch for an exception class not covered by the
    /// named factories above. Prefer adding a new factory when
    /// the same `exception_class` shows up at multiple call sites.
    pub fn with_exception(exception_class: &'a str, class: &'a str) -> Self {
        Self {
            exception_class,
            class,
        }
    }
}

/// Run `f` on the stored value. When the handle is null OR `f`
/// returns `Err`, raise an exception of class
/// `raise.exception_class` (one of
/// `axle_common::lang::exception_name::*`) with a
/// descriptive message, then return `default`. The default is
/// discarded by codegen's post-call exception check, but the
/// signature requires a value of `R` so the FFI return type stays
/// well-formed.
pub fn with_or_raise<T, R, E>(
    handle: i64,
    raise: HandleRaise<'_>,
    default: R,
    f: impl FnOnce(&T) -> Result<R, E>,
) -> R
where
    T: 'static,
    E: std::fmt::Display,
{
    match with::<T, Result<R, E>>(handle, f) {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            AxleException::raise(raise.exception_class, &e.to_string());
            default
        }
        None => {
            AxleException::raise(
                raise.exception_class,
                &diagnostics::invalid_handle_for(raise.class),
            );
            default
        }
    }
}

/// Like [`with_or_raise`] but the closure returns `Option<R>`
/// instead of `Result`. A `None` raises `NoSuchElementException`
/// with `not_found_msg()` as the diagnostic; a null handle raises
/// `raise.exception_class` with the invalid-handle message.
///
/// `not_found_msg` is a closure so the message string is built only
/// on the `None` path — the happy path never pays for the `format!`.
pub fn with_some_or_raise<T, R>(
    handle: i64,
    raise: HandleRaise<'_>,
    not_found_msg: impl FnOnce() -> String,
    default: R,
    f: impl FnOnce(&T) -> Option<R>,
) -> R
where
    T: 'static,
{
    match with::<T, Option<R>>(handle, f) {
        Some(Some(v)) => v,
        Some(None) => {
            AxleException::raise(exception_class_name::NO_SUCH_ELEMENT, &not_found_msg());
            default
        }
        None => {
            AxleException::raise(
                raise.exception_class,
                &diagnostics::invalid_handle_for(raise.class),
            );
            default
        }
    }
}

/// Run `f` with a `&mut T` to the value behind `handle`, which was
/// registered as `Mutex<T>`. Returns `None` only for the null
/// handle.
///
/// **Lock elision.** While the process is single-threaded
/// (`axle_runtime::thread::threads_spawned()` is `false`) this
/// skips the `Mutex` entirely — `Mutex::get_mut` hands out the
/// `&mut` with zero atomics. The instant any thread is spawned the
/// flag flips (with `Release`, before the thread starts) and every
/// access — in every thread — takes the real `lock()` path. So the
/// unsynchronised path is only ever reached when no second thread
/// can exist to race with.
///
/// # Safety contract
///
/// Same as [`with`] — `handle` is a live `Mutex<T>` address for the
/// matching `T`. The single-threaded `&mut` is sound because Axle
/// source cannot form two overlapping `&mut` to one handle:
/// call arguments are fully evaluated before the call, and the
/// `&mut` never escapes `f`.
pub fn with_mut<T: 'static, R>(handle: i64, f: impl FnOnce(&mut T) -> R) -> Option<R> {
    if handle == 0 {
        return None;
    }
    if axle_runtime::thread::threads_spawned() {
        // SAFETY: live `Mutex<T>` address; shared `&` + real lock.
        let m = unsafe { &*(handle as *const parking_lot::Mutex<T>) };
        Some(f(&mut m.lock()))
    } else {
        // SAFETY: process is single-threaded — no other thread
        // holds this `Mutex`, and (see contract) no overlapping
        // `&mut` can exist. `get_mut` skips all synchronisation.
        let m = unsafe { &mut *(handle as *mut parking_lot::Mutex<T>) };
        Some(f(m.get_mut()))
    }
}

/// Run `f` on the inner value of a `Mutex<T>` behind `handle`,
/// returning `default` on the null handle. Thin wrapper over
/// [`with_mut`] — inherits its single-threaded lock elision.
pub fn with_locked<T, R>(handle: i64, default: R, f: impl FnOnce(&mut T) -> R) -> R
where
    T: 'static,
{
    with_mut::<T, R>(handle, f).unwrap_or(default)
}

/// Run `f` on the stored value and wrap its `String` output in an
/// owned [`AxleString`]. Returns `AxleString::empty()` on a null
/// handle. Collapses the recurring
/// `handles::with(...).map(AxleString::from_rust).unwrap_or_else(empty)`
/// chain into one call.
pub fn with_string<T>(handle: i64, f: impl FnOnce(&T) -> String) -> AxleString
where
    T: 'static,
{
    with::<T, String>(handle, f)
        .map(AxleString::from_rust)
        .unwrap_or_else(AxleString::empty)
}

/// Reconstruct and drop the `Box<T>` behind `handle`. No-op on the
/// null handle.
///
/// # Safety contract
///
/// `handle` must have been produced by `register::<T>` with the
/// same `T` and must not be used again afterwards. Called from
/// `close()` / destructor FFI shims, where the concrete `T` is
/// statically known.
pub fn release<T: 'static>(handle: i64) {
    if handle == 0 {
        return;
    }
    // SAFETY: see the function contract — `handle` is a `Box<T>`
    // address produced by `register::<T>`, released exactly once.
    unsafe {
        drop(Box::from_raw(handle as *mut T));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_and_read_back_a_string() {
        let h = register("hello".to_string());
        assert!(h != 0);
        let got = with::<String, usize>(h, |s| s.len()).expect("hit");
        assert_eq!(got, 5);
        release::<String>(h);
    }

    #[test]
    fn null_handle_returns_none() {
        assert!(with::<String, _>(0, |_| ()).is_none());
        release::<String>(0);
    }

    #[test]
    fn distinct_registrations_get_distinct_handles() {
        let a = register(1_u8);
        let b = register(2_u8);
        assert!(a != 0 && b != 0 && a != b);
        assert_eq!(with::<u8, u8>(a, |v| *v), Some(1));
        assert_eq!(with::<u8, u8>(b, |v| *v), Some(2));
        release::<u8>(a);
        release::<u8>(b);
    }

    #[test]
    fn with_or_default_returns_default_on_null_handle() {
        // The invariant every `with(...).unwrap_or(d)` → `with_or_default(h, d, f)`
        // migration relies on: a null handle yields the default, never runs `f`.
        let got = with_or_default::<String, usize>(0, 42, |s| s.len());
        assert_eq!(got, 42);
    }

    #[test]
    fn with_or_default_matches_with_then_unwrap_or_on_live_handle() {
        // On a live handle the two forms are observationally identical.
        let h = register("axle".to_string());
        let via_default = with_or_default::<String, usize>(h, 99, |s| s.len());
        let via_unwrap = with::<String, usize>(h, |s| s.len()).unwrap_or(99);
        assert_eq!(via_default, 4);
        assert_eq!(via_default, via_unwrap);
        release::<String>(h);
    }

    #[test]
    fn with_locked_mutates_in_place() {
        let h = register(parking_lot::Mutex::new(10_i32));
        with_locked::<i32, ()>(h, (), |v| *v += 5);
        let got = with::<parking_lot::Mutex<i32>, i32>(h, |m| *m.lock()).expect("hit");
        assert_eq!(got, 15);
        release::<parking_lot::Mutex<i32>>(h);
    }
}
