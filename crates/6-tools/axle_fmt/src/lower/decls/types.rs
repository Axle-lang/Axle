//! Type-syntax lowering.
//!
//! Types render to a single line of surface text — the formatter never
//! wraps a type — so this module produces a `String` that callers wrap in
//! a [`Doc::text`](crate::doc::Doc::text) node. The spelling matches the parser's
//! surface grammar (`string`, `bool`, `T?`, `T[]`, `ptr<T>`, `i32x4`, …),
//! not the AST's `Display`, so a formatted type re-parses identically.

use axle_ast::declaration::TraitBound;
use axle_ast::declaration::{ExternAbi, GenericParam};
use axle_ast::types::AxleType;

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
        AxleType::Named { name, generic_args } => format!("{}{}", name, generics(generic_args)),
        AxleType::Pointer(None) => "ptr".to_string(),
        AxleType::Pointer(Some(inner)) => format!("ptr<{}>", type_str(inner)),
        AxleType::Array { element_type, size } => match size {
            Some(n) => format!("{}[{}]", element_str(element_type), n),
            None => format!("{}[]", element_str(element_type)),
        },
        // `T | null` is the explicit nullable spelling the parser accepts
        // in every type position; the `T?` shorthand is not universally
        // accepted (e.g. a `let` annotation rejects it), so it is avoided.
        AxleType::Nullable(inner) => format!("{} | null", nullable_operand_str(inner)),
        // The names are re-rendered: they are what the author wrote, and
        // dropping them would turn a formatting pass into an edit.
        AxleType::Tuple(types, labels) => axle_ast::types::tuple_syntax(types, labels, type_str),
        AxleType::Future(inner) => format!("Future<{}>", type_str(inner)),
        AxleType::Range(inner) => format!("Range<{}>", type_str(inner)),
        AxleType::Function {
            params,
            return_type,
            abi,
            ..
        } => function_type(params, return_type, *abi),
        AxleType::Simd { lane, lanes } => format!("{}x{}", type_str(lane), lanes),
        // The window is re-rendered as written: the bounds are source text.
        AxleType::Bounded {
            base,
            lo,
            hi,
            inclusive,
        } => {
            let dots = if *inclusive { "..=" } else { ".." };
            format!("{}<{}{}{}>", type_str(base), lo, dots, hi)
        }
        // A slot the parser left to inference carries no surface text.
        AxleType::Inferred | AxleType::Error => String::new(),
    }
}

/// The element type of an array, as it is written before the `[`.
///
/// `T | null[]` would read as a nullable array: the parentheses are what make
/// the elements nullable, in a type and after `new` alike. A function type
/// needs them for the same reason — `(A) => R[]` is a function returning an
/// array, because the return type swallows every suffix that follows it.
pub(crate) fn element_str(element: &AxleType) -> String {
    match element {
        AxleType::Nullable(_) | AxleType::Function { .. } => format!("({})", type_str(element)),
        _ => type_str(element),
    }
}

/// The type a `| null` suffix applies to.
///
/// A function type's return type reads the suffix first, so `(A) => R | null`
/// is a function returning a nullable `R`; the parentheses are what make the
/// *function* the nullable thing.
fn nullable_operand_str(inner: &AxleType) -> String {
    match inner {
        AxleType::Function { .. } => format!("({})", type_str(inner)),
        _ => type_str(inner),
    }
}

/// `<A, B>` for a non-empty generic-argument list, else the empty string.
pub(crate) fn generics(args: &[AxleType]) -> String {
    if args.is_empty() {
        String::new()
    } else {
        format!("<{}>", args.comma_separated())
    }
}

