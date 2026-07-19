//! Built-in property surface — the compiler-known `.property` reads that are
//! neither a user field nor a method: `arr.length`, `string.length`.
//!
//! The **single source of truth** for the "is this member a built-in
//! property, and how does it lower?" decision, shared by sema's member-access
//! lowering (`hir_builder::…::access`) and the LSP's member completion —
//! exactly the role [`super::primitive_methods`] plays for methods. Keeping it
//! a declarative table (not an inline `if field == "length"` buried in the
//! lowering path) means one place lists every property that exists and how
//! each one lowers; adding one is a table entry, not a new special case.

use crate::HirType;
use axle_common::abi::stdlib_text as sym;

/// How a resolved built-in property lowers.
pub enum PropertyLowering {
    /// Element count of an indexable (`arr.length`): the `i64` intrinsic
    /// [`crate::HirExprKind::ArrayLen`] — a static size for `T[N]`, a header
    /// load for a dynamic `T[]`.
    ArrayLen,
    /// A stdlib free-function call on the receiver, returning `ret`.
    /// `string.length` → the codepoint count via `STRING_LENGTH`, an `i32`
    /// (the runtime owns the string layout, so the count is a stdlib call,
    /// not an intrinsic).
    StdlibCall { symbol: &'static str, ret: HirType },
}

/// Every built-in property name the compiler knows — the enumeration domain
/// for [`builtin_properties_for`]. Grows with the table.
const BUILTIN_PROPERTY_NAMES: &[&str] = &["length"];

/// Resolve `field` as a built-in property on a receiver of type `ty`, or
/// `None` when `field` is not a compiler-known property of that type — the
/// caller then falls through to user-field / method resolution.
pub fn builtin_property(field: &str, ty: &HirType) -> Option<PropertyLowering> {
    match field {
        "length" => length_property(ty),
        _ => None,
    }
}

/// The built-in property names applicable to a receiver of type `ty` — the
/// enumeration counterpart of [`builtin_property`], read by LSP member
/// completion so `.length` surfaces after a `string` / array receiver (the
/// same SSOT sema resolves against).
pub fn builtin_properties_for(ty: &HirType) -> Vec<&'static str> {
    BUILTIN_PROPERTY_NAMES
        .iter()
        .copied()
        .filter(|name| builtin_property(name, ty).is_some())
        .collect()
}

/// `length` — the element count of any indexable (array or heap buffer) as an
/// `i64` intrinsic, or a `string`'s codepoint count as an `i32` stdlib call. A
/// raw `ptr<T>` carries no length header, so it is excluded (the caller then
/// surfaces the field-lookup error).
fn length_property(ty: &HirType) -> Option<PropertyLowering> {
    if matches!(ty, HirType::String) {
        return Some(PropertyLowering::StdlibCall {
            symbol: sym::STRING_LENGTH,
            ret: HirType::I32,
        });
    }
    if ty.peel_indexable().is_some() && !matches!(ty, HirType::Ptr(_)) {
        return Some(PropertyLowering::ArrayLen);
    }
    None
}
