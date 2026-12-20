//! Tag strings carried by [`axle_hir::pattern::HirPattern::Unsupported`].
//!
//! These are not user-facing `SemanticError` diagnostics — they
//! are `&'static str` payloads attached to the HIR variant when
//! sema decides a pattern shape is structurally invalid or simply
//! not lowered by codegen. The codegen `match_expr` lowering
//! forwards them verbatim into a `CodegenError::Unsupported`
//! through `error::msg::match_arm_pattern_unsupported`.
//!
//! Centralised here so the wording is a single edit and so a grep
//! for the tag returns the producer site (sema) without false
//! positives in inline string literals scattered across
//! `convert_pattern`.

/// `null` pattern against a scrutinee that is not `T | null`. Surfaced
/// as a typed E0001 first; the `HirPattern::Unsupported` payload
/// is a defence-in-depth tag in case the diagnostic is suppressed.
pub const NULL_ON_NON_NULLABLE: &str = "null pattern on non-nullable scrutinee";

/// A float literal arm: codegen has no `fcmp` lowering for arm matches.
pub const FLOAT_LITERAL: &str = "a float literal";

/// The kind of an integer literal arm, as the mismatch diagnostic names it.
pub const INT_LITERAL_KIND: &str = "an integer literal";

/// The kind of a `char` literal arm, as the mismatch diagnostic names it.
pub const CHAR_LITERAL_KIND: &str = "a `char` literal";

/// The kind of a `bool` literal arm, as the mismatch diagnostic names it.
pub const BOOL_LITERAL_KIND: &str = "a `bool` literal";

/// String literal pattern against a scrutinee that is neither
/// `string` nor `string | null`. Surfaced as a typed E0001 first;
/// the `HirPattern::Unsupported` payload is a defence-in-depth tag
/// in case the diagnostic is suppressed.
pub const STRING_ON_NON_STRING: &str = "string literal pattern on non-string scrutinee";

/// Anything else inside `Pattern::Literal(...)` that isn't a
/// recognised primitive literal.
pub const NON_LITERAL_EXPR: &str = "an expression that is not a literal";

/// `lo..hi` against a scrutinee that does not lower to an integer.
/// Surfaced as a typed E0001 first; the `HirPattern::Unsupported`
/// payload is a defence-in-depth tag in case the diagnostic is
/// suppressed.
pub const RANGE_ON_NON_INTEGER: &str = "range pattern on non-integer scrutinee";

/// `Variant { name, bindings }` patterns — gated on tagged enums.
pub const VARIANT: &str = "variant destructuring pattern";

/// `Class { … }` whose name doesn't resolve through the IdTable.
pub const STRUCT_UNKNOWN_TYPE: &str = "struct pattern with unknown type";

/// `Class { … }` against a scrutinee whose underlying class id
/// doesn't match the pattern's class id.
pub const STRUCT_TYPE_MISMATCH: &str = "struct pattern type mismatch";

/// `Class { unknown_field: … }` — the field name doesn't exist
/// on the resolved class.
pub const STRUCT_UNKNOWN_FIELD: &str = "struct pattern with unknown field";

/// `Class { field: … }` against a value-type scrutinee, which has no address
/// for the pattern to read its fields through. Surfaced as a typed E0776
/// first; the `Unsupported` payload is a defence-in-depth tag in case the
/// diagnostic is suppressed.
pub const STRUCT_SCRUTINEE_IS_A_VALUE: &str = "struct pattern over a value scrutinee";

/// `a | Binding(x) | b` — or-pattern branches can't introduce
/// bindings (would need every branch to bind the same set of
/// names with matching types; not in scope for the MVP).
pub const OR_BINDING: &str = "binding inside or-pattern";

/// Range pattern `lo..hi` whose lower bound has a type the range
/// cannot order — neither numeric nor `char`.
pub const RANGE_LO_NOT_ORDERED: &str = "range pattern lower bound is not an ordered scalar";

/// Range pattern `lo..hi` whose upper bound has a type the range
/// cannot order — neither numeric nor `char`.
pub const RANGE_HI_NOT_ORDERED: &str = "range pattern upper bound is not an ordered scalar";

/// Range pattern `lo..hi` mixing a `char` bound with a numeric one
/// (`'a'..9`). Both lower to `i32`, so only sema can see it.
pub const RANGE_BOUNDS_MIXED: &str = "range pattern mixes a char bound with a numeric bound";
