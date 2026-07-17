//! Native-side exception raising for `#[axle_native]` shims.
//!
//! The throw half of the marshalling boundary: every native shim that
//! detects an error calls one of the [`AxleException`] constructors (or
//! the free [`raise`]) to surface it as a catchable Axle exception. The
//! `AxleException` value itself is a ZST (see its definition in the parent
//! module) — the side effect *is* the throw, routed through
//! `crate::exception::throw_native_str` (the same-crate sibling of
//! `axle_native_throw`) so the codegen post-call check fires the catch
//! dispatch. Split from the string-marshalling side of `marshal` purely
//! along the "data in / errors out" seam.

use super::AxleException;

impl AxleException {
    /// Raise an exception of an arbitrary class through the native
    /// throw bridge. The returned `Self` is a ZST stub — the actual
    /// side effect is the throw, not the construction.
    ///
    /// Takes `&str` for both arguments so call sites in
    /// `axle_stdlib/native/*.rs` don't need a trailing `.to_string()`
    /// on the class constant (`exception_class_name::IO_EXCEPTION`,
    /// already a `&'static str`) or on borrowed message slices.
    pub fn raise(kind: &str, message: &str) -> Self {
        raise(kind, message);
        Self
    }

    /// Build a generic `std/io::IOException`.
    pub fn io_exception(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::IO_EXCEPTION, msg);
        Self
    }

    /// Build a `std/io::ParseException`.
    pub fn parse_exception(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::PARSE_EXCEPTION, msg);
        Self
    }

    /// Build a `std/lang::NoSuchElementException`.
    pub fn no_such_element(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::NO_SUCH_ELEMENT, msg);
        Self
    }

    /// Build a `std/lang::IndexOutOfBoundsException`.
    pub fn index_out_of_bounds(msg: &str) -> Self {
        raise(axle_common::lang::exception_name::INDEX_OUT_OF_BOUNDS, msg);
        Self
    }

    /// Build a `std/io::FileNotFoundException` preformatted with the path.
    pub fn file_not_found(path: &str) -> Self {
        raise(
            axle_common::lang::exception_name::FILE_NOT_FOUND,
            &format!("File not found: {}", path),
        );
        Self
    }

    /// Most recent `(class, message)` pair raised on this thread, or
    /// `None` if no exception has been raised since the last
    /// [`AxleException::reset_last_raised`]. Test-only readback — the
    /// production path is `crate::exception::throw_native_str`
    /// (`axle_native_throw` for codegen-emitted throws).
    pub fn last_raised() -> Option<(String, String)> {
        last_raised::with(|s| s.clone())
    }

    /// Clear the thread-local raise slot.
    pub fn reset_last_raised() {
        last_raised::set(None);
    }
}

mod last_raised {
    //! Thread-local mirror of the most recently raised native
    //! exception — the test-readback channel for `raise`. Since
    //! `AxleException` is a ZST the `*err` write is a no-op, so the
    //! only way a test inspects the raised kind/message is through
    //! this slot.
    use std::cell::RefCell;

    thread_local! {
        static SLOT: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    }

    pub fn with<R>(f: impl FnOnce(&Option<(String, String)>) -> R) -> R {
        SLOT.with(|s| f(&s.borrow()))
    }

    pub fn set(v: Option<(String, String)>) {
        SLOT.with(|s| *s.borrow_mut() = v);
    }
}

