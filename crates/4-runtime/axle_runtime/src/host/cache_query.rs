//! Platform seam: the operating system's own report of the cache hierarchy.
//!
//! [`super::llc`] asks `cpuid` first, and `cpuid` is an x86 instruction. This
//! module is what answers everywhere else — it is the arm that makes the
//! gather prefetch's threshold readable on aarch64 and riscv rather than
//! silently unavailable there.
//!
//! One function per operating system, all with the signature
//! `fn() -> Option<i64>`, so the chain above never learns which one it called.
//! An OS with no arm here answers `None`, and the chain falls through to its
//! unknown sentinel — which is inert, not wrong.

/// Size in bytes of the deepest data-carrying cache the OS reports, or `None`
/// when it reports none.
#[cfg(target_os = "linux")]
pub(super) fn largest_cache_bytes() -> Option<i64> {
    /// The kernel numbers the boot CPU's cache directories from zero without
    /// gaps, so a missing one ends the walk; the bound only caps a hierarchy
    /// no machine has.
    const MAX_INDEX: u32 = 16;

    let mut best: Option<(u32, i64)> = None;
    for index in 0..MAX_INDEX {
        let dir = format!("/sys/devices/system/cpu/cpu0/cache/index{index}");
        let Some(level) = read_field(&dir, "level").and_then(|s| s.parse::<u32>().ok()) else {
            break;
        };
        // An instruction cache holds none of the data a gather is about to
        // miss on. A missing `type` is read as data-carrying: the directory
        // exists, so dropping it would lose a real cache over a missing label.
        if read_field(&dir, "type").as_deref() == Some("Instruction") {
            continue;
        }
        let Some(bytes) = read_field(&dir, "size").and_then(|s| parse_suffixed(&s)) else {
            continue;
        };
        let deeper = match best {
            None => true,
            Some((best_level, best_bytes)) => (level, bytes) > (best_level, best_bytes),
        };
        if deeper {
            best = Some((level, bytes));
        }
    }
    best.map(|(_, bytes)| bytes)
}

/// One sysfs attribute, trimmed. Absent or unreadable is `None` — this walk is
/// best-effort by construction, and an unreadable attribute is a cache the
/// caller simply does not learn about.
#[cfg(target_os = "linux")]
fn read_field(dir: &str, name: &str) -> Option<String> {
    std::fs::read_to_string(format!("{dir}/{name}"))
        .ok()
        .map(|s| s.trim().to_string())
}

/// Parse the kernel's size spelling — a decimal count with an optional binary
/// unit suffix, as in `32K` / `16M`.
#[cfg(target_os = "linux")]
fn parse_suffixed(text: &str) -> Option<i64> {
    let (digits, scale) = match text.as_bytes().last() {
        Some(b'K' | b'k') => (&text[..text.len() - 1], 1024),
        Some(b'M' | b'm') => (&text[..text.len() - 1], 1024 * 1024),
        Some(b'G' | b'g') => (&text[..text.len() - 1], 1024 * 1024 * 1024),
        _ => (text, 1),
    };
    digits
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(scale))
}

/// Size in bytes of the deepest data-carrying cache the OS reports, or `None`.
///
/// Darwin publishes one key per level and answers `0` for a level the part does
/// not have, so the deepest is found by asking downwards and taking the first
/// positive answer.
#[cfg(target_os = "macos")]
pub(super) fn largest_cache_bytes() -> Option<i64> {
    const KEYS: [&[u8]; 3] = [
        b"hw.l3cachesize\0",
        b"hw.l2cachesize\0",
        b"hw.l1dcachesize\0",
    ];
    KEYS.into_iter().find_map(sysctl_i64)
}

/// Read one `sysctl` key as an `i64`, or `None` when the key is absent or
/// answers with a non-size.
#[cfg(target_os = "macos")]
fn sysctl_i64(name: &[u8]) -> Option<i64> {
    let mut value: i64 = 0;
    let mut len = std::mem::size_of::<i64>();
    // SAFETY: `name` is a NUL-terminated byte-string literal; `value` and `len`
    // are a matched out-parameter pair sized by `size_of`; the new-value
    // pointer is null with length zero, which `sysctl` reads as "query only"
    // and never writes through.
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr().cast::<libc::c_char>(),
            std::ptr::from_mut(&mut value).cast::<libc::c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc == 0 && len == std::mem::size_of::<i64>() && value > 0 {
        Some(value)
    } else {
        None
    }
}

/// A cache the kernel describes, laid out as `CACHE_DESCRIPTOR`.
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct CacheDescriptor {
    level: u8,
    associativity: u8,
    line_size: u16,
    size: u32,
    cache_type: i32,
}

