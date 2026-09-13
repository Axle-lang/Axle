//! `std/sys/process` — the two verbs the Axle surface cannot express.
//!
//! The rest of this module's free functions are pure Axle: argv and the
//! environment come from `axle_runtime`'s `axle_rt_arg_*` / `axle_rt_env_*`
//! seams, the working directory from `axle_rt_getcwd` and `axle_rt_chdir`,
//! and the process id and `abort` from `@target`-selected libc bindings. What
//! is left here is left for a reason a reader can check rather than for want
//! of moving it.
//!
//! `setEnv` / `unsetEnv` are declared `: void` with no `throws` clause, and
//! their contract is to *refuse* — not to fail — once a thread exists. An
//! Axle body cannot raise without declaring it, and declaring it would change
//! the signature of a function the sample corpus calls bare. A native reports
//! the refusal on the surface as it stands, so the surface stays as it
//! stands.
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

use axle_runtime::marshal::{raise, AxleString};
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
fn __axle_stdlib_process_setEnv(key: AxleString, value: AxleString) {
    if let Err(refusal) = process_env::set(key.as_str(), value.as_str()) {
        report(refusal, "setEnv");
    }
}

#[axle_native]
fn __axle_stdlib_process_unsetEnv(key: AxleString) {
    if let Err(refusal) = process_env::unset(key.as_str()) {
        report(refusal, "unsetEnv");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The write goes through the runtime's seam, so what it wrote is what
    /// that seam reads back — the property that would break if this module
    /// grew a second writer of its own.
    #[test]
    fn test_set_env_is_visible_through_the_runtime_seam() {
        const NAME: &str = "__AXLE_STDLIB_SET_ENV_TEST";
        __axle_stdlib_process_setEnv(
            AxleString::from_rust(NAME.to_string()),
            AxleString::from_rust("written".to_string()),
        );
        assert_eq!(process_env::get(NAME).as_deref(), Some("written"));
        __axle_stdlib_process_unsetEnv(AxleString::from_rust(NAME.to_string()));
        assert!(!process_env::is_set(NAME));
    }

    /// Unsetting a variable nothing set is the postcondition already holding,
    /// not a failure.
    #[test]
    fn test_unset_of_an_absent_variable_is_not_a_refusal() {
        __axle_stdlib_process_unsetEnv(AxleString::from_rust(
            "__AXLE_STDLIB_DEFINITELY_UNSET".to_string(),
        ));
        assert!(!process_env::is_set("__AXLE_STDLIB_DEFINITELY_UNSET"));
    }
}
