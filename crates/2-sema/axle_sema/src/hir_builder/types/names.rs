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
/// unsigned lane type, selecting the unsigned
/// LLVM op where it differs (`umax` / `udiv` / …). Total bit-width must
/// be 64, 128, 256, or 512.
pub(crate) fn parse_simd_vec_name(name: &str) -> Option<HirType> {
    let (scalar_str, lanes_str) = name.rsplit_once('x')?;
    let lanes: u32 = lanes_str.parse().ok()?;
    if lanes == 0 {
        return None;
    }
    // The lane spelling is the lane type — `u8x16` is sixteen `u8`s, not
    // sixteen `i8`s under an unsigned flag.
    let (elem, scalar_bits) = match scalar_str {
        "i8" => (HirType::I8, 8u32),
        "i16" => (HirType::I16, 16),
        "i32" => (HirType::I32, 32),
        "i64" => (HirType::I64, 64),
        "u8" => (HirType::U8, 8),
        "u16" => (HirType::U16, 16),
        "u32" => (HirType::U32, 32),
        "u64" => (HirType::U64, 64),
        "f32" => (HirType::F32, 32),
        "f64" => (HirType::F64, 64),
        _ => return None,
    };
    let total_bits = scalar_bits.checked_mul(lanes)?;
    if !matches!(total_bits, 64 | 128 | 256 | 512) {
        return None;
    }
    Some(HirType::Vec {
        elem: Box::new(elem),
        lanes,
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
    use axle_hir::VectorElem;
    use axle_hir::VectorShape;

    use super::*;

    #[test]
    fn test_parse_simd_vec_name_unsigned_lane_is_an_unsigned_type() {
        // `u8x16` is sixteen `u8`s. Sixteen `i8`s carrying an `unsigned` flag
        // is the same lane spelled twice, and the sugar path spells it the
        // other way — two unequal types that both render `u8x16`.
        let got = parse_simd_vec_name("u8x16").expect("u8x16 is a valid 128-bit vector");
        assert_eq!(
            got,
            HirType::Vec {
                elem: Box::new(HirType::U8),
                lanes: 16,
            }
        );
    }

    /// The two spellings of the same vector must produce the *same* type.
    /// `u8x16` reaches sema either as a name (here) or through the parser's
    /// SIMD sugar, and the divergence between them was invisible: both render
    /// `u8x16`, so the mismatch surfaced as `declared u8x16, initializer is
    /// u8x16`.
    #[test]
    fn test_parse_simd_vec_name_agrees_with_the_shape_constructor() {
        for (name, elem) in [
            ("u8x16", VectorElem::U8),
            ("i8x16", VectorElem::I8),
            ("u32x4", VectorElem::U32),
            ("i32x4", VectorElem::I32),
            ("f64x2", VectorElem::F64),
        ] {
            let by_name = parse_simd_vec_name(name).expect("a valid 128-bit vector");
            let lanes = 128 / elem.bits();
            let by_shape = VectorShape::new(elem, lanes).vec();
            assert_eq!(by_name, by_shape, "the two paths for `{name}` disagree");
        }
    }

    /// And the unsigned vector must not equal its signed twin — the whole
    /// point of the lane type carrying signedness.
    #[test]
    fn test_parse_simd_vec_name_unsigned_differs_from_its_signed_twin() {
        assert_ne!(
            parse_simd_vec_name("u8x16"),
            parse_simd_vec_name("i8x16"),
            "`u8x16` and `i8x16` are different types"
        );
        assert_ne!(
            parse_simd_vec_name("u32x4"),
            parse_simd_vec_name("i32x4"),
            "`u32x4` and `i32x4` are different types"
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
