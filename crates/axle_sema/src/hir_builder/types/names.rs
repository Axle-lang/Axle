//! Pure type-name analysis used by the `AxleType` → `HirType`
//! resolver: SIMD vector-name parsing and builtin generic-wrapper
//! recognition. No `LowerCtx` / diagnostics — these inspect the name
//! and arity only.

use axle_ast::types::AxleType;
use axle_hir::naming::{
    ASYNC_FUTURE_TYPE_NAME, FUTURE_TYPE_NAME, SHARED_TYPE_NAME, WEAK_TYPE_NAME,
};
use axle_hir::HirType;

/// Parse a SIMD vector type name (`<scalar>x<lanes>`) into its
/// `HirType::Vec` shape. Returns `None` for any other name.
///
/// Recognised scalars: `i8`, `i16`, `i32`, `i64`, `f32`, `f64`.
/// Total bit-width must be 64, 128, 256, or 512.
pub(crate) fn parse_simd_vec_name(name: &str) -> Option<HirType> {
    let (scalar_str, lanes_str) = name.rsplit_once('x')?;
    let lanes: u32 = lanes_str.parse().ok()?;
    if lanes == 0 {
        return None;
    }
    let (elem, scalar_bits) = match scalar_str {
        "i8" => (HirType::I8, 8u32),
        "i16" => (HirType::I16, 16),
        "i32" => (HirType::I32, 32),
        "i64" => (HirType::I64, 64),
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
/// wrapper (`Future<T>`, `AsyncFuture<T>`, `Shared<T>`), return a
/// reference to the inner type argument. Returns `None` for user types
/// or malformed arities.
pub(super) fn builtin_generic_wrapper<'a>(
    name: &str,
    generic_args: &'a [AxleType],
) -> Option<&'a AxleType> {
    match (name, generic_args) {
        (n, [inner])
            if n == FUTURE_TYPE_NAME
                || n == ASYNC_FUTURE_TYPE_NAME
                || n == SHARED_TYPE_NAME
                || n == WEAK_TYPE_NAME =>
        {
            Some(inner)
        }
        _ => None,
    }
}
