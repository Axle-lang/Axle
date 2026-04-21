use axle_ast::AxleType;

/// Type name constants for normalization
const TYPE_NAME_STRING: &str = "String";
const TYPE_NAME_BOOLEAN: &str = "boolean";

/// Type checker for semantic analysis
///
/// Provides type compatibility checks, numeric type promotion,
/// and type display formatting
pub struct TypeChecker;

impl TypeChecker {
    pub fn normalize(ty: &AxleType) -> AxleType {
        match ty {
            AxleType::Named { name, generic_args }
                if name == TYPE_NAME_STRING && generic_args.is_empty() =>
            {
                AxleType::String
            }
            AxleType::Named { name, generic_args }
                if name == TYPE_NAME_BOOLEAN && generic_args.is_empty() =>
            {
                AxleType::Boolean
            }
            other => other.clone(),
        }
    }

    pub fn is_assignable(target: &AxleType, source: &AxleType) -> bool {
        let target = Self::normalize(target);
        let source = Self::normalize(source);

        if target == source {
            return true;
        }
        // Inferred type accepts anything (type inference)
        if matches!(target, AxleType::Inferred) {
            return true;
        }
        // Anything can be assigned to an inferred target (bidirectional inference)
        if matches!(source, AxleType::Inferred) {
            return true;
        }
        // `null` literal — no contextual target — surfaces as
        // `Nullable<Inferred>`. Accept it against any target the
        // way a null reference does in Java / Dart: a valid value
        // for any reference-ish slot. Unblocks stub method bodies
        // like `return null;` that appear in collections.axle.
        if let AxleType::Nullable(inner) = &source {
            if matches!(inner.as_ref(), AxleType::Inferred) {
                return true;
            }
        }
        match (&target, &source) {
            // Signed integer promotion (narrower to wider)
            (AxleType::I16, AxleType::I8) => true,
            (AxleType::I32, AxleType::I8) => true,
            (AxleType::I32, AxleType::I16) => true,
            (AxleType::I64, AxleType::I8) => true,
            (AxleType::I64, AxleType::I16) => true,
            (AxleType::I64, AxleType::I32) => true,
            // Float promotion
            (AxleType::F64, AxleType::F32) => true,
            (AxleType::Nullable(t), s) => t.as_ref() == s,
            // Pointer types: recursively check inner types
            (AxleType::Pointer(target_inner), AxleType::Pointer(source_inner)) => {
                Self::is_assignable(target_inner, source_inner)
            }
            // Class types: Named can accept Pointer(Named) with same name (classes are implicit pointers)
            (
                AxleType::Named {
                    name: target_name,
                    ..
                },
                AxleType::Pointer(source_inner),
            ) => {
                if let AxleType::Named {
                    name: source_name,
                    ..
                } = source_inner.as_ref()
                {
                    target_name == source_name
                } else {
                    false
                }
            }
            // Array types: ignore size difference
            (
                AxleType::Array {
                    element_type: target_elem,
                    ..
                },
                AxleType::Array {
                    element_type: source_elem,
                    ..
                },
            ) => Self::is_assignable(target_elem, source_elem),
            _ => false,
        }
    }

    /// Check if type is numeric (i8, i16, i32, i64, u8, u16, u32, u64, f32, f64).
    ///
    /// Delegates to [`AxleType::is_numeric`] — single source of truth in axle_ast.
    /// Any change to numeric type membership in axle_ast will cascade here automatically.
    pub fn is_numeric(ty: &AxleType) -> bool {
        ty.is_numeric()
    }

    /// Check if type is an integer (signed or unsigned).
    ///
    /// Delegates to [`AxleType::is_integer`] — single source of truth in axle_ast.
    /// Any change to integer type membership in axle_ast will cascade here automatically.
    pub fn is_integer(ty: &AxleType) -> bool {
        ty.is_integer()
    }

    /// Check if type can be used in ordered comparisons (<, >, <=, >=)
    pub fn is_ordered(ty: &AxleType) -> bool {
        Self::is_numeric(ty) || matches!(ty, AxleType::Char | AxleType::String)
    }

