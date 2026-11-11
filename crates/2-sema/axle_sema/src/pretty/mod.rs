//! User-facing rendering of HIR types. The late-pass checkers
//! (`flow`, `return_type`, …) can format diagnostics without holding a
//! `&LowerCtx`. The function takes only the program-level type table.
//!
//! ★ KEY INVARIANT: diagnostics never embed `format!("{:?}", ty)`
//!   output. Use this helper or `LowerCtx::pretty_type` (which wraps
//!   it).
//!
//! Recurses through pointer / collection wrappers so a
//! `HeapOwned(User(TypeId(3)))` shows as `Point*`.
//!
//! `axle_internal_lint`'s `diag-message-inline` enforces zero `{:?}` on
//! types in user-facing strings.

use axle_hir::{ArraySize, HirType, HirTypeDef, TypeId};

mod hir_dump;
pub use hir_dump::{pretty_hir, pretty_hir_with, DumpDetail};

/// Pretty-print a [`HirType`] for user-facing diagnostics. `TypeParam`s
/// render as positional `T0`, `T1`, … — this surface should normally only
/// appear in internal-compiler diagnostics; sema substitutes every
/// `TypeParam` before user-visible output.
pub fn pretty_type(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> String {
    pretty_with(types, ty, &|idx| format!("T{idx}"))
}

/// Like [`pretty_type`] but resolves [`HirType::TypeParam`] indices against
/// `names` — the declared generic type-parameter names of the enclosing
/// function or class. Falls back to `T{idx}` when the index is out of range.
///
/// Used by the LSP to render generic-function signatures with their declared
/// names (`fn id<T>(x: T) : T`) instead of positional placeholders (`T0`).
pub fn pretty_type_named(types: &[(TypeId, HirTypeDef)], ty: &HirType, names: &[String]) -> String {
    pretty_with(types, ty, &|idx| {
        names
            .get(idx as usize)
            .cloned()
            .unwrap_or_else(|| format!("T{idx}"))
    })
}

/// The single type-rendering recursion, parameterised by how a
/// [`HirType::TypeParam`] index is spelled (`render_param`). [`pretty_type`]
/// spells it positionally; [`pretty_type_named`] resolves it to a declared
/// name. Threading one closure through every compound arm keeps a nested
/// `TypeParam` (e.g. inside a `Vec` lane) rendered the same way at any depth,
/// rather than reverting to positional at the first non-name-aware arm.
fn pretty_with(
    types: &[(TypeId, HirTypeDef)],
    ty: &HirType,
    render_param: &dyn Fn(u32) -> String,
) -> String {
    let rec = |inner: &HirType| pretty_with(types, inner, render_param);
    match ty {
        HirType::I8 => "i8".into(),
        HirType::I16 => "i16".into(),
        HirType::I32 => "i32".into(),
        HirType::I64 => "i64".into(),
        HirType::U8 => "u8".into(),
        HirType::U16 => "u16".into(),
        HirType::U32 => "u32".into(),
        HirType::U64 => "u64".into(),
        HirType::F32 => "f32".into(),
        HirType::F64 => "f64".into(),
        HirType::Bool => "bool".into(),
        HirType::Char => "char".into(),
        // Surface spelling matches the lexer / prelude
        // (`string` lowercase). `String` is the boxed class form
        // reached via `use std::io::String;`, not the primitive.
        HirType::String => "string".into(),
        HirType::Unit => "void".into(),
        HirType::Error => "<type error>".into(),
        HirType::User(id) => pretty_type_id(types, *id),
        // In the source form the user wrote: `Source<i32>`.
        HirType::TraitObject { trait_id, args } => {
            let parts: Vec<String> = args.iter().map(&rec).collect();
            format!("{}<{}>", pretty_type_id(types, *trait_id), parts.join(", "))
        }
        HirType::HeapOwned(inner) => format!("{}*", rec(inner)),
        HirType::HeapShared(inner) => format!("Shared<{}>", rec(inner)),
        HirType::HeapWeak(inner) => format!("Weak<{}>", rec(inner)),
        HirType::Borrow(inner) => format!("&{}", rec(inner)),
        HirType::ArenaRef(inner, _) => format!("arena<{}>", rec(inner)),
        // `Nullable(Unit)` is only built by the `null` literal and
        // null-propagation fallback — render it back as the literal
        // the user wrote (`null`) rather than the opaque internal
        // spelling.
        HirType::Nullable(inner) if matches!(**inner, HirType::Unit) => "null".into(),
        // The one form the language writes. A reader has to be able to copy
        // the expected type out of a diagnostic into their source.
        HirType::Nullable(inner) => format!("{} | null", rec(inner)),
        // Render arrays in source form so the fixed-size and dynamic
        // shapes are distinguishable (`i32[3]` vs `i32[]`) — a diagnostic
        // comparing the two must not print an identical `Array<i32>` twice.
        HirType::Array { elem, size } => {
            // `(T | null)[]` is an array of nullables; without the parentheses
            // it reads as a nullable array.
            let elem = match &**elem {
                HirType::Nullable(inner) if !matches!(**inner, HirType::Unit) => {
                    format!("({})", rec(elem))
                }
                _ => rec(elem),
            };
            match size {
                ArraySize::Static(n) => format!("{elem}[{n}]"),
                ArraySize::Dynamic => format!("{elem}[]"),
            }
        }
        // Rendered without the labels, deliberately. They are not part of
        // the type, so printing them would let one diagnostic show
        // `(w: i32, h: i32)` against `(i32, i32)` for two types that are
        // equal — a mismatch report naming a difference that is not one.
        HirType::Tuple(shape) => {
            let parts: Vec<String> = shape.iter().map(&rec).collect();
            format!("({})", parts.join(", "))
        }
        HirType::Range(inner) => format!("Range<{}>", rec(inner)),
        HirType::Future(inner) => format!("Future<{}>", rec(inner)),
        HirType::Function(sig) => {
            let params: Vec<String> = sig.params.iter().map(&rec).collect();
            // The ABI is part of the type, not a decoration: a thin `C` pointer
            // and an Axle function value with identical parameters are different
            // things, and rendering both as `fn(…)` tells the reader nothing.
            let marker = if sig.abi.is_thin() {
                "extern \"C\" "
            } else {
                ""
            };
            format!(
                "{}fn({}) : {}",
                marker,
                params.join(", "),
                rec(&sig.return_type)
            )
        }
        HirType::Vec { elem, lanes } => format!("{}x{}", rec(elem), lanes),
        HirType::Ptr(None) => "ptr".into(),
        HirType::Ptr(Some(inner)) => format!("ptr<{}>", rec(inner)),
        HirType::TypeParam(idx) => render_param(*idx),
    }
}

/// Render a [`TypeId`] for user-facing diagnostics: declared name
/// if available, `TypeId(N)` fallback if the id hasn't been
/// registered yet.
pub fn pretty_type_id(types: &[(TypeId, HirTypeDef)], id: TypeId) -> String {
    type_name(types, id)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("TypeId({})", id.0))
}

