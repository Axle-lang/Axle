//! Built-in property surface — the compiler-known `.property` reads that are
//! neither a user field nor a method: `arr.length`, `string.length`,
//! `string.byteLength`.
//!
//! The **single source of truth** for the "is this member a built-in
//! property, and how does it lower?" decision, shared by sema's member-access
//! lowering (`hir_builder::…::access`) and the LSP's member completion —
//! exactly the role [`super::primitive_methods`] plays for methods. Keeping it
//! a declarative table (not an inline `if field == "length"` buried in the
//! lowering path) means one place lists every property that exists and how
//! each one lowers; adding one is a table entry, not a new special case.

use axle_common::abi::{fn_name as builtin_sym, stdlib_text as sym};

use crate::ty::HirType;

/// How a resolved built-in property lowers.
pub enum PropertyLowering {
    /// Element count of an indexable (`arr.length`): the `i64` intrinsic
    /// `HirExprKind::ArrayLen` — a static size for `T[N]`, a header
    /// load for a dynamic `T[]`.
    ArrayLen,
    /// A stdlib free-function call on the receiver, returning `ret`.
    /// `string.length` → the codepoint count via `STRING_LENGTH`, an `i32`
    /// (the runtime owns the string layout, so the count is a stdlib call,
    /// not an intrinsic).
    StdlibCall { symbol: &'static str, ret: HirType },
    /// A compiler builtin on the receiver, returning `ret`.
    ///
    /// Distinct from [`Self::StdlibCall`] because the two namespaces are
    /// disjoint and neither resolves the other's names: a builtin has no
    /// `HirFunction` to look up, and `axle_codegen`'s builtin dispatcher
    /// intercepts it by id and lowers it without emitting a call at all.
    /// `string.byteLength` is a header read, so paying a call to reach it
    /// would cost more than the answer.
    Builtin { name: &'static str, ret: HirType },
    /// The code point of a `char` (`c.code`): the same 32 bits read as a `u32`,
    /// so the read emits nothing.
    CodePoint,
}

/// Every built-in property name the compiler knows — the enumeration domain
/// for [`builtin_properties_for`]. Grows with the table.
const BUILTIN_PROPERTY_NAMES: &[&str] = &["length", "byteLength", "code"];

/// Resolve `field` as a built-in property on a receiver of type `ty`, or
/// `None` when `field` is not a compiler-known property of that type — the
/// caller then falls through to user-field / method resolution.
pub fn builtin_property(field: &str, ty: &HirType) -> Option<PropertyLowering> {
    match field {
        "length" => length_property(ty),
        "byteLength" => byte_length_property(ty),
        "code" => code_property(ty),
        _ => None,
    }
}

/// `code` — a `char`'s code point. `char` only: an integer has no code point,
/// and the inverse (`char::from(n)`) is a conversion that can refuse.
fn code_property(ty: &HirType) -> Option<PropertyLowering> {
    matches!(ty, HirType::Char).then_some(PropertyLowering::CodePoint)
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

/// `length` — the element count of an array as an `i64` intrinsic, or a
/// `string`'s codepoint count as an `i32` stdlib call.
///
/// The receiver must be an array *type* — `T[N]` or `T[]`, including behind a
/// pointer wrapper ([`HirType::peel_array`]) — and not merely something an
/// index expression accepts. The two differ by exactly the population this
/// property is unsound for: a pointer to **one** object (`new Cell()`,
/// `share new Cell()`, a collection handle) is indexable, carries no
/// `[capacity|length]` header, and answered `.length` by loading the eight
/// bytes that live below it. A raw `ptr<T>` is excluded for the same reason,
/// and needs no separate test — it is not an array behind a wrapper either.
/// The caller then surfaces the ordinary field-lookup error.
fn length_property(ty: &HirType) -> Option<PropertyLowering> {
    if matches!(ty, HirType::String) {
        return Some(PropertyLowering::StdlibCall {
            symbol: sym::STRING_LENGTH,
            ret: HirType::I32,
        });
    }
    if ty.peel_array().is_some() {
        return Some(PropertyLowering::ArrayLen);
    }
    None
}

/// `byteLength` — a `string`'s length in octets, as an `i64`.
///
/// The bound of a `byteAt` walk. [`length_property`] counts **codepoints**, so
/// on text that is not pure ASCII it is the wrong bound and stops short by the
/// number of multi-byte characters. This is the right bound, and the only one
/// a user program can name: the builtin behind it is `__`-prefixed and refused
/// by E0002, and `strByteLen` is an internal libc binding. Without it the
/// standard library holds both spellings and user code neither, which makes
/// `byteAt` an
/// accessor shipped without its length.
///
/// `string` only. An array's byte size is its element count times a stride this
/// property would have to guess at, and a `T[]` already answers `length`.
fn byte_length_property(ty: &HirType) -> Option<PropertyLowering> {
    matches!(ty, HirType::String).then(|| PropertyLowering::Builtin {
        name: builtin_sym::STRING_BYTE_LEN,
        ret: HirType::I64,
    })
}

#[cfg(test)]
mod tests {
    use super::{builtin_properties_for, builtin_property, PropertyLowering};
    use crate::ids::TypeId;
    use crate::ty::{ArraySize, HirType};

    fn array_of(elem: HirType, size: ArraySize) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size,
        }
    }

    fn is_array_len(ty: &HirType) -> bool {
        matches!(
            builtin_property("length", ty),
            Some(PropertyLowering::ArrayLen)
        )
    }

    #[test]
    fn test_length_property_array_types_lower_to_array_len() {
        assert!(is_array_len(&array_of(HirType::I32, ArraySize::Dynamic)));
        assert!(is_array_len(&array_of(HirType::I32, ArraySize::Static(4))));
    }

    /// A pointer to a buffer keeps its length: the wrapper says how the buffer
    /// is owned, the `Array` under it says it is a run of elements.
    #[test]
    fn test_length_property_wrapped_array_lowers_to_array_len() {
        let buffer = array_of(HirType::I32, ArraySize::Dynamic);
        assert!(is_array_len(&HirType::HeapOwned(Box::new(buffer.clone()))));
        assert!(is_array_len(&HirType::HeapShared(Box::new(buffer.clone()))));
        assert!(is_array_len(&HirType::Nullable(Box::new(buffer))));
    }

    /// The one this rule exists for: a pointer to a single object is indexable
    /// and has no header, so answering `.length` read the eight bytes below the
    /// object. It must not resolve at all.
    #[test]
    fn test_length_property_single_heap_object_is_not_a_property() {
        let cell = HirType::User(TypeId::new(7));
        assert!(builtin_property("length", &HirType::HeapOwned(Box::new(cell.clone()))).is_none());
        assert!(builtin_property("length", &HirType::HeapShared(Box::new(cell.clone()))).is_none());
        assert!(builtin_property("length", &HirType::HeapWeak(Box::new(cell))).is_none());
    }

    /// A raw `ptr<T>` carries no header either, and is refused by the same
    /// rule rather than by a test of its own.
    #[test]
    fn test_length_property_raw_pointer_is_not_a_property() {
        let raw = HirType::Ptr(Some(Box::new(HirType::I8)));
        assert!(builtin_property("length", &raw).is_none());
    }

    #[test]
    fn test_builtin_property_string_length_is_a_stdlib_call() {
        assert!(matches!(
            builtin_property("length", &HirType::String),
            Some(PropertyLowering::StdlibCall { ret, .. }) if ret == HirType::I32
        ));
    }

    #[test]
    fn test_builtin_property_unknown_name_is_not_a_property() {
        let arr = array_of(HirType::I32, ArraySize::Dynamic);
        assert!(builtin_property("size", &arr).is_none());
    }

    /// The two length properties of a `string` answer different questions —
    /// characters and bytes — so they must lower to different calls and both
    /// must resolve.
    #[test]
    fn test_builtin_property_string_byte_length_is_a_builtin_call() {
        assert!(matches!(
            builtin_property("byteLength", &HirType::String),
            Some(PropertyLowering::Builtin { ret, .. }) if ret == HirType::I64
        ));
    }

    /// An array's byte size is its count times a stride this table would have
    /// to guess at, so the property does not exist there.
    #[test]
    fn test_builtin_property_byte_length_is_not_an_array_property() {
        let arr = array_of(HirType::I32, ArraySize::Dynamic);
        assert!(builtin_property("byteLength", &arr).is_none());
    }

    /// Completion enumerates exactly what resolution accepts — the two read
    /// the same table, so a receiver with no length offers none, and a
    /// `string` offers both of the ones it answers.
    #[test]
    fn test_builtin_properties_for_matches_resolution() {
        let arr = array_of(HirType::I32, ArraySize::Dynamic);
        assert_eq!(builtin_properties_for(&arr), vec!["length"]);
        assert_eq!(
            builtin_properties_for(&HirType::String),
            vec!["length", "byteLength"]
        );
        assert_eq!(builtin_properties_for(&HirType::Char), vec!["code"]);
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7))));
        assert!(builtin_properties_for(&object).is_empty());
    }
}