/// `<T, U : A + B<E>>` for a non-empty generic-parameter list.
pub(crate) fn generic_params(params: &[GenericParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let inner: Vec<String> = params
        .iter()
        .map(|g| match g.constraints.is_empty() {
            true => g.name.clone(),
            false => format!("{} : {}", g.name, bound_list(g.bounds())),
        })
        .collect();
    format!("<{}>", inner.join(", "))
}

/// `A + B<E>` — the bounds joined by `+`, the separator the parser reads. A
/// comma would end the parameter, so `T : A, B` re-parses as two parameters.
pub(crate) fn bound_list<'a>(bounds: impl Iterator<Item = TraitBound<'a>>) -> String {
    bounds
        .map(|bound| format!("{}{}", bound.name, generics(bound.arguments)))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// A list of types as the source writes it — supertypes, generic arguments,
/// parameter types — spelled through [`type_str`].
///
/// A trait because `AxleType` lives in `axle_ast`: the list is the receiver of
/// the question, and an inherent method cannot be added from this crate.
pub(crate) trait TypeList {
    /// Each type's surface text, in order.
    fn spellings(&self) -> Vec<String>;

    /// The spellings joined by `, `.
    fn comma_separated(&self) -> String {
        self.spellings().join(", ")
    }
}

impl TypeList for [AxleType] {
    fn spellings(&self) -> Vec<String> {
        self.iter().map(type_str).collect()
    }
}

/// Render a function type: `(A, B) => R`, behind its `extern "C"` marker
/// when it carries one.
///
/// `is_async` / `is_variadic` are not rendered because the grammar has no
/// type-position spelling for either, so a parsed type never carries them —
/// a property `test_the_grammar_has_no_async_or_variadic_function_type`
/// pins, since inventing a spelling here is what made this type unparseable.
fn function_type(params: &[AxleType], ret: &AxleType, abi: Option<ExternAbi>) -> String {
    let marker = abi.map(extern_marker).unwrap_or_default();
    format!(
        "{}({}) => {}",
        marker,
        params.comma_separated(),
        type_str(ret)
    )
}

/// The space-terminated `extern "<abi>" ` marker — the one spelling every
/// position that carries it (a function, a type, an aggregate, a block) prints.
pub(crate) fn extern_marker(abi: ExternAbi) -> String {
    format!("extern \"{}\" ", abi.spelling())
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
        };
        assert_eq!(type_str(&named), "Map<string, i32>");
    }

    fn function_type() -> AxleType {
        AxleType::Function {
            params: vec![AxleType::I32],
            return_type: Box::new(AxleType::I32),
            abi: None,
            is_async: false,
            is_variadic: false,
        }
    }

    fn param(name: &str, constraints: &[&str], args: Vec<Vec<AxleType>>) -> GenericParam {
        GenericParam {
            name: name.to_string(),
            constraints: constraints.iter().map(|c| c.to_string()).collect(),
            constraint_args: args,
            span: axle_ast::Span::new(0, 0),
        }
    }

    #[test]
    fn test_type_str_nullable_function_is_parenthesised() {
        let ty = AxleType::Nullable(Box::new(function_type()));
        assert_eq!(type_str(&ty), "((i32) => i32) | null");
    }

    #[test]
    fn test_type_str_array_of_function_is_parenthesised() {
        let ty = AxleType::Array {
            element_type: Box::new(function_type()),
            size: None,
        };
        assert_eq!(type_str(&ty), "((i32) => i32)[]");
    }

    /// The other direction: a function whose *return type* is nullable keeps
    /// the suffix on the return type, so no parentheses appear.
    #[test]
    fn test_type_str_function_returning_nullable_has_no_parentheses() {
        let ty = AxleType::Function {
            params: vec![AxleType::I32],
            return_type: Box::new(AxleType::Nullable(Box::new(AxleType::I32))),
            abi: None,
            is_async: false,
            is_variadic: false,
        };
        assert_eq!(type_str(&ty), "(i32) => i32 | null");
    }

    #[test]
    fn test_generic_params_join_bounds_with_plus() {
        let params = [
            param("T", &["A", "B"], vec![vec![], vec![]]),
            param("U", &["C"], vec![vec![]]),
        ];
        assert_eq!(generic_params(&params), "<T : A + B, U : C>");
    }

    #[test]
    fn test_generic_params_keep_bound_type_arguments() {
        let params = [param(
            "T",
            &["Iterable", "Printable"],
            vec![vec![AxleType::I32], vec![]],
        )];
        assert_eq!(generic_params(&params), "<T : Iterable<i32> + Printable>");
    }

    #[test]
    fn test_type_list_spells_each_type_and_joins_with_commas() {
        let types = [AxleType::I32, AxleType::String];
        assert_eq!(types.spellings(), vec!["i32", "string"]);
        assert_eq!(types.comma_separated(), "i32, string");
    }

    #[test]
    fn test_type_list_empty_is_empty() {
        let types: [AxleType; 0] = [];
        assert!(types.spellings().is_empty());
        assert_eq!(types.comma_separated(), "");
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