/// Reverse-lookup the declared name of a user type out of the program
/// type table. `None` if the id hasn't been registered yet.
///
/// Uses a linear scan over `(TypeId, HirTypeDef)` pairs — the table is
/// not guaranteed to be index-aligned (`types[n].0 == TypeId(n)` is not
/// an enforced invariant) so direct indexing would be unsound when ids
/// are sparse or re-ordered.
pub fn type_name(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Option<&str> {
    let (_, def) = types.iter().find(|(tid, _)| *tid == id)?;
    Some(match def {
        HirTypeDef::Struct { name, .. }
        | HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name.as_str(),
    })
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::FnAbi;

    use super::*;

    #[test]
    fn primitives_have_canonical_names() {
        assert_eq!(pretty_type(&[], &HirType::I32), "i32");
        assert_eq!(pretty_type(&[], &HirType::Bool), "bool");
        assert_eq!(pretty_type(&[], &HirType::Unit), "void");
        assert_eq!(pretty_type(&[], &HirType::Error), "<type error>");
    }

    #[test]
    fn heap_owned_renders_with_star() {
        assert_eq!(
            pretty_type(&[], &HirType::HeapOwned(Box::new(HirType::I32))),
            "i32*"
        );
    }

    #[test]
    fn user_type_renders_declared_name() {
        let types = vec![(
            TypeId::new(0),
            HirTypeDef::Struct {
                name: "Point".into(),
                fields: vec![],
                implements: vec![],
                methods: vec![],
                span: Span::dummy(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
            },
        )];
        assert_eq!(pretty_type(&types, &HirType::User(TypeId::new(0))), "Point");
    }

    #[test]
    fn unregistered_user_type_falls_back_to_typeid() {
        assert_eq!(
            pretty_type(&[], &HirType::User(TypeId::new(99))),
            "TypeId(99)"
        );
    }

    #[test]
    fn test_pretty_type_vec_unsigned_renders_u_prefix() {
        // An unsigned-lane vector spells its element `u<bits>`, not the
        // backing `i<bits>`.
        let ty = HirType::Vec {
            elem: Box::new(HirType::U8),
            lanes: 16,
        };
        assert_eq!(pretty_type(&[], &ty), "u8x16");
    }

    #[test]
    fn test_pretty_type_vec_signed_renders_i_prefix() {
        let ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 4,
        };
        assert_eq!(pretty_type(&[], &ty), "i32x4");
    }

    /// A nullable prints in the form the language writes, and an array of
    /// nullables keeps the parentheses that tell it from a nullable array.
    #[test]
    fn test_pretty_type_nullable_renders_the_source_form() {
        let nullable = HirType::Nullable(Box::new(HirType::I64));
        assert_eq!(pretty_type(&[], &nullable), "i64 | null");

        let array_of_nullables = HirType::Array {
            elem: Box::new(nullable),
            size: ArraySize::Dynamic,
        };
        assert_eq!(pretty_type(&[], &array_of_nullables), "(i64 | null)[]");

        let nullable_array = HirType::Nullable(Box::new(HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        }));
        assert_eq!(pretty_type(&[], &nullable_array), "i64[] | null");
    }

    #[test]
    fn test_pretty_type_nullable_unit_renders_null_literal() {
        // `Nullable(Unit)` is the `null` literal's type — render it as
        // the surface `null`.
        let ty = HirType::Nullable(Box::new(HirType::Unit));
        assert_eq!(pretty_type(&[], &ty), "null");
    }

    #[test]
    fn test_pretty_type_function_signature() {
        let sig = axle_hir::FunctionSig {
            params: vec![HirType::I32, HirType::Bool],
            return_type: Box::new(HirType::I64),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        };
        let ty = HirType::Function(sig);
        assert_eq!(pretty_type(&[], &ty), "fn(i32, bool) : i64");
    }

    #[test]
    fn test_pretty_type_tuple() {
        let ty = HirType::Tuple(vec![HirType::I32, HirType::Bool].into());
        assert_eq!(pretty_type(&[], &ty), "(i32, bool)");
    }

    #[test]
    fn test_pretty_type_named_resolves_type_param_by_name() {
        let names = vec!["T".to_string(), "U".to_string()];
        assert_eq!(pretty_type_named(&[], &HirType::TypeParam(0), &names), "T");
        assert_eq!(pretty_type_named(&[], &HirType::TypeParam(1), &names), "U");
    }

    #[test]
    fn test_pretty_type_named_falls_back_when_idx_out_of_range() {
        assert_eq!(pretty_type_named(&[], &HirType::TypeParam(5), &[]), "T5");
    }

    #[test]
    fn test_pretty_type_named_survives_into_vec_lane() {
        // A named `TypeParam` nested in a `Vec` lane keeps its declared name:
        // the unified recursion threads the renderer through every arm, where
        // the previous `_ => pretty_type` fallthrough reverted it to `T0`.
        let names = vec!["T".to_string()];
        let ty = HirType::Vec {
            elem: Box::new(HirType::TypeParam(0)),
            lanes: 4,
        };
        assert_eq!(pretty_type_named(&[], &ty, &names), "Tx4");
    }

    #[test]
    fn test_pretty_type_named_wraps_named_param_in_pointer() {
        let names = vec!["T".to_string()];
        assert_eq!(
            pretty_type_named(
                &[],
                &HirType::HeapOwned(Box::new(HirType::TypeParam(0))),
                &names,
            ),
            "T*"
        );
    }
}
