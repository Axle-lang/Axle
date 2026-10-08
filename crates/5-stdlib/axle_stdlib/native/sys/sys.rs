//! `std/sys` — runtime constants & primitives FFI exports.
//!
//! Pairs with `axle/sys/sys.axle`. Every fn here is a top-level
//! `#[axle_native]` matching the `__axle_stdlib_sys_<name>`
//! mangling. The prelude exposes `now`, `exit`, `sleep` as bare
//! free functions to user code; the rest are reached via
//! `use std::sys::<name>;`.

use std::collections::BTreeMap;

use axle_runtime::ffi;
use axle_runtime::marshal::AxleString;
use axle_runtime::os_time::{monotonic_nanos, wall_clock_millis};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

// ─── Clocks ─────────────────────────────────────────────

// The three clock natives are the runtime's `os_time` seen from Axle. That
// module holds the one platform seam for this question — two `sys` blocks
// `check_platform_cross.sh` compiles for both targets — and a second
// implementation here would be a second thing to keep right.

/// Wall-clock time in milliseconds since the Unix epoch.
///
/// Maps to `std/sys::now() : i64`. Subject to the host
/// clock's resolution (≈ 1ms on Linux/macOS, ≈ 16ms on default
/// Windows timers).
#[axle_native]
fn __axle_stdlib_sys_now() -> i64 {
    wall_clock_millis()
}

/// Monotonic counter in nanoseconds. Absolute value is opaque;
/// use it to time deltas across calls. Anchored where the platform
/// anchors it — boot on both — so it never goes backwards.
#[axle_native]
fn __axle_stdlib_sys_nanoTime() -> i64 {
    monotonic_nanos()
}

// ─── OS / arch info ───────────────────────
//
// There is none here. `osName`, `osArch` and the three separators are pure
// Axle over `target::os` / `target::arch`, which the compiler substitutes
// while lowering: a constant the backend folds, rather than a call into a
// shim that would be a second place this build's own target is decided.

// ─── Process lifecycle ──────────────────────────────────
//
// `exit` is not here: `std/sys::exit` binds the runtime's `__axle_exit`
// straight from the `.axle`, so the departure a compiled program already
// takes is the one its source names. `gc` is a pure-Axle no-op for the same
// reason a shim would be pointless — there is nothing for it to call.

/// Pause the caller for `ms` milliseconds: a task parks on a timer, a plain
/// frame sleeps its thread. Negative or zero is a no-op.
///
/// The runtime's entry rather than a sleep of this module's, so the pause has
/// one implementation and cannot park in one spelling and hold the carrier in
/// the other.
#[axle_native]
fn __axle_stdlib_sys_sleep(ms: i64) {
    ffi::__axle_sleep(ms);
}

// ─── OS version & GC hook ───────────────────────────────────

/// The OS's own version string, or the empty string when it will not say.
///
/// The seam, not the surface: `std/sys::osVersion` is pure Axle over this and
/// picks `osName()` when the answer is empty, so the fallback is stated where
/// a reader of the stdlib can see it.
///
/// Read from the OS directly rather than by running `uname -r` / `cmd /c
/// ver`: spawning a shell to read a string the kernel hands over on request
/// costs a process, and reaching it through `std::process` costs every
/// compiled Axle program a link edge into `std` — and so the panic hook and
/// the backtrace printer with it.
#[axle_native]
fn __axle_stdlib_sys_osVersionRaw() -> AxleString {
    AxleString::from_rust(os_version::read())
}

// ─── In-process properties (k/v table, separate from env) ──

/// The in-process property table, allocated on first use.
///
/// A `Mutex<Option<_>>` and not a `OnceLock`: the runtime's mutex is
/// `const`-constructible, so the `static` carries its own initial state
/// instead of needing a first-use gate beside it, and it is the lock the rest
/// of this crate already takes.
///
/// Ordered and not hashed. A `HashMap` seeds its hasher from the OS, and that
/// seed is a `std` entry point — one undefined `std` symbol in this archive
/// links `std`'s whole unit, the panic hook and the backtrace reader
/// included, into every compiled program. What it costs is a comparison chain
/// per lookup instead of one hash, over a table a program fills with a handful
/// of names it wrote itself.
static PROPERTIES: Mutex<Option<BTreeMap<String, String>>> = Mutex::new(None);

/// Run `use_table` over the property table, creating it on the first call.
fn with_properties<R>(use_table: impl FnOnce(&mut BTreeMap<String, String>) -> R) -> R {
    let mut guard = PROPERTIES.lock();
    use_table(guard.get_or_insert_default())
}

