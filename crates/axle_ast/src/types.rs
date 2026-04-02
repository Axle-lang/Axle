/// Representation of an Axle type in the AST.
/// At this stage, types are NOT yet resolved (no type-checking).
#[derive(Debug, Clone, PartialEq)]
pub enum AxleType {
    // === Primitives ===
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Bool,
    Char,
    StringType, // "string" (not String to avoid Rust conflict)
    Void,

    // === Compound ===
    /// Pointer: ptr<T>
    Pointer(Box<AxleType>),

    /// Array: T[size]
    Array {
        element_type: Box<AxleType>,
        size: Option<u64>, // None = dynamic size
    },

    /// Nullable: T | null
    Nullable(Box<AxleType>),

    /// Tuple: (T1, T2, ...)
    Tuple(Vec<AxleType>),

    /// Named type (struct, class, interface, enum, type alias)
    /// Resolved later by axle_sema
    Named {
        name: String,
        generic_args: Vec<AxleType>,
    },

    /// Future<T> — return type of spawn
    Future(Box<AxleType>),

    /// Function type: fn(T1, T2) : R
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
    },

    /// Unknown type (to be inferred) — used when var without explicit type
    Inferred,

    /// Error type — placeholder when parser detects type error
    Error,
}

impl AxleType {
    pub fn is_void(&self) -> bool {
        matches!(self, AxleType::Void)
    }

    pub fn is_primitive(&self) -> bool {
        matches!(
            self,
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
                | AxleType::Bool
                | AxleType::Char
                | AxleType::StringType
        )
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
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

    pub fn is_integer(&self) -> bool {
        matches!(
            self,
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

    pub fn is_float(&self) -> bool {
        matches!(self, AxleType::F32 | AxleType::F64)
    }

    pub fn is_future(&self) -> bool {
        matches!(self, AxleType::Future(_))
    }

    pub fn unwrap_future(&self) -> Option<&AxleType> {
        match self {
            AxleType::Future(inner) => Some(inner),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_void() {
        assert!(AxleType::Void.is_void());
        assert!(!AxleType::I32.is_void());
    }

    #[test]
    fn test_is_primitive() {
        assert!(AxleType::I32.is_primitive());
        assert!(AxleType::Bool.is_primitive());
        assert!(AxleType::StringType.is_primitive());
        assert!(!AxleType::Pointer(Box::new(AxleType::I32)).is_primitive());
    }

    #[test]
    fn test_is_numeric() {
        assert!(AxleType::I32.is_numeric());
        assert!(AxleType::F64.is_numeric());
        assert!(!AxleType::Bool.is_numeric());
    }

    #[test]
    fn test_is_integer() {
        assert!(AxleType::I32.is_integer());
        assert!(AxleType::U64.is_integer());
        assert!(!AxleType::F32.is_integer());
    }

    #[test]
    fn test_is_float() {
        assert!(AxleType::F32.is_float());
        assert!(AxleType::F64.is_float());
        assert!(!AxleType::I32.is_float());
    }

    #[test]
    fn test_pointer_type() {
        let ptr = AxleType::Pointer(Box::new(AxleType::I32));
        assert!(!ptr.is_primitive());
    }

    #[test]
    fn test_array_type() {
        let arr = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: Some(10),
        };
        assert!(!arr.is_primitive());
    }

    #[test]
    fn test_named_type() {
        let named = AxleType::Named {
            name: "Point".to_string(),
            generic_args: vec![],
        };
        assert!(!named.is_primitive());
    }

    #[test]
    fn test_future_type() {
        let future = AxleType::Future(Box::new(AxleType::I32));
        assert!(!future.is_primitive());
    }
}