/// The union tail of `SYSTEM_LOGICAL_PROCESSOR_INFORMATION`. Only the cache arm
/// is read, and only on records whose relationship says it is the live one.
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
union InfoPayload {
    cache: CacheDescriptor,
    /// The union's declared width (`ULONGLONG Reserved[2]`), which is what
    /// gives the record its size and alignment.
    reserved: [u64; 2],
}

/// `SYSTEM_LOGICAL_PROCESSOR_INFORMATION`.
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessorInfo {
    processor_mask: usize,
    relationship: i32,
    payload: InfoPayload,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    /// Fills `buffer` with fixed-size records and writes the byte count to
    /// `returned_length`; returns zero on failure, including the deliberate
    /// failure that reports the required size.
    fn GetLogicalProcessorInformation(buffer: *mut ProcessorInfo, returned_length: *mut u32)
        -> i32;
}

/// Size in bytes of the deepest data-carrying cache the OS reports, or `None`.
///
/// The **non-`Ex`** query on purpose: its records are of fixed size, where
/// `GetLogicalProcessorInformationEx` returns a variable-stride stream that has
/// to be walked by an embedded length. The only thing the fixed form gives up
/// is visibility past processor group zero, and a cache *size* does not differ
/// between groups.
#[cfg(windows)]
pub(super) fn largest_cache_bytes() -> Option<i64> {
    /// `RelationCache` — the only record kind read here.
    const RELATION_CACHE: i32 = 2;
    /// `PROCESSOR_CACHE_TYPE`: unified and data carry what a gather misses on;
    /// instruction and trace do not.
    const CACHE_UNIFIED: i32 = 0;
    const CACHE_DATA: i32 = 2;

    let record_size = std::mem::size_of::<ProcessorInfo>();
    let mut needed: u32 = 0;
    // SAFETY: the documented sizing call — a null buffer with a zero length
    // writes only through `needed` and returns failure.
    let sized = unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut needed) };
    // A *success* here would mean the kernel accepted a null buffer, which its
    // contract does not allow; treat it as no answer rather than trusting it.
    if sized != 0 || needed == 0 {
        return None;
    }

    let count = needed as usize / record_size;
    if count == 0 {
        return None;
    }
    let mut records: Vec<ProcessorInfo> = Vec::with_capacity(count);
    let mut length = (count * record_size) as u32;
    // SAFETY: `records` has capacity for `count` records and `length` says so
    // in bytes, so the kernel writes inside the allocation.
    let filled = unsafe { GetLogicalProcessorInformation(records.as_mut_ptr(), &mut length) };
    if filled == 0 {
        return None;
    }
    let written = (length as usize / record_size).min(count);
    // SAFETY: the call above reported `length` bytes written, and `written`
    // clamps that to the capacity actually allocated, so exactly that many
    // records are initialised.
    unsafe { records.set_len(written) };

    let mut best: Option<(u8, i64)> = None;
    for record in &records {
        if record.relationship != RELATION_CACHE {
            continue;
        }
        // SAFETY: the relationship field is the kernel's own discriminant for
        // this union, and it names the cache arm.
        let cache = unsafe { record.payload.cache };
        if cache.cache_type != CACHE_UNIFIED && cache.cache_type != CACHE_DATA {
            continue;
        }
        let bytes = i64::from(cache.size);
        if bytes <= 0 {
            continue;
        }
        let deeper = match best {
            None => true,
            Some((best_level, best_bytes)) => (cache.level, bytes) > (best_level, best_bytes),
        };
        if deeper {
            best = Some((cache.level, bytes));
        }
    }
    best.map(|(_, bytes)| bytes)
}

/// An operating system with no arm above reports nothing, and the chain falls
/// through to its unknown sentinel.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn largest_cache_bytes() -> Option<i64> {
    None
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn test_parse_suffixed_reads_the_kernel_size_spelling() {
        assert_eq!(super::parse_suffixed("32K"), Some(32 * 1024));
        assert_eq!(super::parse_suffixed("16M"), Some(16 * 1024 * 1024));
        assert_eq!(super::parse_suffixed("512"), Some(512));
        assert_eq!(super::parse_suffixed("0K"), None, "zero is not a cache");
        assert_eq!(super::parse_suffixed("wide"), None);
        assert_eq!(super::parse_suffixed(""), None);
    }

    #[test]
    fn test_largest_cache_bytes_is_absent_or_positive() {
        // Whatever this host is, the query is total: it answers with a size or
        // with nothing, never with a figure the guard would misread.
        if let Some(bytes) = super::largest_cache_bytes() {
            assert!(bytes > 0, "reported a cache of {bytes} bytes");
        }
    }
}
