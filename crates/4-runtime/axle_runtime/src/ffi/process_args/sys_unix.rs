//! The unix half of [`super`]: where each flavour keeps its command line.
//!
//! Two sources, and a refusal rather than a guess where there is neither.
//! Linux (and every kernel with a `procfs`) publishes the vector as
//! NUL-separated bytes in `/proc/self/cmdline`. Darwin publishes it through
//! `_NSGetArgc` / `_NSGetArgv`, which are libSystem entry points every process
//! links. A unix with neither answers nothing — the same shape
//! `fs_shims::current_exe` already takes, and for the same reason: a fallback
//! on a guessed program name lies more than it helps.

/// The command line, `argv[0]` first, or empty when this flavour has no
/// source for it.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn capture() -> Vec<String> {
    match read_cmdline() {
        Some(raw) => split_nul(&raw),
        None => Vec::new(),
    }
}

/// `/proc/self/cmdline`, NUL-terminated for libc.
#[cfg(any(target_os = "linux", target_os = "android"))]
const CMDLINE_PATH: &[u8] = b"/proc/self/cmdline\0";

/// How much of the file is read per `read` call. A buffer capacity, not a
/// bound on the command line: the loop below reads until the file ends.
#[cfg(any(target_os = "linux", target_os = "android"))]
const READ_CHUNK_BYTES: usize = 4096;

/// How many times a `read` that failed is retried before the capture gives up.
///
/// A signal delivered mid-read returns `-1` with `EINTR` and has consumed
/// nothing, so retrying is the correct response and a bounded count is what
/// keeps a genuinely broken descriptor from spinning. Reading `errno` to tell
/// the two apart needs a per-flavour entry point this seam does not otherwise
/// require, and the bound answers both cases the same way.
#[cfg(any(target_os = "linux", target_os = "android"))]
const READ_RETRIES: u32 = 8;

/// The whole of `/proc/self/cmdline`, or `None` when it cannot be read.
///
/// Read through libc rather than `std::fs`, for the reason [`super`]'s header
/// gives — the same shape `host::cache_query` already uses for sysfs.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn read_cmdline() -> Option<Vec<u8>> {
    // SAFETY: `CMDLINE_PATH` is a NUL-terminated byte-string literal, and
    // `O_RDONLY` opens nothing the caller can be harmed by. The descriptor is
    // either valid or -1.
    let fd = unsafe { libc::open(CMDLINE_PATH.as_ptr().cast(), libc::O_RDONLY) };
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    let mut retries = READ_RETRIES;
    loop {
        // SAFETY: `fd` is open and `chunk` is a live buffer of its stated
        // length.
        let read = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if read == 0 {
            break;
        }
        if read < 0 {
            if retries == 0 {
                break;
            }
            retries -= 1;
            continue;
        }
        let Ok(len) = usize::try_from(read) else {
            break;
        };
        let Some(bytes) = chunk.get(..len) else {
            break;
        };
        out.extend_from_slice(bytes);
    }
    // SAFETY: `fd` was opened above and is not used after this.
    unsafe { libc::close(fd) };
    Some(out)
}

/// Split the NUL-separated block into arguments.
///
/// The terminator after the last argument is stripped once, so an empty
/// argument in the middle or at the end (`prog "" x`, `--name ""`) is kept, as
/// the Windows splitter keeps one.
///
/// An argument that is not UTF-8 is dropped rather than replaced: a mangled
/// argument would be matched against a flag name and could be acted on, where
/// an absent one simply is not found.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn split_nul(raw: &[u8]) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    let body = raw.strip_suffix(&[0u8]).unwrap_or(raw);
    body.split(|byte| *byte == 0)
        .filter_map(|part| core::str::from_utf8(part).ok())
        .map(str::to_owned)
        .collect()
}

/// The command line, `argv[0]` first, from the entry points libSystem exports
/// for exactly this.
#[cfg(target_os = "macos")]
pub(super) fn capture() -> Vec<String> {
    use core::ffi::{c_char, c_int};

    extern "C" {
        fn _NSGetArgc() -> *mut c_int;
        fn _NSGetArgv() -> *mut *mut *mut c_char;
    }

    // SAFETY: both entry points return pointers to libSystem's own statics,
    // written before `main` runs and never reallocated. Null is not a
    // documented result, and is treated as "no answer" rather than
    // dereferenced.
    let (argc, argv) = unsafe { (_NSGetArgc(), _NSGetArgv()) };
    if argc.is_null() || argv.is_null() {
        return Vec::new();
    }
    // SAFETY: the two pointers above are non-null and point at initialised
    // statics.
    let (count, vector) = unsafe { (*argc, *argv) };
    if vector.is_null() {
        return Vec::new();
    }
    let Ok(count) = usize::try_from(count) else {
        return Vec::new();
    };

    let mut args = Vec::with_capacity(count);
    for index in 0..count {
        // SAFETY: `vector` holds `count` pointers, per the `argc` beside it.
        let entry = unsafe { *vector.add(index) };
        if entry.is_null() {
            break;
        }
        // SAFETY: each entry is a NUL-terminated string owned by libSystem
        // and live for the process.
        let bytes = unsafe { core::ffi::CStr::from_ptr(entry) }.to_bytes();
        // Dropped rather than replaced when it is not UTF-8; see `split_nul`.
        if let Ok(text) = core::str::from_utf8(bytes) {
            args.push(text.to_owned());
        }
    }
    args
}

/// A unix with neither a `procfs` nor Darwin's entry points has no source for
/// the command line, and says so.
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
pub(super) fn capture() -> Vec<String> {
    Vec::new()
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::*;

    /// The block `procfs` publishes ends with a terminator, so a naive split
    /// yields a trailing empty argument that is not one.
    #[test]
    fn test_split_nul_drops_the_terminator_and_keeps_the_arguments() {
        assert_eq!(
            split_nul(b"prog\0--flag\0value\0"),
            ["prog", "--flag", "value"]
        );
        assert_eq!(split_nul(b"prog"), ["prog"]);
        assert!(split_nul(b"").is_empty());
        // The terminator is stripped once: what stays is two empty arguments.
        assert_eq!(split_nul(b"\0\0"), ["", ""]);
        assert_eq!(split_nul(b"prog\0\0x\0"), ["prog", "", "x"]);
    }

    /// An argument that is not UTF-8 is dropped, not replaced — a mangled one
    /// would still match a flag name.
    #[test]
    fn test_split_nul_drops_a_non_utf8_argument() {
        assert_eq!(split_nul(b"prog\0\xff\xfe\0--flag\0"), ["prog", "--flag"]);
    }
}
