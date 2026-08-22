//! Type-syntax lowering.
//!
//! Types render to a single line of surface text — the formatter never
//! wraps a type — so this module produces a `String` that callers wrap in
//! a [`text`](crate::doc::text) node. The spelling matches the parser's
//! surface grammar (`string`, `bool`, `T?`, `T[]`, `ptr<T>`, `i32x4`, …),
//! not the AST's `Display`, so a formatted type re-parses identically.

use axle_ast::AxleType;

/// Render a type as surface source text.
pub fn type_str(ty: &AxleType) -> String {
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
        AxleType::Boolean => "bool".to_string(),
        AxleType::Char => "char".to_string(),
        AxleType::String => "string".to_string(),
        AxleType::Void => "void".to_string(),
        AxleType::Named {
            name, generic_args, ..
        } => format!("{}{}", name, generics(generic_args)),
        AxleType::Pointer(None) => "ptr".to_string(),
        AxleType::Pointer(Some(inner)) => format!("ptr<{}>", type_str(inner)),
        AxleType::Array { element_type, size } => match size {
            Some(n) => format!("{}[{}]", type_str(element_type), n),
            None => format!("{}[]", type_str(element_type)),
        },
        // `T | null` is the explicit nullable spelling the parser accepts
        // in every type position; the `T?` shorthand is not universally
        // accepted (e.g. a `let` annotation rejects it), so it is avoided.
        AxleType::Nullable(inner) => format!("{} | null", type_str(inner)),
        // The names are re-rendered: they are what the author wrote, and
        // dropping them would turn a formatting pass into an edit.
        AxleType::Tuple(types, labels) => axle_ast::tuple_syntax(types, labels, type_str),
        AxleType::Task(inner) => format!("Task<{}>", type_str(inner)),
        AxleType::Future(inner) => format!("Future<{}>", type_str(inner)),
        AxleType::Range(inner) => format!("Range<{}>", type_str(inner)),
        AxleType::Function {
            params,
            return_type,
            is_async,
            is_variadic,
            abi,
        } => function_type(params, return_type, *is_async, *is_variadic, *abi),
        AxleType::Simd { lane, lanes } => format!("{}x{}", type_str(lane), lanes),
        // A slot the parser left to inference carries no surface text.
        AxleType::Inferred | AxleType::Error => String::new(),
    }
}

/// `<A, B>` for a non-empty generic-argument list, else the empty string.
fn generics(args: &[AxleType]) -> String {
    if args.is_empty() {
        String::new()
    } else {
        format!("<{}>", list(args))
    }
}

/// Comma-join a list of types.
fn list(types: &[AxleType]) -> String {
    types.iter().map(type_str).collect::<Vec<_>>().join(", ")
}

/// Render a function type: `fn(A, B): R`, with an `async` prefix and a
/// trailing `...` when variadic.
fn function_type(
    params: &[AxleType],
    ret: &AxleType,
    is_async: bool,
    is_variadic: bool,
    abi: Option<axle_ast::ExternAbi>,
) -> String {
    let mut parts: Vec<String> = params.iter().map(type_str).collect();
    if is_variadic {
        parts.push("...".to_string());
    }
    let marker = match abi {
        Some(a) => format!("extern \"{}\" ", a.spelling()),
        None => String::new(),
    };
    let prefix = if is_async { "async " } else { "" };
    format!(
        "{}{}fn({}): {}",
        marker,
        prefix,
        parts.join(", "),
        type_str(ret)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_type_str_primitive_uses_surface_spelling() {
        assert_eq!(type_str(&AxleType::String), "string");
        assert_eq!(type_str(&AxleType::Boolean), "bool");
    }

    #[test]
    fn test_type_str_nullable_array_and_generic() {
        let ty = AxleType::Nullable(Box::new(AxleType::Array {
            element_type: Box::new(AxleType::I32),
            size: None,
        }));
        assert_eq!(type_str(&ty), "i32[] | null");
        let named = AxleType::Named {
            name: "Map".to_string(),
            generic_args: vec![AxleType::String, AxleType::I32],
            is_dyn: false,
        };
        assert_eq!(type_str(&named), "Map<string, i32>");
    }

    #[test]
    fn test_type_str_simd() {
        let ty = AxleType::Simd {
            lane: Box::new(AxleType::I32),
            lanes: 4,
        };
        assert_eq!(type_str(&ty), "i32x4");
    }
}
