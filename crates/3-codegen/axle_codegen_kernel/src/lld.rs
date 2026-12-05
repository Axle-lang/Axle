//! Linker invocation — driving LLD over a set of objects to produce an image.
//!
//! One place calls LLD, and it calls it **in this process**. `lld-link.exe` is
//! the same code as `lldCOFF`, reached through an executable that has to be on
//! the user's `PATH` for `axle build` to work at all. Linked instead, the
//! linker ships with the compiler and cannot be a version other than the one the
//! compiler was built against.
//!
//! Pure LLVM mechanism — no Axle domain type (R-09). The back-end maps
//! [`LldError`] onto its own typed diagnostics, the way it already maps
//! [`BackendError`](crate::emit::BackendError).
//!
//! Entry: the linker's arguments **without** the program name, which the flavour
//! supplies. Exit: the image exists, or the report says why. **Nothing here
//! writes to the process's own stdout or stderr**: a linker that printed would
//! put its diagnostics somewhere the caller's error type does not reach, and the
//! caller would report success beside a page of complaints.

use std::ffi::{c_char, CStr, CString, OsStr};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The C surface of `lld_shim.cpp`.
///
/// `deny(unsafe_code)` is lifted for this module alone, and only for what
/// reaches that shim: LLD's entry point is C++ and there is no safe path to it.
/// The crate header names this module among the audited exceptions.
#[allow(unsafe_code)]
mod ffi {
    use std::ffi::c_char;

    unsafe extern "C" {
        /// Link a COFF image; returns LLD's own code, zero on success.
        pub(crate) fn axle_lld_link_coff(
            argc: i32,
            argv: *const *const c_char,
            report_out: *mut *mut c_char,
            can_run_again: *mut i32,
        ) -> i32;
        /// Release a report `axle_lld_link_coff` handed back.
        pub(crate) fn axle_lld_free_report(report: *mut c_char);
    }
}

/// Which linker LLD should be: the flavour decides how the argv is parsed.
///
/// One variant per driver actually linked into the compiler. A flavour named
/// here that `lld_shim.cpp` does not declare is a symbol the final link cannot
/// resolve, so the two lists are kept in step by the build failing rather than
/// by a comment asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    /// `lld-link` — the MSVC `link.exe` command line, producing a PE image.
    Coff,
}

impl Flavor {
    /// The name LLD prints in its own diagnostics, and `argv[0]`.
    fn program_name(self) -> &'static str {
        match self {
            Flavor::Coff => "lld-link",
        }
    }
}

/// Why an image was not linked.
///
/// The two are distinct because they are answered in different places: a
/// refused link is a defect in what was handed to the linker, while an unusable
/// linker is this process's own state and is cleared by running the command
/// again.
#[derive(Debug)]
pub enum LldError {
    /// LLD refused the link. Carries its report.
    LinkFailed(String),
    /// LLD reported that its state cannot serve another link in this process.
    Unusable(String),
}

/// Set once LLD has told us it cannot run again.
///
/// LLD keeps process-global state, and its own header says a crash "could
/// corrupt memory and re-entry would not be possible anymore". One compiler
/// process links more than once — a workspace with several binaries, and the
/// MCP server, which compiles in a loop — so the answer cannot be "it only
/// happens once".
///
/// Refusing is the conservative direction and it names the failure it protects
/// against: a second link running on corrupt state would produce an image
/// nothing reports as suspect.
static POISONED: AtomicBool = AtomicBool::new(false);

/// Held across the call, because LLD is not re-entrant *across threads*.
///
/// Its state is process-global — a driver context, a diagnostic sink, an
/// allocator of its own — and two `lldMain` calls in flight at once corrupt it.
/// The symptom is not a wrong image: the process dies mid-link, which is what
/// two of this module's own tests did when the harness ran them in parallel.
/// A link is short next to the rest of a compile, so serialising is cheap
/// against the failure it removes, which only appears once a caller links from
/// more than one thread.
///
/// Separate from [`POISONED`]: this one orders callers, that one refuses them.
static LINK_LOCK: Mutex<()> = Mutex::new(());

/// What an unusable linker tells the caller to do. Stated once because both the
/// poisoning call and every later one say it.
const POISON_MESSAGE: &str =
    "the in-process linker cannot serve another link in this process; run the command again";

/// Link `args` as `flavor`, in this process.
///
/// # Errors
/// [`LldError::LinkFailed`] when LLD refuses the link — its report is carried
/// whole, because the useful half of a linker failure is always its own text.
/// [`LldError::Unusable`] when an argument cannot cross the C boundary, or when
/// LLD has declared its state spent.
pub fn link(flavor: Flavor, args: &[impl AsRef<OsStr>]) -> Result<(), LldError> {
    // A panicking caller leaves the mutex poisoned; the guard is still sound to
    // take, because what it protects is LLD's state and not any data of ours.
    let _serialised = LINK_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Read under the lock: a link still inside LLD may be about to poison it,
    // and a check made before waiting would let this caller run on that state.
    if POISONED.load(Ordering::Relaxed) {
        return Err(LldError::Unusable(POISON_MESSAGE.to_string()));
    }

    let owned = c_argv(flavor, args)?;
    let argv: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
    let mut report: *mut c_char = ptr::null_mut();
    let mut can_run_again: i32 = 1;

    // SAFETY: `argv` holds one pointer per live `CString` in `owned`, which
    // outlives the call; `argv.len()` is its exact length. `report` and
    // `can_run_again` are live out-parameters the shim always writes before it
    // returns. The shim catches every C++ exception, so nothing unwinds across
    // this boundary.
    #[allow(unsafe_code)]
    let code = unsafe {
        match flavor {
            Flavor::Coff => ffi::axle_lld_link_coff(
                i32::try_from(argv.len()).unwrap_or(i32::MAX),
                argv.as_ptr(),
                &raw mut report,
                &raw mut can_run_again,
            ),
        }
    };

    let text = take_report(report);
    if can_run_again == 0 {
        POISONED.store(true, Ordering::Relaxed);
        return Err(LldError::Unusable(format!("{POISON_MESSAGE}\n{text}")));
    }
    if code != 0 {
        return Err(LldError::LinkFailed(text));
    }
    Ok(())
}