#[axle_native]
fn __axle_stdlib_sys_getProperty(key: AxleString) -> AxleString {
    let value = with_properties(|table| table.get(key.as_str()).cloned().unwrap_or_default());
    AxleString::from_rust(value)
}

#[axle_native]
fn __axle_stdlib_sys_hasProperty(key: AxleString) -> bool {
    with_properties(|table| table.contains_key(key.as_str()))
}

#[axle_native]
fn __axle_stdlib_sys_setProperty(key: AxleString, value: AxleString) {
    with_properties(|table| table.insert(key.as_str().to_string(), value.as_str().to_string()));
}

// ─── OS version seam ────────────────────────────────────
//
// The one platform question this module answers itself; the clocks are the
// runtime's `os_time` and the process primitives are `native/sys/process.rs`.
// Both `os_version` blocks are compiled for both targets by
// `check_platform_cross.sh`.

#[cfg(unix)]
mod os_version {
    /// The kernel release `uname(2)` reports — `"6.8.0-45-generic"` in shape,
    /// and the empty string when the call refuses.
    ///
    /// Empty and not a substitute name: what to say instead is the Axle
    /// surface's decision, and answering it here would leave two answers to
    /// one question.
    pub(super) fn read() -> String {
        let mut info = core::mem::MaybeUninit::<libc::utsname>::uninit();
        // SAFETY: `uname` fills the structure it is handed, and the pointer
        // is to a live local of exactly that type.
        if unsafe { libc::uname(info.as_mut_ptr()) } != 0 {
            return String::new();
        }
        // SAFETY: filled by the call above.
        let info = unsafe { info.assume_init() };
        fixed_c_field(&info.release)
    }

    /// A NUL-terminated fixed-size C field as text, stopping at the
    /// terminator and rendering anything that is not UTF-8 lossily — a
    /// version string is printed, not parsed, so refusing to answer would
    /// serve nobody.
    fn fixed_c_field(field: &[core::ffi::c_char]) -> String {
        let bytes: Vec<u8> = field
            .iter()
            .take_while(|&&unit| unit != 0)
            .map(|&unit| unit as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(windows)]
mod os_version {
    use std::os::raw::c_void;

    /// What this module answers when the kernel will not say.
    ///
    /// Empty and not a substitute name: what to say instead is the Axle
    /// surface's decision, and answering it here would leave two answers to
    /// one question.
    const UNKNOWN: &str = "";

    /// `RTL_OSVERSIONINFOW`, field for field.
    ///
    /// Only the three version numbers are read. The rest is declared because
    /// the structure's *size* — which its own first field announces — is part
    /// of what `RtlGetVersion` is promised, and a short structure is a write
    /// past the end of this local.
    #[repr(C)]
    #[allow(dead_code, reason = "declared so the structure's size is the SDK's")]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd_version: [u16; 128],
    }

    /// The signature `ntdll!RtlGetVersion` is documented with.
    type RtlGetVersion = unsafe extern "system" fn(*mut OsVersionInfoW) -> i32;

    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }

    /// `"10.0.26100"` — major, minor and build as the kernel reports them, or
    /// the empty string when it will not answer.
    ///
    /// `RtlGetVersion` and not `GetVersionExW`: the documented entry point
    /// answers the version the binary's *manifest* claims compatibility with,
    /// which for an unmanifested one is Windows 8 forever. The call that
    /// answers the real version lives in `ntdll`, and it is reached through
    /// `GetProcAddress` so that no import library joins the link line of every
    /// Axle program in order to read a string.
    pub(super) fn read() -> String {
        let module: Vec<u16> = "ntdll.dll\u{0}".encode_utf16().collect();
        // SAFETY: the name is a NUL-terminated UTF-16 buffer outliving the
        // call. The handle comes back borrowed — `ntdll` is mapped into every
        // Windows process and never unloaded — so nothing is released here.
        let ntdll = unsafe { GetModuleHandleW(module.as_ptr()) };
        if ntdll.is_null() {
            return UNKNOWN.to_string();
        }
        // SAFETY: `ntdll` is a live module handle and the symbol name is a
        // NUL-terminated ASCII literal.
        let entry = unsafe { GetProcAddress(ntdll, c"RtlGetVersion".as_ptr().cast::<u8>()) };
        if entry.is_null() {
            return UNKNOWN.to_string();
        }
        // SAFETY: the pointer was resolved from `ntdll` under exactly this
        // name, and `RtlGetVersion` is documented with this signature.
        let rtl_get_version = unsafe { core::mem::transmute::<*mut c_void, RtlGetVersion>(entry) };
        let mut info = OsVersionInfoW {
            size: core::mem::size_of::<OsVersionInfoW>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            csd_version: [0u16; 128],
        };
        // SAFETY: `info` is a live local whose `size` field declares its own
        // length, which is how the call knows what it may write.
        if unsafe { rtl_get_version(&mut info) } != 0 {
            return UNKNOWN.to_string();
        }
        format!("{}.{}.{}", info.major, info.minor, info.build)
    }
}

