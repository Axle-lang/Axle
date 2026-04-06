/// Representation of an Axle type in the AST.
/// At this stage, types are NOT yet resolved (no type-checking).
///
/// Axle uses Java-style type names (not Rust-style i32, u64, etc).
#[derive(Debug, Clone, PartialEq)]
pub enum AxleType {
    // === Primitives (Java-style, never nullable) ===
    Byte,       // 8 bits signed (Java byte, ptr<byte> for raw data)
    Short,      // 16 bits signed (Java short)
    Int,        // 32 bits signed (Java int)
    Long,       // 64 bits signed (Java long)
    Float,      // 32 bits float (Java float)
    Double,     // 64 bits float (Java double)
    Boolean,    // true/false (Java boolean)
    Char,       // Unicode codepoint 32 bits (Java char)
    StringType, // Immutable string (not a reference, a value)
    Void,       // No return value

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

    /// Future<T> — return type of spawn (thread pool native)
    Future(Box<AxleType>),

    /// AsyncFuture<T> — return type of async fn (state machine, I/O-bound)
    AsyncFuture(Box<AxleType>),

    /// Function type: fn(T1, T2) : R or async fn(...)
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
        is_async: bool, // true if async fn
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
            AxleType::Byte
                | AxleType::Short
                | AxleType::Int
                | AxleType::Long
                | AxleType::Float
                | AxleType::Double
                | AxleType::Boolean
                | AxleType::Char
        )
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            AxleType::Byte
                | AxleType::Short
                | AxleType::Int
                | AxleType::Long
                | AxleType::Float
                | AxleType::Double
        )
    }

    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            AxleType::Byte | AxleType::Short | AxleType::Int | AxleType::Long
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, AxleType::Float | AxleType::Double)
    }

    pub fn is_future(&self) -> bool {
        matches!(self, AxleType::Future(_))
    }

    pub fn as_future(&self) -> Option<&AxleType> {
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
        assert!(!AxleType::Int.is_void());
    }

    #[test]
    fn test_is_primitive() {
        assert!(AxleType::Int.is_primitive());
        assert!(AxleType::Boolean.is_primitive());
        assert!(!AxleType::StringType.is_primitive());
        assert!(!AxleType::Pointer(Box::new(AxleType::Int)).is_primitive());
    }

    #[test]
    fn test_is_numeric() {
        assert!(AxleType::Int.is_numeric());
        assert!(AxleType::Double.is_numeric());
        assert!(!AxleType::Boolean.is_numeric());
    }

    #[test]
    fn test_is_integer() {
        assert!(AxleType::Int.is_integer());
        assert!(AxleType::Long.is_integer());
        assert!(!AxleType::Float.is_integer());
    }

    #[test]
    fn test_is_float() {
        assert!(AxleType::Float.is_float());
        assert!(AxleType::Double.is_float());
        assert!(!AxleType::Int.is_float());
    }

    #[test]
    fn test_pointer_type() {
        let ptr = AxleType::Pointer(Box::new(AxleType::Int));
        assert!(!ptr.is_primitive());
    }

    #[test]
    fn test_array_type() {
        let arr = AxleType::Array {
            element_type: Box::new(AxleType::Int),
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
        let future = AxleType::Future(Box::new(AxleType::Int));
        assert!(!future.is_primitive());
    }
}
