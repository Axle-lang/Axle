use std::fmt;

use crate::declaration::ExternAbi;

/// One end of the window a bounded integer type declares in `i32<LO..HI>`:
/// an integer literal (sign folded in) or the name of an integer constant that
/// sema evaluates.
#[derive(Debug, Clone, PartialEq)]
pub enum TypeBound {
    /// A literal, negative ones included.
    Literal(i128),
    /// A named integer constant, resolved by sema.
    Constant(String),
}

impl fmt::Display for TypeBound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeBound::Literal(value) => write!(f, "{value}"),
            TypeBound::Constant(name) => write!(f, "{name}"),
        }
    }
}

/// Representation of an Axle type in the AST.
/// At this stage, types are NOT yet resolved (no type-checking).
#[derive(Debug, Clone, PartialEq)]
pub enum AxleType {
    // === Primitives (Axle low-level) ===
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
    Boolean,
    Char,
    String,
    Void,

    // === Named types ===
    Named {
        name: String,
        generic_args: Vec<AxleType>,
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

    /// Tuple: `(T1, T2, …)`, or `(name1: T1, name2: T2, …)`.
    ///
    /// The second list runs parallel to the first — `None` at a position
    /// nobody named — and is a **reading aid only**: `(w: i32, h: i32)` and
    /// `(i32, i32)` resolve to the same type. What the names buy is
    /// `size.w` beside `size.0`; they buy no distinction between two tuples
    /// of the same elements. See `axle_hir_core::ty::TupleShape`, which is where the
    /// rule is enforced.
    Tuple(Vec<AxleType>, Vec<Option<String>>),

    /// Future<T> — the one concurrency handle type: the result of `spawn`
    /// (stackful task) and of calling an `async fn` (coroutine).
    Future(Box<AxleType>),

    /// Range<T> — result of `a..b` / `a..=b`. Iterable in for-loops.
    Range(Box<AxleType>),

    /// Function type: `(T1, T2) => R`.
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
        is_async: bool,
        is_variadic: bool, // true if accepts ...arguments
        /// `extern "C" (T1, T2) => R` — a **thin** function pointer,
        /// one machine word holding the function's own address.
        ///
        /// `None` is the language's own function value, the fat
        /// `{ code, env }` that lets a capturing lambda and a bare
        /// function share one indirect-call shape. The marker is the same
        /// one a declaration carries, applied to a type: the position says
        /// what it governs, and the meaning is the one meaning.
        abi: Option<ExternAbi>,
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

    /// Bounded integer: `i32<0..28>` (half-open) or `i32<0..=28>`
    /// (inclusive). `base` is a primitive written by the parser; whether it is
    /// an integer and whether the bounds fit it is sema's refusal, so the tree
    /// keeps what was written.
    Bounded {
        base: Box<AxleType>,
        // Boxed: an `i128` bound aligns to 16 bytes and would widen every
        // `AxleType` (and every declaration holding one) for a rare variant.
        lo: Box<TypeBound>,
        hi: Box<TypeBound>,
        inclusive: bool,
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
                | AxleType::U8
                | AxleType::U16
                | AxleType::U32
                | AxleType::U64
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
}

impl fmt::Display for AxleType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AxleType::I8 => write!(f, "i8"),
            AxleType::I16 => write!(f, "i16"),
            AxleType::I32 => write!(f, "i32"),
            AxleType::I64 => write!(f, "i64"),
            AxleType::U8 => write!(f, "u8"),
            AxleType::U16 => write!(f, "u16"),
            AxleType::U32 => write!(f, "u32"),
            AxleType::U64 => write!(f, "u64"),
            AxleType::F32 => write!(f, "f32"),
            AxleType::F64 => write!(f, "f64"),
            AxleType::Boolean => write!(f, "bool"),
            AxleType::Char => write!(f, "char"),
            AxleType::String => write!(f, "string"),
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
                // `(T | null)[]` is an array of nullables; without the
                // parentheses it reads as a nullable array.
                match &**element_type {
                    AxleType::Nullable(_) => write!(f, "({element_type})")?,
                    _ => write!(f, "{element_type}")?,
                }
                match size {
                    Some(sz) => write!(f, "[{sz}]"),
                    None => write!(f, "[]"),
                }
            }
            AxleType::Nullable(inner) => write!(f, "{inner} | null"),
            AxleType::Tuple(types, labels) => {
                write!(f, "{}", tuple_syntax(types, labels, |t| t.to_string()))
            }
            AxleType::Future(inner) => write!(f, "Future<{}>", inner),
            AxleType::Range(inner) => write!(f, "Range<{}>", inner),
            AxleType::Function {
                params,
                return_type,
                is_async,
                is_variadic,
                abi,
            } => {
                if let Some(a) = abi {
                    write!(f, "extern \"{}\" ", a.spelling())?;
                }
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
            AxleType::Bounded {
                base,
                lo,
                hi,
                inclusive,
            } => {
                let dots = if *inclusive { "..=" } else { ".." };
                write!(f, "{base}<{lo}{dots}{hi}>")
            }
            AxleType::Inferred => write!(f, "inferred"),
            AxleType::Simd { lane, lanes } => write!(f, "{}x{}", lane, lanes),
            AxleType::Error => write!(f, "error"),
        }
    }
}