#[cfg(not(any(windows, unix)))]
compile_error!(
    "std/sys has no OS version query for this target — widen the `os_version` \
     blocks in this module, the way `axle_runtime::os_thread` names its own \
     seam."
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_zero_returns_immediately() {
        // Non-positive durations must be a no-op so negative user
        // arguments don't panic inside `Duration::from_millis`.
        __axle_stdlib_sys_sleep(0);
        __axle_stdlib_sys_sleep(-5);
    }

    #[test]
    fn now_is_monotonic_across_two_calls() {
        let a = __axle_stdlib_sys_now();
        let b = __axle_stdlib_sys_now();
        assert!(b >= a);
    }

    #[test]
    fn nano_time_is_monotonic() {
        let a = __axle_stdlib_sys_nanoTime();
        let b = __axle_stdlib_sys_nanoTime();
        assert!(b >= a, "nanoTime regressed: {} -> {}", a, b);
    }

    /// The native reads the runtime's monotonic clock, not a second one.
    ///
    /// The discriminator is the **origin**: a clock anchored at process start
    /// and one anchored at boot both count nanoseconds and both run forwards,
    /// so only the distance between two readings taken back to back can tell
    /// them apart — it is the process's uptime, which is orders of magnitude
    /// past this bound by the time a test binary reaches here.
    #[test]
    fn test_nano_time_reads_the_runtime_clock_not_a_second_origin() {
        const CLOSE_ENOUGH_NANOS: i64 = 100_000_000;
        let native = __axle_stdlib_sys_nanoTime();
        let runtime = monotonic_nanos();
        assert!(
            (runtime - native).abs() < CLOSE_ENOUGH_NANOS,
            "nanoTime {native} vs the runtime clock's {runtime}: different origins"
        );
    }

    /// Same question for the wall clock: one implementation, one epoch.
    #[test]
    fn test_now_reads_the_runtime_wall_clock() {
        const CLOSE_ENOUGH_MILLIS: i64 = 100;
        let native = __axle_stdlib_sys_now();
        let runtime = wall_clock_millis();
        assert!(
            (runtime - native).abs() < CLOSE_ENOUGH_MILLIS,
            "now() answered {native} against the runtime clock's {runtime}"
        );
    }

    /// And the sleep actually waits, so the routing above cannot be satisfied
    /// by a shim that returns at once.
    #[test]
    fn test_sleep_waits_at_least_the_requested_time() {
        let before = __axle_stdlib_sys_now();
        __axle_stdlib_sys_sleep(30);
        let waited = __axle_stdlib_sys_now() - before;
        assert!(waited >= 25, "a 30 ms sleep waited {waited} ms");
    }

    /// The version seam answers the host it runs on, or nothing at all — never
    /// a placeholder, because the fallback is the Axle surface's to choose and
    /// a placeholder here would pre-empt it.
    #[test]
    fn test_os_version_raw_is_the_host_answer_or_empty() {
        let version = __axle_stdlib_sys_osVersionRaw();
        let text = version.as_str();
        assert!(
            text.is_empty() || text.chars().any(|c| c.is_ascii_digit()),
            "an OS version that says something says a number: {:?}",
            text
        );
    }

    #[test]
    fn test_properties_round_trip() {
        let absent = __axle_stdlib_sys_getProperty(AxleString::from_rust(
            "__axle.no.such.property".to_string(),
        ));
        assert!(absent.as_str().is_empty());
        __axle_stdlib_sys_setProperty(
            AxleString::from_rust("axle.test.property".to_string()),
            AxleString::from_rust("set".to_string()),
        );
        assert!(__axle_stdlib_sys_hasProperty(AxleString::from_rust(
            "axle.test.property".to_string()
        )));
        let read =
            __axle_stdlib_sys_getProperty(AxleString::from_rust("axle.test.property".to_string()));
        assert_eq!(read.as_str(), "set");
    }
}