/// Surface a native-side error through the runtime throw path
/// **and** stash the payload in the test-only thread-local.
///
/// Routes through [`crate::exception::throw_native_str`] (the internal
/// throw bridge — see [`crate::exception`]), which (a) looks the class id
/// up in the registry codegen populates at `main`-startup, (b) eprintln's
/// the diagnostic so end users see it, and (c) stashes a placeholder in
/// the thread-local exception slot so the next `axle_has_exception` poll
/// fires the catch dispatch. `class` and `message` are handed over as
/// borrowed `&str`s — no `CString` allocation, no NUL-terminator scan —
/// since `throw_native_str` is a same-crate call, not the `extern "C"`
/// boundary `axle_native_throw` serves.
pub fn raise(class: &str, message: &str) {
    // Test-only mirror — production callers only observe the throw via
    // `throw_native_str` / `axle_native_throw`. Allocating two `String`s
    // for every release-mode raise is gratuitous, gate it on `cfg(test)`
    // (this crate's own tests) or the `test-mirror` feature (downstream
    // crates' tests, e.g. axle_stdlib).
    #[cfg(any(test, feature = "test-mirror"))]
    last_raised::set(Some((class.to_string(), message.to_string())));
    // `throw_native_str` stores `message` verbatim (no NUL-terminator
    // scan) into the recycled `MESSAGE_BUF`, but `snapshot_if_native`
    // later reads that same buffer back through a `CStr` scan (see
    // `exception::native_throw`) — an embedded NUL would silently
    // truncate the message on that path. Truncate here, with a trailing
    // ellipsis so a clipped message reads as clipped, matching what a
    // NUL-terminated C string would have done anyway. The common
    // (NUL-free) case — the overwhelming majority of raises — pays no
    // allocation for this check.
    // SAFETY: touches only this thread's exception slot, placeholder and
    // message buffer — the same contract `axle_native_throw` upholds for
    // its C-ABI callers.
    unsafe {
        match message.find('\0') {
            None => crate::exception::throw_native_str(class, message),
            Some(pos) => {
                let truncated = format!("{}…", &message[..pos]);
                crate::exception::throw_native_str(class, &truncated);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clear both the test-mirror slot and the real thread-local exception
    /// slot so each test starts from a known-empty state regardless of
    /// what a previous test in the same thread left behind.
    fn clear_state() {
        AxleException::reset_last_raised();
        // SAFETY: reads and clears only this thread's exception slot; no
        // pointer returned by `axle_take_exception` is dereferenced.
        unsafe {
            if crate::exception::axle_has_exception() {
                crate::exception::axle_take_exception();
            }
        }
    }

    #[test]
    fn test_raise_sets_last_raised_and_arms_the_exception_slot() {
        clear_state();
        raise("ExceptionMirrorProbeA", "boom");
        assert_eq!(
            AxleException::last_raised(),
            Some(("ExceptionMirrorProbeA".to_string(), "boom".to_string()))
        );
        // SAFETY: a read-only poll of this thread's exception slot.
        assert!(
            unsafe { crate::exception::axle_has_exception() },
            "raise must arm the real exception slot, not only the test mirror"
        );
        clear_state();
    }

    #[test]
    fn test_reset_last_raised_clears_the_mirror() {
        clear_state();
        raise("ExceptionMirrorProbeB", "boom");
        assert!(AxleException::last_raised().is_some());
        AxleException::reset_last_raised();
        assert_eq!(AxleException::last_raised(), None);
        clear_state();
    }

    #[test]
    fn test_last_raised_reflects_only_the_most_recent_raise() {
        clear_state();
        raise("ExceptionMirrorProbeC", "first");
        raise("ExceptionMirrorProbeC", "second");
        assert_eq!(
            AxleException::last_raised(),
            Some(("ExceptionMirrorProbeC".to_string(), "second".to_string()))
        );
        clear_state();
    }

    /// The test-mirror stores the message the caller passed in — the raw,
    /// pre-truncation bytes — even though the actual delivered exception
    /// message is NUL-truncated at the throw boundary. A regression that
    /// moved the mirror's `set` call after the truncation would silently
    /// hide interior-NUL bugs from every test that asserts against
    /// `last_raised()`.
    #[test]
    fn test_last_raised_mirrors_the_raw_message_before_nul_truncation() {
        clear_state();
        raise("ExceptionMirrorProbeD", "abc\0def");
        assert_eq!(
            AxleException::last_raised(),
            Some(("ExceptionMirrorProbeD".to_string(), "abc\0def".to_string()))
        );
        clear_state();
    }

    #[test]
    fn test_io_exception_uses_the_io_exception_class_name() {
        clear_state();
        AxleException::io_exception("disk full");
        let (class, msg) = AxleException::last_raised().expect("io_exception must raise");
        assert_eq!(class, axle_common::lang::exception_name::IO_EXCEPTION);
        assert_eq!(msg, "disk full");
        clear_state();
    }

    #[test]
    fn test_parse_exception_uses_the_parse_exception_class_name() {
        clear_state();
        AxleException::parse_exception("bad token");
        let (class, msg) = AxleException::last_raised().expect("parse_exception must raise");
        assert_eq!(class, axle_common::lang::exception_name::PARSE_EXCEPTION);
        assert_eq!(msg, "bad token");
        clear_state();
    }

    #[test]
    fn test_no_such_element_uses_the_no_such_element_class_name() {
        clear_state();
        AxleException::no_such_element("empty iterator");
        let (class, _) = AxleException::last_raised().expect("no_such_element must raise");
        assert_eq!(class, axle_common::lang::exception_name::NO_SUCH_ELEMENT);
        clear_state();
    }

    #[test]
    fn test_index_out_of_bounds_uses_the_index_out_of_bounds_class_name() {
        clear_state();
        AxleException::index_out_of_bounds("index 5 len 3");
        let (class, _) = AxleException::last_raised().expect("index_out_of_bounds must raise");
        assert_eq!(
            class,
            axle_common::lang::exception_name::INDEX_OUT_OF_BOUNDS
        );
        clear_state();
    }

    #[test]
    fn test_file_not_found_formats_the_path_into_the_message() {
        clear_state();
        AxleException::file_not_found("/tmp/missing.axle");
        let (class, msg) = AxleException::last_raised().expect("file_not_found must raise");
        assert_eq!(class, axle_common::lang::exception_name::FILE_NOT_FOUND);
        assert_eq!(msg, "File not found: /tmp/missing.axle");
        clear_state();
    }

    #[test]
    fn test_last_raised_is_none_when_nothing_has_been_raised() {
        clear_state();
        assert_eq!(AxleException::last_raised(), None);
    }
}
