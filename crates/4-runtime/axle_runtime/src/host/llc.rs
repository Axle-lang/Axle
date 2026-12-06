//! Last-level cache size of the host, in bytes.
//!
//! # Why the runtime is asked
//!
//! `hir_passes::gather_prefetch` mints a cache hint ahead of a scattered read,
//! and codegen guards the hint with `table_bytes >= __axle_llc_bytes()`. That
//! guard is not a refinement — it decides the sign of the whole feature. On the
//! shape the pass recognises, a hint pays above the last-level cache and costs
//! by a comparable margin below it, so a threshold baked into the compiler
//! would be one development box written into the language. The figure is asked
//! of the machine executing the program, the way `target-cpu` is.
//!
//! # The chain, and which way its last step is conservative
//!
//! Four sources, first plausible answer wins:
//!
//! 1. [`runtime_env::LLC_BYTES_ENV`] — so a host nothing else can read may
//!    still be told, and so a test can drive both sides of the guard without
//!    depending on the cache of the machine it runs on.
//! 2. `cpuid`, which answers on x86_64 under every operating system.
//! 3. The operating system's own cache report ([`super::cache_query`]) — the
//!    arm that covers the architectures `cpuid` does not exist on.
//! 4. [`UNKNOWN`].
//!
//! [`UNKNOWN`] is `i64::MAX`, so `table_bytes >= llc` is false for every table
//! and no hint is ever emitted. **It is conservative against the
//! regression below the cache, and forfeits the gain above it**: a host whose
//! cache cannot be read gets no hint at all.
//! The opposite sentinel — `0`, meaning hint everything — would be
//! conservative in name and a regression in fact: a prefetch issued below the
//! last-level cache spends bandwidth it cannot recover.

use core::sync::atomic::{AtomicI64, Ordering};

use axle_common::abi::runtime_env;

use super::cache_query;
#[cfg(target_arch = "x86_64")]
use super::largest_cache::LargestCache;
use crate::os_env;

/// "The size of this host's last-level cache could not be established."
///
/// Deliberately the largest representable size rather than zero — see the
/// module header for which failure each direction opens.
const UNKNOWN: i64 = i64::MAX;

/// The probed size, cached for the life of the process. `0` is "not probed
/// yet" — never an answer, since [`probe`] accepts only a strictly positive
/// figure and falls back to [`UNKNOWN`].
///
/// A plain atomic rather than a `OnceLock`: `std`'s once-cell reaches the
/// futex `Once`, which is a link edge every compiled program follows (see
/// [`crate::os_env`]). Two threads racing here both walk the chain and both
/// store the same figure — the chain reads the environment and the CPU, and
/// writes neither, so a duplicated probe costs a `cpuid` and can produce no
/// second answer.
static LLC_BYTES: AtomicI64 = AtomicI64::new(0);

/// Size in bytes of the host's last-level data-carrying cache, or [`UNKNOWN`].
///
/// Codegen calls this **once per function**, from the entry block, and reuses
/// the answer at every prefetch site in the body — so no loop carries the call.
/// The `memory(inaccessiblemem)` declaration it rides under is honest about what
/// a *caller* can observe: the answer is fixed for the life of the process, and the cache
/// behind it is not reachable from the program.
#[no_mangle]
pub extern "C" fn __axle_llc_bytes() -> i64 {
    let cached = LLC_BYTES.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let bytes = probe();
    LLC_BYTES.store(bytes, Ordering::Relaxed);
    bytes
}

/// Force the figure to be cached, so no later reader queries the environment.
///
/// Called from [`crate::os_thread::spawn`] before a second thread exists; the
/// reason is in [`crate::os_env`]'s header. It also pays the `cpuid` and
/// operating-system halves of the probe there rather than at the first
/// prefetch site — once per process, on the thread that is about to create
/// another one.
pub(crate) fn prime() {
    let _ = __axle_llc_bytes();
}