/// The surface syntax of a tuple type — `(A, B)`, or `(w: A, h: B)` when
/// positions were named.
///
/// One producer for the two renderers that need it: [`AxleType`]'s
/// `Display`, and `axle_fmt`'s `type_str`, which recurses through its own
/// element renderer rather than through `Display`. `elem` is that
/// difference, and it is the only one — writing the parentheses, the
/// separators and the `name: ` prefix twice is how the two spellings drift.
///
/// `labels` runs parallel to `types`, and a position it does not cover is
/// simply unnamed, so a caller holding an empty list needs no special case.
pub fn tuple_syntax(
    types: &[AxleType],
    labels: &[Option<String>],
    elem: impl Fn(&AxleType) -> String,
) -> String {
    let parts: Vec<String> = types
        .iter()
        .enumerate()
        .map(|(i, t)| match labels.get(i) {
            Some(Some(name)) => format!("{}: {}", name, elem(t)),
            _ => elem(t),
        })
        .collect();
    // A lone unnamed element keeps its comma: `(A)` is the grouping of `A`, and
    // `(A,)` is the one-element tuple.
    let lone = parts.len() == 1 && labels.first().is_none_or(Option::is_none);
    format!("({}{})", parts.join(", "), if lone { "," } else { "" })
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
        };
        assert!(!named.is_primitive());
    }

    #[test]
    fn test_future_type_is_not_primitive() {
        let i32_type = AxleType::Named {
            name: "i32".to_string(),
            generic_args: vec![],
        };
        let future = AxleType::Future(Box::new(i32_type));
        assert!(!future.is_primitive());
    }

    #[test]
    fn test_is_builtin_true_for_every_primitive_and_sentinel() {
        for ty in [
            AxleType::I8,
            AxleType::I16,
            AxleType::I32,
            AxleType::I64,
            AxleType::F32,
            AxleType::F64,
            AxleType::Boolean,
            AxleType::Char,
            AxleType::String,
            AxleType::Void,
            AxleType::Inferred,
            AxleType::Error,
        ] {
            assert!(ty.is_builtin(), "{:?} should be builtin", ty);
        }
    }

    #[test]
    fn test_is_builtin_false_for_composite_and_named_types() {
        let named = AxleType::Named {
            name: "Point".to_string(),
            generic_args: vec![],
        };
        assert!(!named.is_builtin());
        assert!(!AxleType::Pointer(None).is_builtin());
        assert!(!AxleType::Tuple(vec![], vec![]).is_builtin());
        assert!(!AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: None
        }
        .is_builtin());
    }

    #[test]
    fn test_partial_eq_named_type_generic_args_distinguish() {
        let a = AxleType::Named {
            name: "Box".to_string(),
            generic_args: vec![AxleType::I32],
        };
        let b = AxleType::Named {
            name: "Box".to_string(),
            generic_args: vec![AxleType::F64],
        };
        assert_ne!(a, b);
    }

    #[test]
    fn test_partial_eq_pointer_distinguishes_opaque_from_typed_and_by_inner_type() {
        let opaque = AxleType::Pointer(None);
        let typed_i32 = AxleType::Pointer(Some(Box::new(AxleType::I32)));
        let typed_f64 = AxleType::Pointer(Some(Box::new(AxleType::F64)));
        assert_ne!(opaque, typed_i32);
        assert_ne!(typed_i32, typed_f64);
        assert_eq!(typed_i32, AxleType::Pointer(Some(Box::new(AxleType::I32))));
    }

    #[test]
    fn test_partial_eq_array_distinguishes_by_size() {
        let sized = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: Some(4),
        };
        let dynamic = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: None,
        };
        assert_ne!(sized, dynamic);
    }

    #[test]
    fn test_display_primitives_use_their_source_spelling() {
        assert_eq!(AxleType::I8.to_string(), "i8");
        assert_eq!(AxleType::I64.to_string(), "i64");
        assert_eq!(AxleType::F32.to_string(), "f32");
        assert_eq!(AxleType::Boolean.to_string(), "bool");
        assert_eq!(AxleType::Char.to_string(), "char");
        assert_eq!(AxleType::String.to_string(), "string");
        assert_eq!(AxleType::Void.to_string(), "void");
        assert_eq!(AxleType::Inferred.to_string(), "inferred");
        assert_eq!(AxleType::Error.to_string(), "error");
    }

    #[test]
    fn test_display_named_with_generic_args_renders_angle_bracket_list() {
        let ty = AxleType::Named {
            name: "HashMap".to_string(),
            generic_args: vec![AxleType::String, AxleType::I32],
        };
        assert_eq!(ty.to_string(), "HashMap<string, i32>");
    }

    #[test]
    fn test_display_named_without_generic_args_renders_bare_name() {
        let ty = AxleType::Named {
            name: "Point".to_string(),
            generic_args: vec![],
        };
        assert_eq!(ty.to_string(), "Point");
    }

    #[test]
    fn test_display_pointer_opaque_vs_typed() {
        assert_eq!(AxleType::Pointer(None).to_string(), "ptr");
        assert_eq!(
            AxleType::Pointer(Some(Box::new(AxleType::I32))).to_string(),
            "ptr<i32>"
        );
    }

    #[test]
    fn test_display_array_sized_vs_dynamic() {
        let sized = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: Some(10),
        };
        let dynamic = AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: None,
        };
        assert_eq!(sized.to_string(), "i32[10]");
        assert_eq!(dynamic.to_string(), "i32[]");
    }

    #[test]
    fn test_display_nullable_renders_the_source_form() {
        let ty = AxleType::Nullable(Box::new(AxleType::String));
        assert_eq!(ty.to_string(), "string | null");

        let array_of_nullables = AxleType::Array {
            element_type: Box::new(ty),
            size: None,
        };
        assert_eq!(array_of_nullables.to_string(), "(string | null)[]");
    }

    #[test]
    fn test_display_tuple_comma_separates_elements() {
        let ty = AxleType::Tuple(
            vec![AxleType::I32, AxleType::Boolean, AxleType::F64],
            vec![None, None, None],
        );
        assert_eq!(ty.to_string(), "(i32, bool, f64)");
    }

    #[test]
    fn test_display_tuple_empty_renders_empty_parens() {
        assert_eq!(AxleType::Tuple(vec![], vec![]).to_string(), "()");
    }

    #[test]
    fn test_display_future_range_wrap_their_inner_type() {
        assert_eq!(
            AxleType::Future(Box::new(AxleType::I32)).to_string(),
            "Future<i32>"
        );
        assert_eq!(
            AxleType::Range(Box::new(AxleType::I64)).to_string(),
            "Range<i64>"
        );
    }

    #[test]
    fn test_display_function_plain_no_async_no_variadic() {
        let ty = AxleType::Function {
            params: vec![AxleType::I32, AxleType::Boolean],
            return_type: Box::new(AxleType::String),
            is_async: false,
            is_variadic: false,
            abi: None,
        };
        assert_eq!(ty.to_string(), "fn(i32, bool): string");
    }

    #[test]
    fn test_display_function_async_prefixes_and_variadic_appends_ellipsis() {
        let ty = AxleType::Function {
            params: vec![AxleType::I32],
            return_type: Box::new(AxleType::Void),
            is_async: true,
            is_variadic: true,
            abi: None,
        };
        assert_eq!(ty.to_string(), "async fn(i32, ...): void");
    }

    #[test]
    fn test_display_function_variadic_with_no_params_omits_leading_comma() {
        let ty = AxleType::Function {
            params: vec![],
            return_type: Box::new(AxleType::Void),
            is_async: false,
            is_variadic: true,
            abi: None,
        };
        assert_eq!(ty.to_string(), "fn(...): void");
    }

    #[test]
    fn test_display_bounded_renders_the_written_window() {
        let half_open = AxleType::Bounded {
            base: Box::new(AxleType::I32),
            lo: Box::new(TypeBound::Literal(0)),
            hi: Box::new(TypeBound::Literal(28)),
            inclusive: false,
        };
        assert_eq!(half_open.to_string(), "i32<0..28>");
        let inclusive = AxleType::Bounded {
            base: Box::new(AxleType::U8),
            lo: Box::new(TypeBound::Constant("LOW".to_string())),
            hi: Box::new(TypeBound::Literal(-3)),
            inclusive: true,
        };
        assert_eq!(inclusive.to_string(), "u8<LOW..=-3>");
    }

    #[test]
    fn test_display_simd_renders_lane_and_width() {
        let ty = AxleType::Simd {
            lane: Box::new(AxleType::F32),
            lanes: 4,
        };
        assert_eq!(ty.to_string(), "f32x4");
    }
}
