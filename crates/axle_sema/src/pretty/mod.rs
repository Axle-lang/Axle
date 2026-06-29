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
//! `tools/check_no_debug_format_in_diag.sh` enforces zero `{:?}` on
//! types in user-facing strings.

use axle_hir::{HirType, HirTypeDef, TypeId};

mod hir_dump;
pub use hir_dump::pretty_hir;

/// Pretty-print a [`HirType`] for user-facing diagnostics.
pub fn pretty_type(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> String {
    match ty {
        HirType::I8 => "i8".into(),
        HirType::I16 => "i16".into(),
        HirType::I32 => "i32".into(),
        HirType::I64 => "i64".into(),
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
        HirType::HeapOwned(inner) => format!("{}*", pretty_type(types, inner)),
        HirType::HeapShared(inner) => format!("Shared<{}>", pretty_type(types, inner)),
        HirType::HeapWeak(inner) => format!("Weak<{}>", pretty_type(types, inner)),
        HirType::Borrow(inner) => format!("&{}", pretty_type(types, inner)),
        HirType::ArenaRef(inner, _) => format!("arena<{}>", pretty_type(types, inner)),
        // `Nullable(Unit)` is only built by the `null` literal and
        // null-propagation fallback — render it back as the literal
        // the user wrote (`null`) rather than the opaque internal
        // spelling `void?`.
        HirType::Nullable(inner) if matches!(**inner, HirType::Unit) => "null".into(),
        HirType::Nullable(inner) => format!("{}?", pretty_type(types, inner)),
        HirType::Array { elem, .. } => format!("Array<{}>", pretty_type(types, elem)),
        HirType::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(|t| pretty_type(types, t)).collect();
            format!("({})", parts.join(", "))
        }
        HirType::Range(inner) => format!("Range<{}>", pretty_type(types, inner)),
        HirType::Task(inner) => format!("Task<{}>", pretty_type(types, inner)),
        HirType::Future(inner) => format!("Future<{}>", pretty_type(types, inner)),
        HirType::Function(sig) => {
            let params: Vec<String> = sig.params.iter().map(|t| pretty_type(types, t)).collect();
            format!(
                "fn({}) : {}",
                params.join(", "),
                pretty_type(types, &sig.return_type)
            )
        }
        HirType::Vec {
            elem,
            lanes,
            signed,
        } => {
            // Unsigned lanes have no scalar spelling — print the `u<bits>`
            // surface name (`u8x16`), not the bit type's `i8`.
            let lane: String = if *signed {
                pretty_type(types, elem)
            } else {
                match **elem {
                    HirType::I8 => "u8".into(),
                    HirType::I16 => "u16".into(),
                    HirType::I32 => "u32".into(),
                    HirType::I64 => "u64".into(),
                    _ => pretty_type(types, elem),
                }
            };
            format!("{}x{}", lane, lanes)
        }
        HirType::Ptr(None) => "ptr".into(),
        HirType::Ptr(Some(inner)) => format!("ptr<{}>", pretty_type(types, inner)),
        // Renders as `T0`, `T1`, … — this surface should normally
        // only appear in internal-compiler diagnostics; sema
        // substitutes every `TypeParam` before user-visible output.
        HirType::TypeParam(idx) => format!("T{idx}"),
    }
}

/// Like [`pretty_type`] but resolves [`HirType::TypeParam`] indices against
/// `names` — the declared generic type-parameter names of the enclosing
/// function or class. Falls back to `T{idx}` when the index is out of range.
///
/// Used by the LSP to render generic-function signatures with their declared
/// names (`fn id<T>(x: T) : T`) instead of positional placeholders (`T0`).
/// The global [`pretty_type`] fallback stays in place for sema diagnostics
/// where no name context is available.
pub fn pretty_type_named(types: &[(TypeId, HirTypeDef)], ty: &HirType, names: &[String]) -> String {
    match ty {
        HirType::TypeParam(idx) => names
            .get(*idx as usize)
            .cloned()
            .unwrap_or_else(|| format!("T{idx}")),
        HirType::HeapOwned(inner) => format!("{}*", pretty_type_named(types, inner, names)),
        HirType::HeapShared(inner) => {
            format!("Shared<{}>", pretty_type_named(types, inner, names))
        }
        HirType::HeapWeak(inner) => {
            format!("Weak<{}>", pretty_type_named(types, inner, names))
        }
        HirType::Borrow(inner) => format!("&{}", pretty_type_named(types, inner, names)),
        HirType::ArenaRef(inner, _) => {
            format!("arena<{}>", pretty_type_named(types, inner, names))
        }
        HirType::Nullable(inner) if matches!(**inner, HirType::Unit) => "null".into(),
        HirType::Nullable(inner) => format!("{}?", pretty_type_named(types, inner, names)),
        HirType::Array { elem, .. } => {
            format!("Array<{}>", pretty_type_named(types, elem, names))
        }
        HirType::Tuple(elems) => {
            let parts: Vec<String> = elems
                .iter()
                .map(|t| pretty_type_named(types, t, names))
                .collect();
            format!("({})", parts.join(", "))
        }
        HirType::Range(inner) => format!("Range<{}>", pretty_type_named(types, inner, names)),
        HirType::Task(inner) => format!("Task<{}>", pretty_type_named(types, inner, names)),
        HirType::Future(inner) => format!("Future<{}>", pretty_type_named(types, inner, names)),
        HirType::Function(sig) => {
            let params: Vec<String> = sig
                .params
                .iter()
                .map(|t| pretty_type_named(types, t, names))
                .collect();
            format!(
                "fn({}) : {}",
                params.join(", "),
                pretty_type_named(types, &sig.return_type, names)
            )
        }
        HirType::Ptr(Some(inner)) => format!("ptr<{}>", pretty_type_named(types, inner, names)),
        // Non-compound or numeric compound variants carry no TypeParam — delegate.
        _ => pretty_type(types, ty),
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
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name.as_str(),
    })
}

#[cfg(test)]
mod tests {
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
                span: axle_diagnostics::Span::dummy(),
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
            elem: Box::new(HirType::I8),
            lanes: 16,
            signed: false,
        };
        assert_eq!(pretty_type(&[], &ty), "u8x16");
    }

    #[test]
    fn test_pretty_type_vec_signed_renders_i_prefix() {
        let ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 4,
            signed: true,
        };
        assert_eq!(pretty_type(&[], &ty), "i32x4");
    }

    #[test]
    fn test_pretty_type_nullable_unit_renders_null_literal() {
        // `Nullable(Unit)` is the `null` literal's type — render it as
        // the surface `null`, not `void?`.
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
        };
        let ty = HirType::Function(sig);
        assert_eq!(pretty_type(&[], &ty), "fn(i32, bool) : i64");
    }

    #[test]
    fn test_pretty_type_tuple() {
        let ty = HirType::Tuple(vec![HirType::I32, HirType::Bool]);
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
