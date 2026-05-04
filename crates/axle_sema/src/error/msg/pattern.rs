//! Tag strings carried by [`axle_hir::HirPattern::Unsupported`].
//!
//! These are not user-facing `SemanticError` diagnostics — they
//! are `&'static str` payloads attached to the HIR variant when
//! sema decides a pattern shape is structurally invalid or simply
//! not yet lowered by codegen. The codegen `match_expr` lowering
//! forwards them verbatim into a `CodegenError::Unsupported`
//! through `error::msg::match_arm_pattern_unsupported`.
//!
//! Centralised here so the wording is a single edit and so a grep
//! for the tag returns the producer site (sema) without false
//! positives in inline string literals scattered across
//! `convert_pattern`.

/// `null` pattern against a non-`Nullable<T>` scrutinee. Surfaced
/// as a typed E0001 first; the `HirPattern::Unsupported` payload
/// is a defence-in-depth tag in case the diagnostic is suppressed.
pub const NULL_ON_NON_NULLABLE: &str = "null pattern on non-nullable scrutinee";

/// Numeric literal patterns over `f32` / `f64` — codegen has no
/// `fcmp` lowering for arm matches yet.
pub const FLOAT_LITERAL: &str = "float literal pattern";

/// String literal patterns — codegen has no `strcmp` lowering yet.
pub const STRING_LITERAL: &str = "string literal pattern";

/// Anything else inside `Pattern::Literal(...)` that isn't a
/// recognised primitive literal.
pub const NON_LITERAL_EXPR: &str = "non-literal expression in pattern position";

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

/// `a | Binding(x) | b` — or-pattern branches can't introduce
/// bindings (would need every branch to bind the same set of
/// names with matching types; not in scope for the MVP).
pub const OR_BINDING: &str = "binding inside or-pattern";

/// Range pattern `lo..hi` whose lower bound has a non-numeric
/// type (or `HirType::Error` upstream).
pub const RANGE_LO_NOT_NUMERIC: &str = "range pattern lower bound is not numeric";

/// Range pattern `lo..hi` whose upper bound has a non-numeric
/// type (or `HirType::Error` upstream).
pub const RANGE_HI_NOT_NUMERIC: &str = "range pattern upper bound is not numeric";
