//! Labels of string concatenation and the inlined string clone.

// ── String ───────────────────────────────────────────────────────────────────
pub const LL_STR_CONCAT: &str = "str.concat";
/// Variadic string-concat (`axle_string_concat_n`): the `[N x ptr]` parts
/// array alloca and the runtime call producing the joined owned string.
pub const LL_STR_CONCAT_N_PARTS: &str = "str.concat.parts";
pub const LL_STR_CONCAT_N_CALL: &str = "str.concat.n";
// ── String clone (the container element acquisition) ─────────────────────────
// The inlined copy: header read, `malloc`, `memcpy`, NUL. `LL_STR_CLONE_CALL`
// names the cold fallback to `axle_string_clone`, which owns the OOM contract.
pub const LL_STR_CLONE_HDR_BB: &str = "str.clone.hdr";
pub const LL_STR_CLONE_HDR: &str = "str.clone.hdr.ptr";
pub const LL_STR_CLONE_RAW: &str = "str.clone.hdr.raw";
pub const LL_STR_CLONE_LEN: &str = "str.clone.len";
pub const LL_STR_CLONE_FITS: &str = "str.clone.fits";
pub const LL_STR_CLONE_TOTAL: &str = "str.clone.total";
pub const LL_STR_CLONE_BASE: &str = "str.clone.base";
/// `src != null` — the OOM-sentinel guard on the source.
pub const LL_STR_CLONE_GOT: &str = "str.clone.got";
/// `malloc(…) != null` — distinct from [`LL_STR_CLONE_GOT`] on purpose: two
/// guards sharing one label make LLVM rename the second, which leaves the IR
/// guard asserting on a name that moves with the module.
pub const LL_STR_CLONE_ALLOCATED: &str = "str.clone.allocated";
pub const LL_STR_CLONE_DATA: &str = "str.clone.data";
pub const LL_STR_CLONE_END: &str = "str.clone.end";
pub const LL_STR_CLONE_FAST_BB: &str = "str.clone.fast";
pub const LL_STR_CLONE_COPY_BB: &str = "str.clone.copy";
pub const LL_STR_CLONE_SLOW_BB: &str = "str.clone.slow";
pub const LL_STR_CLONE_DONE_BB: &str = "str.clone.done";
pub const LL_STR_CLONE_PHI: &str = "str.clone.ptr";
/// The cold `axle_string_clone` fallback call — reached when the payload
/// exceeds [`axle_common::limits::STRING_MAX_PAYLOAD_BYTES`] or `malloc`
/// returns null, so the runtime raises rather than codegen faulting.
pub const LL_STR_CLONE_CALL: &str = "str.clone";