/// The argument vector as C strings, program name first.
///
/// An interior NUL is refused rather than truncated at: a truncated path names
/// a *different* file, which is how a link silently reads the wrong input
/// instead of failing.
fn c_argv(flavor: Flavor, args: &[impl AsRef<OsStr>]) -> Result<Vec<CString>, LldError> {
    let mut owned = Vec::with_capacity(args.len() + 1);
    owned.push(CString::new(flavor.program_name()).map_err(|_| interior_nul())?);
    for arg in args {
        let text = arg.as_ref().to_string_lossy().into_owned();
        owned.push(CString::new(text).map_err(|_| interior_nul())?);
    }
    Ok(owned)
}

/// An argument that cannot cross the C boundary.
fn interior_nul() -> LldError {
    LldError::Unusable("a linker argument contains a NUL byte".to_string())
}

/// Take ownership of the shim's report and release its buffer.
fn take_report(report: *mut c_char) -> String {
    if report.is_null() {
        return String::new();
    }
    // SAFETY: non-null here means the shim `malloc`'d the buffer and
    // NUL-terminated it, and this is its only reader; the copy is taken before
    // the buffer is released, and the pointer is not used afterwards.
    #[allow(unsafe_code)]
    unsafe {
        let text = CStr::from_ptr(report).to_string_lossy().into_owned();
        ffi::axle_lld_free_report(report);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flavour names the program the way LLD names itself in its diagnostics.
    #[test]
    fn test_flavor_coff_names_its_program_lld_link() {
        assert_eq!(Flavor::Coff.program_name(), "lld-link");
    }

    /// The program name leads the argument vector, and the caller's arguments follow
    /// in the order given: LLD reads its options positionally.
    #[test]
    fn test_c_argv_puts_the_program_name_first_and_keeps_argument_order() {
        let argv = c_argv(Flavor::Coff, &["/out:a.exe", "/entry:main"])
            .expect("plain arguments cross the C boundary");

        let texts: Vec<&str> = argv
            .iter()
            .map(|arg| arg.to_str().expect("the arguments are UTF-8"))
            .collect();
        assert_eq!(texts, ["lld-link", "/out:a.exe", "/entry:main"]);
    }

    /// An interior NUL would end the C string early and name a different file, so the
    /// argument is refused rather than truncated.
    #[test]
    fn test_c_argv_refuses_an_interior_nul_instead_of_truncating() {
        let refusal = c_argv(Flavor::Coff, &["/out:a\0b.exe"]).err();

        assert!(
            matches!(refusal, Some(LldError::Unusable(_))),
            "a NUL inside an argument is an unusable argument, got {refusal:?}"
        );
    }

    /// The same refusal reaches the caller of `link`, before LLD is called at all.
    #[test]
    fn test_link_refuses_an_interior_nul_argument_before_reaching_lld() {
        let refusal = link(Flavor::Coff, &["/out:a\0b.exe"]).err();

        assert!(
            matches!(refusal, Some(LldError::Unusable(_))),
            "the refusal must be typed, got {refusal:?}"
        );
    }

    /// With no arguments the vector is the program name alone, not an empty list the
    /// linker would read as having no program.
    #[test]
    fn test_c_argv_with_no_arguments_is_the_program_name_alone() {
        let argv = c_argv(Flavor::Coff, &[] as &[&str]).expect("no arguments cross trivially");

        assert_eq!(argv.len(), 1);
        assert_eq!(
            argv.first().and_then(|arg| arg.to_str().ok()),
            Some("lld-link")
        );
    }

    /// The failing path carries LLD's own words.
    ///
    /// Without this the compiler would say "the linker failed" and nothing
    /// more — and LLD's text is the whole of what a user acts on.
    #[test]
    fn test_link_refuses_an_unknown_option_and_carries_lld_report() {
        let err = link(Flavor::Coff, &["/definitely-not-an-lld-link-option"])
            .expect_err("an unknown option must be refused");
        let LldError::LinkFailed(report) = err else {
            panic!("an unknown option is a refused link, not an unusable linker");
        };
        assert!(
            !report.trim().is_empty(),
            "the refusal must carry LLD's report, or the diagnostic says nothing"
        );
    }

    /// And the linker is still usable afterwards: a refused link is the
    /// ordinary case, not a poisoning one. Without this, poisoning on every
    /// refusal would look exactly like working code until the second link of a
    /// workspace build.
    #[test]
    fn test_link_stays_usable_after_a_refused_link() {
        let _ = link(Flavor::Coff, &["/definitely-not-an-lld-link-option"]);
        assert!(
            !POISONED.load(Ordering::Relaxed),
            "an ordinary refusal must not poison the process"
        );
        let again = link(Flavor::Coff, &["/definitely-not-an-lld-link-option"]);
        assert!(
            matches!(again, Err(LldError::LinkFailed(_))),
            "a second link must still reach LLD, not the poison flag"
        );
    }
}
