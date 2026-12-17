//! Environment variables a compiled program's runtime reads at start-up.
//!
//! The runtime reads them, and something on the other side sets them: a
//! benchmark harness, the profiling driver, an integration test. Both sides
//! name the variable from here, so a rename moves every reader and every
//! setter at once instead of leaving one of them setting a variable nothing
//! reads — a failure that reports nothing, because an unset tuning knob is
//! indistinguishable from an ignored one.
//!
//! The compiler's own overrides (the staticlib paths) are in
//! [`super::libraries`]; this module holds only what the produced binary reads.

/// Replaces the carrier count the runtime would otherwise derive from the
/// host's CPU threads. Read once per process by the runtime's CPU probe; set
/// by a benchmark weighing one pool width against another on the same machine.
pub const CARRIERS_ENV: &str = "AXLE_CARRIERS";

/// Where a profiling build writes its call-tree dump at exit. Read once by the
/// runtime's profile writer; set by the driver that ran the instrumented
/// binary and will read the dump back.
pub const PROFILE_OUT_ENV: &str = "AXLE_PROFILE_OUT";

/// Names the event a Windows supervisor sets to ask a profiled run to write its
/// dump and stop. Read once by the runtime's profile writer; set by the driver
/// that supervises the run. Unix asks with `SIGINT` instead and needs no name.
pub const PROFILE_STOP_ENV: &str = "AXLE_PROFILE_STOP";

/// Replaces the last-level cache size, in bytes, that the runtime would
/// otherwise probe for the prefetch guard. Read once per process by the
/// runtime's cache probe; set by a test putting the guard on either side of its
/// threshold, or by a user on a host no probe can read.
pub const LLC_BYTES_ENV: &str = "AXLE_LLC_BYTES";

/// Caps the CPU level `__axle_simd_init` records, as the ordinal
/// `limits::SIMD_CPU_LEVEL_V3` reads (`0` baseline … `3` v4). It can only lower
/// the probed level, never raise it, so it cannot make a program run an
/// instruction its host lacks: a test sets it to `1` to run the compiled-level
/// copy of every multi-versioned function on a host that would take the v3 one.
pub const SIMD_LEVEL_ENV: &str = "AXLE_SIMD_LEVEL";

/// Mirrors every native throw on stderr when set, whatever its value. Read once
/// per process by the runtime's throw diagnostics; set by whoever is debugging
/// a program whose caught exceptions would otherwise pass unseen.
pub const VERBOSE_ENV: &str = "AXLE_VERBOSE";