/// Walk the chain. Only a strictly positive answer is accepted from any
/// source: zero is what every one of them reports for "I have no figure", and
/// treating it as a size would hint on every table in the program.
///
/// Every source is a read — the environment, `cpuid`, the operating system's
/// cache report — so the walk is repeatable and two threads that both take it
/// reach the same figure. That is what lets the cache above be a plain atomic
/// instead of a once-cell.
fn probe() -> i64 {
    // The filter sits on each source rather than on the chain's result. On the
    // result it would only ever see the *first* source that answered, so a
    // non-positive figure from `cpuid` — a wrapped product from a nonsense
    // cache descriptor is the way that arrives — would suppress the operating
    // system's answer instead of falling through to it.
    let positive = |f: fn() -> Option<i64>| f().filter(|n| *n > 0);
    positive(from_env)
        .or_else(|| positive(from_cpuid))
        .or_else(|| positive(cache_query::largest_cache_bytes))
        .unwrap_or(UNKNOWN)
}

/// The [`runtime_env::LLC_BYTES_ENV`] override as the environment cache holds
/// it: the positive figure, or `0` for "no usable override".
static OVERRIDE: os_env::Cached = os_env::Cached::new();

/// The [`runtime_env::LLC_BYTES_ENV`] override, when it is set to a positive
/// integer. It wins over every probe: it is the answer for a host none of them
/// can read, and the lever a test uses to put the guard on either side of its
/// threshold deliberately.
fn from_env() -> Option<i64> {
    let held = OVERRIDE.decoded(runtime_env::LLC_BYTES_ENV, |raw| {
        parse_override(raw)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0)
    });
    i64::try_from(held).ok().filter(|n| *n > 0)
}

/// What the override means, apart from where it is read.
///
/// Split from [`from_env`] so the four cases below can be tested without
/// writing to the process environment: `set_var` races every other thread that
/// reads one, and a test binary runs its tests on several — including tests in
/// this module that call [`__axle_llc_bytes`], which reads exactly this
/// variable.
///
/// An unset, unparsable or non-positive value is *ignored*, not fatal: this is
/// a tuning knob on a program that was already going to run, and refusing to
/// start over a typo in it would be a worse failure than the one it prevents.
fn parse_override(raw: Option<&str>) -> Option<i64> {
    raw?.trim().parse::<i64>().ok().filter(|n| *n > 0)
}

/// Largest data-or-unified cache the deterministic cache-parameter leaves
/// report, in bytes.
///
/// The Intel and AMD cache leaves publish the **same** register layout — Intel
/// and AMD spell the leaf differently and describe it identically — so one
/// decoder serves both, and the only per-vendor part is which leaf exists.
#[cfg(target_arch = "x86_64")]
fn from_cpuid() -> Option<i64> {
    use std::arch::x86_64::__cpuid;

    /// Highest basic leaf the CPU supports is reported by this leaf.
    const LEAF_BASIC_RANGE: u32 = 0;
    /// Intel's deterministic cache-parameter leaf.
    const LEAF_INTEL_CACHE: u32 = 4;
    /// Highest extended leaf the CPU supports is reported by this leaf.
    const LEAF_EXTENDED_RANGE: u32 = 0x8000_0000;
    /// Extended feature bits, among them [`ECX_TOPOEXT`].
    const LEAF_EXTENDED_FEATURES: u32 = 0x8000_0001;
    /// AMD's deterministic cache-parameter leaf, same register layout as
    /// [`LEAF_INTEL_CACHE`].
    const LEAF_AMD_CACHE: u32 = 0x8000_001D;
    /// [`LEAF_AMD_CACHE`] is defined only on a CPU advertising topology
    /// extensions; read without the bit it returns whatever the leaf below it
    /// happens to hold.
    const ECX_TOPOEXT: u32 = 1 << 22;

    // The basic-range query is architecturally present on every x86_64 — its
    // whole purpose is reporting which other leaves are.
    let max_basic = __cpuid(LEAF_BASIC_RANGE).eax;
    if max_basic >= LEAF_INTEL_CACHE {
        if let Some(bytes) = cache_leaf_largest(LEAF_INTEL_CACHE) {
            return Some(bytes);
        }
    }

    // The extended-range query is likewise architecturally present. A CPU
    // with no extended leaves answers with a value below 0x80000000, which
    // the comparison below rejects before any extended leaf is read.
    let max_ext = __cpuid(LEAF_EXTENDED_RANGE).eax;
    if max_ext < LEAF_AMD_CACHE {
        return None;
    }
    // The feature leaf is inside the range just established.
    let topo_ext = __cpuid(LEAF_EXTENDED_FEATURES).ecx & ECX_TOPOEXT != 0;
    if !topo_ext {
        return None;
    }
    cache_leaf_largest(LEAF_AMD_CACHE)
}

