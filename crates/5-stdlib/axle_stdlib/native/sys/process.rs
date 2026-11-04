//! `std/sys/process` — the two verbs the Axle surface cannot express.
//!
//! The rest of this module's free functions are pure Axle: argv and the
//! environment come from `axle_runtime`'s `axle_rt_arg_*` / `axle_rt_env_*`
//! seams, the working directory from `axle_rt_getcwd` and `axle_rt_chdir`,
//! and the process id and `abort` from `@target`-selected libc bindings. What
//! is left here is left for a reason a reader can check rather than for want
//! of moving it.
//!
//! `setEnv` / `unsetEnv` are declared `! IllegalStateException`: their
//! contract is to *refuse* once a thread exists, and a refusal the caller
//! cannot learn about is a silent wrong answer. The declaration is what makes
//! codegen poll the call, so the class reaches the caller's `catch` instead of
//! surviving in the thread-local slot.
//!
//! The refusal itself is **not** re-implemented here: it belongs to
//! [`axle_runtime::process_env`], which owns the single-threaded window and
//! refuses the write inside it. Two latches on one rule would be two rules.
//!
//! ## Throwing-native return convention
//!
//! A throwing native raises by stashing into the thread-local exception slot
//! (`AxleException::raise` → `axle_native_throw`); codegen's post-call poll
//! routes that to the caller's `catch`. The trailing `_err : *mut
//! AxleException` is a codegen-omitted placeholder the call site never
//! passes, and a `void`-throwing shim (`chdir`) returns `bool` only as a
//! vestige: codegen ignores the return and reads the slot.

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::marshal::{raise, AxleException, AxleString};
use axle_runtime::process_env::{self, WriteRefused};
use axle_stdlib_macros::axle_native;

/// Report a refused environment write on a surface that declares no throw.
///
/// `IllegalStateException` and not a silent return: a program that set a
/// variable and then read back the old one has no way to find out why, and
/// the refusal names a rule it can satisfy — set the variable earlier.
fn report(refusal: WriteRefused, verb: &str) {
    let message = match refusal {
        WriteRefused::ThreadsExist => format!(
            "Process.{verb}: must be called before spawning threads \
             (a reader holds a pointer into the environment table)"
        ),
        WriteRefused::EmbeddedNul => format!(
            "Process.{verb}: the name or value contains a NUL byte, \
             which no platform can carry"
        ),
    };
    raise(exception_class_name::ILLEGAL_STATE, &message);
}

#[axle_native]
fn __axle_stdlib_process_setEnv(key: AxleString, value: AxleString, _err: *mut AxleException) {
    if let Err(refusal) = process_env::set(key.as_str(), value.as_str()) {
        report(refusal, "setEnv");
    }
}

#[axle_native]
fn __axle_stdlib_process_unsetEnv(key: AxleString, _err: *mut AxleException) {
    if let Err(refusal) = process_env::unset(key.as_str()) {
        report(refusal, "unsetEnv");
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use axle_runtime::exception;
    use axle_runtime::marshal::AxleException;
    use axle_runtime::spawn_latch::threads_spawned;

    use super::*;

    /// The class the call just made raised, with both slots cleared for the
    /// next call.
    fn take_raised_class() -> Option<String> {
        let raised = AxleException::last_raised().map(|(class, _)| class);
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception (or null) to
        // this frame, its one owner, and the free releases it once; both are
        // null-safe.
        unsafe { exception::axle_exception_free(exception::axle_take_exception()) };
        raised
    }

    /// The write goes through the runtime's seam, so it obeys that seam's
    /// latch and what it wrote is what that seam reads back — the property
    /// that would break if this module grew a second writer of its own.
    ///
    /// Both arms are checked because the latch is process-wide and not this
    /// test's to pin: a sibling test that spawns a task starts the carrier
    /// pool, which closes the write window for the whole test binary. Once a
    /// thread exists the latch stays set, so a read before the call that finds
    /// it set decides the answer; one that finds it clear admits either.
    #[test]
    fn test_set_env_is_visible_through_the_runtime_seam() {
        const NAME: &str = "__AXLE_STDLIB_SET_ENV_TEST";
        AxleException::reset_last_raised();
        let latched_before = threads_spawned();
        __axle_stdlib_process_setEnv(
            AxleString::from_rust(NAME.to_string()),
            AxleString::from_rust("written".to_string()),
            ptr::null_mut(),
        );
        let refusal = take_raised_class();
        if latched_before || refusal.is_some() {
            assert!(
                threads_spawned(),
                "only an existing thread refuses the write"
            );
            assert_eq!(
                refusal.as_deref(),
                Some(exception_class_name::ILLEGAL_STATE)
            );
            assert!(
                !process_env::is_set(NAME),
                "a refused write changed nothing"
            );
            return;
        }
        assert_eq!(process_env::get(NAME).as_deref(), Some("written"));
        __axle_stdlib_process_unsetEnv(AxleString::from_rust(NAME.to_string()), ptr::null_mut());
        if take_raised_class().is_none() {
            assert!(!process_env::is_set(NAME));
        }
    }

    /// Unsetting a variable nothing set is the postcondition already holding,
    /// not a failure — the only refusal it can meet is the thread latch's.
    #[test]
    fn test_unset_of_an_absent_variable_is_not_a_refusal() {
        const NAME: &str = "__AXLE_STDLIB_DEFINITELY_UNSET";
        AxleException::reset_last_raised();
        let latched_before = threads_spawned();
        __axle_stdlib_process_unsetEnv(AxleString::from_rust(NAME.to_string()), ptr::null_mut());
        match take_raised_class() {
            Some(class) => {
                assert!(
                    threads_spawned(),
                    "only an existing thread refuses the write"
                );
                assert_eq!(class, exception_class_name::ILLEGAL_STATE);
            }
            None => assert!(!latched_before, "a write after a spawn is refused"),
        }
        assert!(!process_env::is_set(NAME));
    }
}
