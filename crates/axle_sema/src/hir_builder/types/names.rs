//! Pure type-name analysis used by the `AxleType` → `HirType`
//! resolver: SIMD vector-name parsing and builtin generic-wrapper
//! recognition. No `LowerCtx` / diagnostics — these inspect the name
//! and arity only.

use axle_ast::types::AxleType;
use axle_hir::naming::{FUTURE_TYPE_NAME, SHARED_TYPE_NAME, TASK_TYPE_NAME, WEAK_TYPE_NAME};
use axle_hir::HirType;

/// Parse a SIMD vector type name (`<scalar>x<lanes>`) into its
/// `HirType::Vec` shape. Returns `None` for any other name.
///
/// Recognised scalars: `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`,
/// `u64`, `f32`, `f64`. The `u*` lanes carry the same bit type as their
/// signed counterpart with `signed = false`, selecting the unsigned
/// LLVM op where it differs (`umax` / `udiv` / …). Total bit-width must
/// be 64, 128, 256, or 512.
pub(crate) fn parse_simd_vec_name(name: &str) -> Option<HirType> {
    let (scalar_str, lanes_str) = name.rsplit_once('x')?;
    let lanes: u32 = lanes_str.parse().ok()?;
    if lanes == 0 {
        return None;
    }
    // `elem` is the bit type; `signed` records the source spelling.
    let (elem, scalar_bits, signed) = match scalar_str {
        "i8" => (HirType::I8, 8u32, true),
        "i16" => (HirType::I16, 16, true),
        "i32" => (HirType::I32, 32, true),
        "i64" => (HirType::I64, 64, true),
        "u8" => (HirType::I8, 8, false),
        "u16" => (HirType::I16, 16, false),
        "u32" => (HirType::I32, 32, false),
        "u64" => (HirType::I64, 64, false),
        "f32" => (HirType::F32, 32, true),
        "f64" => (HirType::F64, 64, true),
        _ => return None,
    };
    let total_bits = scalar_bits.checked_mul(lanes)?;
    if !matches!(total_bits, 64 | 128 | 256 | 512) {
        return None;
    }
    Some(HirType::Vec {
        elem: Box::new(elem),
        lanes,
        signed,
    })
}

/// If `name<generic_args>` spells a builtin single-arg generic
/// wrapper (`Task<T>`, `Future<T>`, `Shared<T>`), return a
/// reference to the inner type argument. Returns `None` for user types
/// or malformed arities.
pub(super) fn builtin_generic_wrapper<'a>(
    name: &str,
    generic_args: &'a [AxleType],
) -> Option<&'a AxleType> {
    match (name, generic_args) {
        (n, [inner])
            if n == TASK_TYPE_NAME
                || n == FUTURE_TYPE_NAME
                || n == SHARED_TYPE_NAME
                || n == WEAK_TYPE_NAME =>
        {
            Some(inner)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simd_vec_name_unsigned_is_unsigned_bit_type() {
        // `u8x16` → 16 lanes of the 8-bit type, unsigned spelling.
        let got = parse_simd_vec_name("u8x16").expect("u8x16 is a valid 128-bit vector");
        assert_eq!(
            got,
            HirType::Vec {
                elem: Box::new(HirType::I8),
                lanes: 16,
                signed: false,
            }
        );
    }

    #[test]
    fn test_parse_simd_vec_name_signed_spelling_is_signed() {
        let got = parse_simd_vec_name("i32x4").expect("i32x4 is a valid 128-bit vector");
        assert_eq!(
            got,
            HirType::Vec {
                elem: Box::new(HirType::I32),
                lanes: 4,
                signed: true,
            }
        );
    }

    #[test]
    fn test_parse_simd_vec_name_off_total_bits_rejected() {
        // 8 × 3 = 24 bits — not one of 64/128/256/512.
        assert_eq!(parse_simd_vec_name("i8x3"), None);
    }

    #[test]
    fn test_parse_simd_vec_name_zero_lanes_rejected() {
        assert_eq!(parse_simd_vec_name("i32x0"), None);
    }

    #[test]
    fn test_parse_simd_vec_name_non_vector_rejected() {
        assert_eq!(parse_simd_vec_name("Foo"), None);
        assert_eq!(parse_simd_vec_name("i128x2"), None);
    }

    #[test]
    fn test_builtin_generic_wrapper_single_arg_recognised() {
        let inner = AxleType::I32;
        let args = [inner.clone()];
        assert!(builtin_generic_wrapper(TASK_TYPE_NAME, &args).is_some());
        assert!(builtin_generic_wrapper(FUTURE_TYPE_NAME, &args).is_some());
        assert!(builtin_generic_wrapper(SHARED_TYPE_NAME, &args).is_some());
        assert!(builtin_generic_wrapper(WEAK_TYPE_NAME, &args).is_some());
    }

    #[test]
    fn test_builtin_generic_wrapper_wrong_arity_rejected() {
        let two = [AxleType::I32, AxleType::I32];
        assert!(builtin_generic_wrapper(TASK_TYPE_NAME, &two).is_none());
        let none: [AxleType; 0] = [];
        assert!(builtin_generic_wrapper(TASK_TYPE_NAME, &none).is_none());
    }

    #[test]
    fn test_builtin_generic_wrapper_user_type_rejected() {
        let args = [AxleType::I32];
        assert!(builtin_generic_wrapper("MyBox", &args).is_none());
    }
}