    /// Check if two types can be compared with == or !=
    pub fn are_comparable(left: &AxleType, right: &AxleType) -> bool {
        let left = Self::normalize(left);
        let right = Self::normalize(right);

        if left == right {
            return true;
        }
        // Allow Inferred (unresolved) types to compare with anything
        if matches!(left, AxleType::Inferred) || matches!(right, AxleType::Inferred) {
            return true;
        }
        // Allow null literal (Nullable(Inferred)) comparison with any type
        let is_null_literal = |t: &AxleType| {
            matches!(t, AxleType::Nullable(inner) if matches!(inner.as_ref(), AxleType::Inferred))
        };
        if is_null_literal(&left) || is_null_literal(&right) {
            return true;
        }
        if Self::is_numeric(&left) && Self::is_numeric(&right) {
            return true;
        }
        // Strings are comparable with strings
        if matches!(left, AxleType::String) && matches!(right, AxleType::String) {
            return true;
        }
        false
    }

    /// Promote two numeric types to their common type
    /// Returns the wider type based on rank (e.g., f64 > i64 > i32 > i16 > i8)
    pub fn promote_numeric(left: &AxleType, right: &AxleType) -> AxleType {
        let left_rank = Self::type_rank(left);
        let right_rank = Self::type_rank(right);
        if left_rank >= right_rank {
            left.clone()
        } else {
            right.clone()
        }
    }

    /// Get numeric rank for promotion (called only after is_numeric check).
    ///
    /// Used internally by [`promote_numeric`].
    ///
    /// # Precondition
    /// Callers must guard with [`is_numeric`] before calling this function.
    /// Non-numeric types return rank 0, which causes `promote_numeric` to
    /// prefer the other operand — this is a defined fallback, not undefined
    /// behaviour, but callers must not rely on it for correctness.
    ///
    /// [`promote_numeric`]: TypeChecker::promote_numeric
    /// [`is_numeric`]: TypeChecker::is_numeric
    fn type_rank(ty: &AxleType) -> u8 {
        match ty {
            // Axle low-level: i8 < i16 < i32 < i64 < f32 < f64
            AxleType::I8 => 1,
            AxleType::I16 => 2,
            AxleType::I32 => 3,
            AxleType::I64 => 4,
            AxleType::F32 => 5,
            AxleType::F64 => 6,
            // Non-numeric types have rank 0 (should not be passed here)
            // Caller must guard with is_numeric()
            AxleType::Boolean => 0,
            AxleType::Char => 0,
            AxleType::String => 0,
            AxleType::Void => 0,
            AxleType::Pointer(_) => 0,
            AxleType::Array { .. } => 0,
            AxleType::Nullable(_) => 0,
            AxleType::Named { .. } => 0,
            AxleType::Tuple(_) => 0,
            AxleType::Future(_) => 0,
            AxleType::AsyncFuture(_) => 0,
            AxleType::Range(_) => 0,
            AxleType::Inferred => 0,
            AxleType::Function { .. } => 0,
            AxleType::Error => 0,
        }
    }

    /// Check if a type can be explicitly cast to another type
    pub fn can_cast(from: &AxleType, to: &AxleType) -> bool {
        if from == to {
            return true;
        }
        if Self::is_numeric(from) && Self::is_numeric(to) {
            return true;
        }
        if matches!(from, AxleType::Pointer(_)) && matches!(to, AxleType::Pointer(_)) {
            return true;
        }
        false
    }

    /// Check if type is nullable (wrapped in Nullable())
    pub fn is_nullable(ty: &AxleType) -> bool {
        matches!(ty, AxleType::Nullable(_))
    }

    /// Get the inner type from a nullable type, if any
    pub fn unwrap_nullable(ty: &AxleType) -> Option<&AxleType> {
        match ty {
            AxleType::Nullable(inner) => Some(inner),
            _ => None,
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_numeric() {
        assert!(TypeChecker::is_numeric(&AxleType::I32));
    }

    #[test]
    fn test_is_assignable() {
        assert!(TypeChecker::is_assignable(&AxleType::I32, &AxleType::I32));
    }
}
