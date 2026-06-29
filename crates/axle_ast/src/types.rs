use std::fmt;

/// Representation of an Axle type in the AST.
/// At this stage, types are NOT yet resolved (no type-checking).
#[derive(Debug, Clone, PartialEq)]
pub enum AxleType {
    // === Primitives (Axle low-level) ===
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Boolean,
    Char,
    String,
    Void,

    // === Named types ===
    Named {
        name: String,
        generic_args: Vec<AxleType>,
        /// `true` when written `dyn Name` — the explicit trait-object
        /// marker. A bare `Name` is `false`. Carried verbatim from the
        /// parser; resolution treats both the same today, the marker is
        /// the foundation a later `dyn` fat-pointer reads.
        is_dyn: bool,
    },

    // === Compound ===
    /// Raw pointer: `ptr` (opaque) or `ptr<T>` (typed). `None` =
    /// opaque (`*mut void`-like), `Some(T)` = element type known.
    /// Both lower to LLVM opaque `ptr` — the element type only
    /// constrains Axle-side type checking. Reading or writing
    /// through a pointer requires an `unsafe { }` block.
    Pointer(Option<Box<AxleType>>),

    /// Array: T[size]
    Array {
        element_type: Box<AxleType>,
        size: Option<u64>, // None = dynamic size
    },

    /// Nullable: T | null
    Nullable(Box<AxleType>),

    /// Tuple: (T1, T2, ...)
    Tuple(Vec<AxleType>),

    /// Task<T> — return type of spawn (thread pool native)
    Task(Box<AxleType>),

    /// Future<T> — return type of async fn (state machine, I/O-bound)
    Future(Box<AxleType>),

    /// Range<T> — result of `a..b` / `a..=b`. Iterable in for-loops.
    Range(Box<AxleType>),

    /// Function type: fn(T1, T2) : R or async fn(...)
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
        is_async: bool,
        is_variadic: bool, // true if accepts ...arguments
    },

    /// SIMD vector — written `i8x16`, `i32x4`, `f64x2`, … The
    /// parser recognises the `<scalar><digits>` shape directly and
    /// emits this variant; sema lowers it to `HirType::Vec` which
    /// the codegen `type_mapper` already lowers to LLVM
    /// `<lanes x elem>`. `lane` is restricted to the numeric
    /// primitives the LLVM vector form accepts.
    Simd {
        lane: Box<AxleType>,
        lanes: u32,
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
                | AxleType::F32
                | AxleType::F64
                | AxleType::Boolean
                | AxleType::Char
                | AxleType::String
        )
    }

    pub fn is_builtin(&self) -> bool {
        matches!(
            self,
            AxleType::I8
                | AxleType::I16
                | AxleType::I32
                | AxleType::I64
                | AxleType::F32
                | AxleType::F64
                | AxleType::Boolean
                | AxleType::Char
                | AxleType::String
                | AxleType::Void
                | AxleType::Inferred
                | AxleType::Error
        )
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            AxleType::I8
                | AxleType::I16
                | AxleType::I32
                | AxleType::I64
                | AxleType::F32
                | AxleType::F64
        )
    }

    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, AxleType::F32 | AxleType::F64)
    }

    pub fn is_future(&self) -> bool {
        matches!(self, AxleType::Task(_))
    }

    pub fn as_future(&self) -> Option<&AxleType> {
        match self {
            AxleType::Task(inner) => Some(inner),
            _ => None,
        }
    }
}

impl fmt::Display for AxleType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AxleType::I8 => write!(f, "i8"),
            AxleType::I16 => write!(f, "i16"),
            AxleType::I32 => write!(f, "i32"),
            AxleType::I64 => write!(f, "i64"),
            AxleType::F32 => write!(f, "f32"),
            AxleType::F64 => write!(f, "f64"),
            AxleType::Boolean => write!(f, "bool"),
            AxleType::Char => write!(f, "char"),
            AxleType::String => write!(f, "String"),
            AxleType::Void => write!(f, "void"),
            AxleType::Named {
                name, generic_args, ..
            } => {
                write!(f, "{}", name)?;
                if !generic_args.is_empty() {
                    write!(f, "<")?;
                    for (i, arg) in generic_args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{}", arg)?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            AxleType::Pointer(None) => write!(f, "ptr"),
            AxleType::Pointer(Some(inner)) => write!(f, "ptr<{}>", inner),
            AxleType::Array { element_type, size } => {
                if let Some(sz) = size {
                    write!(f, "{}[{}]", element_type, sz)?;
                } else {
                    write!(f, "{}[]", element_type)?;
                }
                Ok(())
            }
            AxleType::Nullable(inner) => write!(f, "{}?", inner),
            AxleType::Tuple(types) => {
                write!(f, "(")?;
                for (i, ty) in types.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", ty)?;
                }
                write!(f, ")")?;
                Ok(())
            }
            AxleType::Task(inner) => write!(f, "Task<{}>", inner),
            AxleType::Future(inner) => write!(f, "Future<{}>", inner),
            AxleType::Range(inner) => write!(f, "Range<{}>", inner),
            AxleType::Function {
                params,
                return_type,
                is_async,
                is_variadic,
            } => {
                if *is_async {
                    write!(f, "async ")?;
                }
                write!(f, "fn(")?;
                for (i, param) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", param)?;
                }
                if *is_variadic {
                    if !params.is_empty() {
                        write!(f, ", ")?;
                    }
                    write!(f, "...")?;
                }
                write!(f, "): {}", return_type)?;
                Ok(())
            }
            AxleType::Inferred => write!(f, "inferred"),
            AxleType::Simd { lane, lanes } => write!(f, "{}x{}", lane, lanes),
            AxleType::Error => write!(f, "error"),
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
        assert!(AxleType::Boolean.is_primitive());
        let custom = AxleType::Named {
            name: "MyClass".to_string(),
            generic_args: vec![],
            is_dyn: false,
        };
        assert!(!custom.is_primitive());
        assert!(!AxleType::Pointer(Some(Box::new(AxleType::I32))).is_primitive());
    }

    #[test]
    fn test_is_numeric() {
        assert!(AxleType::I32.is_numeric());
        assert!(AxleType::F64.is_numeric());
        assert!(!AxleType::Boolean.is_numeric());
    }

    #[test]
    fn test_is_integer() {
        assert!(AxleType::I32.is_integer());
        assert!(AxleType::I64.is_integer());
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
        let ptr = AxleType::Pointer(Some(Box::new(AxleType::I32)));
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
            is_dyn: false,
        };
        assert!(!named.is_primitive());
    }

    #[test]
    fn test_future_type() {
        let i32_type = AxleType::Named {
            name: "i32".to_string(),
            generic_args: vec![],
            is_dyn: false,
        };
        let future = AxleType::Task(Box::new(i32_type));
        assert!(!future.is_primitive());
    }
}
