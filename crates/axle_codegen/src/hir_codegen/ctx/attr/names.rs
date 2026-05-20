//! LLVM attribute-name string constants.
//!
//! Every call to [`super::api::add_fn_enum`] / [`super::api::add_param_enum`]
//! / [`super::api::add_return_enum`] looks up its kind id by name —
//! `Attribute::get_named_enum_kind_id("nonnull")` etc. Centralising the
//! literal names here means a typo fails to compile rather than
//! silently producing `kind == 0` and skipping the attach.
//!
//! The constants mirror the LLVM IR attribute spelling — that's the
//! identifier `Attribute::get_named_enum_kind_id` accepts. Keep them
//! grouped by the LLVM-level position the attribute targets (function
//! / parameter / return / both).

// ── Function-position enum attributes ────────────────────────────────────────
pub const FN_NOUNWIND: &str = "nounwind";
pub const FN_NORETURN: &str = "noreturn";
pub const FN_NOFREE: &str = "nofree";
pub const FN_NOSYNC: &str = "nosync";
pub const FN_WILLRETURN: &str = "willreturn";
pub const FN_MUSTPROGRESS: &str = "mustprogress";
pub const FN_READNONE: &str = "readnone";
pub const FN_READONLY: &str = "readonly";
pub const FN_WRITEONLY: &str = "writeonly";
pub const FN_INLINEHINT: &str = "inlinehint";
pub const FN_ALWAYSINLINE: &str = "alwaysinline";
/// Hint to LLVM that the function is rarely executed — typically
/// the throw / panic / abort path. Drives cold-path block layout
/// (off the hot icache line) and discourages inlining.
pub const FN_COLD: &str = "cold";

// ── Parameter-position enum attributes ───────────────────────────────────────
pub const PARAM_NONNULL: &str = "nonnull";
pub const PARAM_NOUNDEF: &str = "noundef";
pub const PARAM_NOALIAS: &str = "noalias";
pub const PARAM_DEREFERENCEABLE: &str = "dereferenceable";

// ── Return-position enum attributes ──────────────────────────────────────────
pub const RET_NOALIAS: &str = "noalias";
