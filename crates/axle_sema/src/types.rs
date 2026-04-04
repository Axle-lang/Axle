use axle_ast::AxleType;

/// Type checker for semantic analysis
///
/// Provides type compatibility checks, numeric type promotion,
/// and type display formatting
pub struct TypeChecker;

impl TypeChecker {
    /// Normalize type aliases (e.g., String -> StringType, boolean -> Bool)
    pub fn normalize(ty: &AxleType) -> AxleType {
        match ty {
            AxleType::Named { name, generic_args }
                if name == "String" && generic_args.is_empty() =>
            {
                AxleType::StringType
            }
            AxleType::Named { name, generic_args }
                if name == "boolean" && generic_args.is_empty() =>
            {
                AxleType::Bool
            }
            other => other.clone(),
        }
    }

    /// Check if source type can be assigned to target type
    ///
    /// Returns true if:
    /// - Types are identical
    /// - Either type is Inferred (for bidirectional type inference)
    /// - Source is a subtype of target (numeric promotion, etc.)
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
        match (&target, &source) {
            (AxleType::I16, AxleType::I8) => true,
            (AxleType::I32, AxleType::I8) => true,
            (AxleType::I32, AxleType::I16) => true,
            (AxleType::I64, AxleType::I8) => true,
            (AxleType::I64, AxleType::I16) => true,
            (AxleType::I64, AxleType::I32) => true,
            (AxleType::U16, AxleType::U8) => true,
            (AxleType::U32, AxleType::U8) => true,
            (AxleType::U32, AxleType::U16) => true,
            (AxleType::U64, AxleType::U8) => true,
            (AxleType::U64, AxleType::U16) => true,
            (AxleType::U64, AxleType::U32) => true,
            (AxleType::F64, AxleType::F32) => true,
            (AxleType::Nullable(t), s) => t.as_ref() == s,
            // Pointer types: recursively check inner types
            (AxleType::Pointer(target_inner), AxleType::Pointer(source_inner)) => {
                Self::is_assignable(target_inner, source_inner)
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

    /// Check if type is numeric (i8, i16, i32, i64, u8, u16, u32, u64, f32, f64)
    pub fn is_numeric(ty: &AxleType) -> bool {
        matches!(
            ty,
            AxleType::I8
                | AxleType::I16
                | AxleType::I32
                | AxleType::I64
                | AxleType::U8
                | AxleType::U16
                | AxleType::U32
                | AxleType::U64
                | AxleType::F32
                | AxleType::F64
        )
    }

    /// Check if type is an integer (signed or unsigned)
    pub fn is_integer(ty: &AxleType) -> bool {
        matches!(
            ty,
            AxleType::I8
                | AxleType::I16
                | AxleType::I32
                | AxleType::I64
                | AxleType::U8
                | AxleType::U16
                | AxleType::U32
                | AxleType::U64
        )
    }

    /// Check if type can be used in ordered comparisons (<, >, <=, >=)
    pub fn is_ordered(ty: &AxleType) -> bool {
        Self::is_numeric(ty) || matches!(ty, AxleType::Char | AxleType::StringType)
    }

    /// Check if two types can be compared with == or !=
    pub fn are_comparable(left: &AxleType, right: &AxleType) -> bool {
        let left = Self::normalize(left);
        let right = Self::normalize(right);

        if left == right {
            return true;
        }
        if Self::is_numeric(&left) && Self::is_numeric(&right) {
            return true;
        }
        // Strings are comparable with strings
        if matches!(left, AxleType::StringType) && matches!(right, AxleType::StringType) {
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
            AxleType::I8 => 1,
            AxleType::I16 => 2,
            AxleType::I32 => 3,
            AxleType::I64 => 4,
            AxleType::U8 => 1,
            AxleType::U16 => 2,
            AxleType::U32 => 3,
            AxleType::U64 => 4,
            AxleType::F32 => 5,
            AxleType::F64 => 6,
            // Non-numeric types have rank 0 (should not be passed here)
            // Caller must guard with is_numeric()
            AxleType::Bool => 0,
            AxleType::Char => 0,
            AxleType::StringType => 0,
            AxleType::Void => 0,
            AxleType::Pointer(_) => 0,
            AxleType::Array { .. } => 0,
            AxleType::Nullable(_) => 0,
            AxleType::Named { .. } => 0,
            AxleType::Tuple(_) => 0,
            AxleType::Future(_) => 0,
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

    /// Format a type as a human-readable string for diagnostics
    pub fn type_display(ty: &AxleType) -> String {
        match ty {
            AxleType::I8 => "i8".to_string(),
            AxleType::I16 => "i16".to_string(),
            AxleType::I32 => "i32".to_string(),
            AxleType::I64 => "i64".to_string(),
            AxleType::U8 => "u8".to_string(),
            AxleType::U16 => "u16".to_string(),
            AxleType::U32 => "u32".to_string(),
            AxleType::U64 => "u64".to_string(),
            AxleType::F32 => "f32".to_string(),
            AxleType::F64 => "f64".to_string(),
            AxleType::Bool => "bool".to_string(),
            AxleType::Char => "char".to_string(),
            AxleType::StringType => "string".to_string(),
            AxleType::Void => "void".to_string(),
            AxleType::Pointer(inner) => format!("ptr<{}>", Self::type_display(inner)),
            AxleType::Array { element_type, size } => {
                if let Some(s) = size {
                    format!("{}[{}]", Self::type_display(element_type), s)
                } else {
                    format!("{}[]", Self::type_display(element_type))
                }
            }
            AxleType::Nullable(inner) => format!("{} | null", Self::type_display(inner)),
            AxleType::Named { name, generic_args } => {
                if generic_args.is_empty() {
                    name.clone()
                } else {
                    let args = generic_args
                        .iter()
                        .map(Self::type_display)
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{}<{}>", name, args)
                }
            }
            AxleType::Tuple(types) => {
                let items = types
                    .iter()
                    .map(Self::type_display)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({})", items)
            }
            AxleType::Future(inner) => format!("Future<{}>", Self::type_display(inner)),
            AxleType::Inferred => "?".to_string(),
            AxleType::Function { .. } => "function".to_string(),
            AxleType::Error => "error".to_string(),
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
