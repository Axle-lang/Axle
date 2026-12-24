//! The builtins the standard library is written with.
//!
//! A program reaches them through the function that wraps them, whose own doc
//! speaks. A reader who opens the library's source hovers the builtin itself.

use axle_common::abi::fn_name;

use super::Operation;

/// Describe the builtin named `name`; `None` for the print family, which the
/// library declares and documents, and for a word access.
pub(super) fn describe(name: &str) -> Option<Operation> {
    let (signature, description) = match name {
        fn_name::ABS => (
            "fn abs<T>(x: T) : T",
            "The absolute value of an integer. The smallest one has none and stays itself.",
        ),
        fn_name::HASH_KEY => (
            "fn hash_key<K>(key: K) : i64",
            "The hash of `key`, computed from its bytes for a `string` and from its value \
             otherwise. It changes from one run of the program to the next.",
        ),
        fn_name::COMPARE => (
            "fn compare<T>(a: T, b: T) : i32",
            "`-1`, `0` or `1` as `a` comes before, equals or comes after `b`. A NaN comes last.",
        ),
        fn_name::SORT_KEY => (
            "fn sortKey<T>(x: T) : i64",
            "An integer whose unsigned order is the order `compare` gives to the values.",
        ),
        fn_name::CTTZ_I32 => (
            "fn cttz_i32(x: i32) : i32",
            "The number of zero bits below the lowest set bit.",
        ),
        fn_name::CTTZ_I64 => (
            "fn cttz_i64(x: i64) : i64",
            "The number of zero bits below the lowest set bit.",
        ),
        fn_name::CTLZ_I32 => (
            "fn ctlz_i32(x: i32) : i32",
            "The number of zero bits above the highest set bit.",
        ),
        fn_name::CTLZ_I64 => (
            "fn ctlz_i64(x: i64) : i64",
            "The number of zero bits above the highest set bit.",
        ),
        fn_name::POPCNT_I32 => ("fn popcnt_i32(x: i32) : i32", "The number of set bits."),
        fn_name::POPCNT_I64 => ("fn popcnt_i64(x: i64) : i64", "The number of set bits."),
        fn_name::BITREVERSE_I64 => (
            "fn bitreverse_i64(x: i64) : i64",
            "The bits of `x` in reverse order.",
        ),
        fn_name::BSWAP_I32 => (
            "fn bswap_i32(x: i32) : i32",
            "The bytes of `x` in reverse order.",
        ),
        fn_name::BSWAP_I64 => (
            "fn bswap_i64(x: i64) : i64",
            "The bytes of `x` in reverse order.",
        ),
        fn_name::ROTL_I64 => (
            "fn rotl_i64(x: i64, n: i64) : i64",
            "`x` shifted left by `n` bits, the bits pushed out coming back on the right.",
        ),
        fn_name::ROTR_I64 => (
            "fn rotr_i64(x: i64, n: i64) : i64",
            "`x` shifted right by `n` bits, the bits pushed out coming back on the left.",
        ),
        fn_name::STRING_BYTE_AT => (
            "fn __string_byte_at(s: string, i: i64) : i32",
            "The byte of `s` at `i`. Nothing checks the index.",
        ),
        fn_name::STRING_WORD_AT => (
            "fn __string_word_at(s: string, i: i64) : i64",
            "The eight bytes of `s` from `i`, least significant first. Nothing checks the index.",
        ),
        fn_name::STRING_WORD32_AT => (
            "fn __string_word32_at(s: string, i: i64) : i64",
            "The four bytes of `s` from `i`, least significant first. Nothing checks the index.",
        ),
        fn_name::STRING_BYTE_LEN => (
            "string.byteLength : i64",
            "The length of the text in bytes. `length` counts characters.",
        ),
        fn_name::STRING_CLONE => (
            "fn __string_clone(s: string) : string",
            "A copy of `s` that belongs to whoever receives it.",
        ),
        _ => return None,
    };
    Some(Operation {
        signature: signature.to_string(),
        description: description.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::BuiltinId;
    use axle_hir_core::tables::builtins::{self, BUILTINS};

    use super::*;

    /// A builtin added to the table without a word here would show its internal
    /// name to whoever hovers it.
    #[test]
    fn test_describe_covers_every_builtin_the_library_does_not_declare() {
        for (index, spec) in BUILTINS.iter().enumerate() {
            let id = BuiltinId::new(index as u32);
            let answered_elsewhere =
                builtins::is_print_family(id) || builtins::word_intrinsic(id).is_some();
            assert_eq!(
                describe(spec.name).is_none(),
                answered_elsewhere,
                "{}",
                spec.name
            );
        }
    }
}