/// Enumerate one deterministic cache-parameter leaf and return the size of its
/// deepest data-carrying cache.
///
#[cfg(target_arch = "x86_64")]
fn cache_leaf_largest(leaf: u32) -> Option<i64> {
    use std::arch::x86_64::__cpuid_count;

    /// The enumeration ends at a null cache type. The bound is here so that a
    /// leaf which never reports one cannot spin.
    const MAX_SUBLEAVES: u32 = 16;
    /// Cache type 0 ends the enumeration; 2 is an instruction cache, which
    /// holds none of the data a gather is about to miss on.
    const TYPE_NULL: u32 = 0;
    const TYPE_INSTRUCTION: u32 = 2;

    let mut largest = LargestCache::default();
    for subleaf in 0..MAX_SUBLEAVES {
        // The caller established that `leaf` is within the range this CPU
        // reports supporting, and an out-of-range sub-leaf of an in-range
        // leaf reports the null type rather than faulting.
        let regs = __cpuid_count(leaf, subleaf);
        let kind = regs.eax & 0x1f;
        if kind == TYPE_NULL {
            break;
        }
        if kind == TYPE_INSTRUCTION {
            continue;
        }
        let level = (regs.eax >> 5) & 0x7;
        let line_bytes = i64::from(regs.ebx & 0xfff) + 1;
        let partitions = i64::from((regs.ebx >> 12) & 0x3ff) + 1;
        let ways = i64::from((regs.ebx >> 22) & 0x3ff) + 1;
        let sets = i64::from(regs.ecx) + 1;
        // Checked, not because a real part reports these sizes, but because the
        // four factors are attacker-shaped kernel data reaching an `extern "C"`
        // frame declared `nounwind`: an overflow panic here would unwind across
        // it. A descriptor whose product does not fit is no cache size.
        let Some(bytes) = line_bytes
            .checked_mul(partitions)
            .and_then(|n| n.checked_mul(ways))
            .and_then(|n| n.checked_mul(sets))
        else {
            continue;
        };
        largest.consider(level, bytes);
    }
    largest.bytes()
}

/// `cpuid` is an x86 instruction, so everywhere else the chain moves straight
/// on to the operating system.
#[cfg(not(target_arch = "x86_64"))]
fn from_cpuid() -> Option<i64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_probe_returns_a_positive_size_or_the_unknown_sentinel() {
        let bytes = __axle_llc_bytes();
        assert!(
            bytes == UNKNOWN || bytes > 0,
            "a size of {bytes} is neither a cache nor the unknown sentinel"
        );
    }

    #[test]
    fn test_llc_bytes_is_stable_across_calls() {
        assert_eq!(__axle_llc_bytes(), __axle_llc_bytes());
    }

    // The override is cached after its first read, so the cases are driven
    // through `parse_override`, which takes the raw value and touches no
    // process-wide state.
    #[test]
    fn test_env_override_accepts_a_positive_integer_and_ignores_the_rest() {
        assert_eq!(
            parse_override(Some(" 4194304 ")),
            Some(4 * 1024 * 1024),
            "a padded integer parses"
        );
        assert_eq!(
            parse_override(Some("not a size")),
            None,
            "an unparsable value is ignored, not fatal"
        );
        assert_eq!(
            parse_override(Some("0")),
            None,
            "zero is 'no figure', never a cache size"
        );
        assert_eq!(
            parse_override(Some("-8")),
            None,
            "a negative size is not a size"
        );
        assert_eq!(parse_override(None), None, "unset is the ordinary case");
    }

    #[test]
    fn test_env_override_is_asked_of_the_environment_once() {
        let first = from_env();
        assert_eq!(first, from_env(), "the cached override must not change");
        assert!(
            OVERRIDE.is_filled(),
            "the first read must leave a cached answer behind"
        );
    }

    #[test]
    fn test_unknown_sentinel_suppresses_every_hint() {
        // The guard codegen emits is `table_bytes >= llc`. The sentinel's whole
        // job is to make that false for a table no machine could hold, so the
        // feature is inert rather than wrong on a host it cannot read.
        let biggest_table_imaginable: i64 = 1 << 62;
        assert!(biggest_table_imaginable < UNKNOWN);
    }
}
