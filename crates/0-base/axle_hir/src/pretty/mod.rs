//! User-facing rendering of HIR types, and the `--emit=hir` dump of a whole
//! program. Both read the program-level type table and nothing else, so a
//! late-pass checker can format a diagnostic without holding the lowering
//! context, and the tools can print a program without running sema.
//!
//! ★ KEY INVARIANT: diagnostics never embed `format!("{:?}", ty)`
//!   output. Render a type through this module.
//!
//! Recurses through pointer / collection wrappers so a
//! `HeapShared(User(TypeId(3)))` shows as `Shared<Point>`. An owned object is
//! spelled as the program spells it, `Account`; the dump and the introspection
//! tools, which show storage, spell it `Account*` ([`pretty_stored_type`]).
//!
//! `axle_internal_lint`'s `diag-message-inline` enforces zero `{:?}` on
//! types in user-facing strings.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::TypeParamIndex;
use axle_hir_core::ty::{ArraySize, HirType};

use crate::program::HirTypeDef;

mod hir_dump;
pub use hir_dump::{pretty_expr, pretty_hir, pretty_hir_with, DumpDetail};

/// Pretty-print a [`HirType`] for user-facing diagnostics. `TypeParam`s
/// render as positional `T0`, `T1`, … — this surface should normally only
/// appear in internal-compiler diagnostics; sema substitutes every
/// `TypeParam` before user-visible output.
pub fn pretty_type(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> String {
    pretty_with(types, ty, Spelling::Source, &|idx| format!("T{idx}"))
}

/// [`pretty_type`] with every owned allocation marked `*`, for a reader who asks
/// how a value is held rather than how its type is written.
pub fn pretty_stored_type(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> String {
    pretty_with(types, ty, Spelling::Storage, &|idx| format!("T{idx}"))
}

/// Whom a rendered type is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// The author of the program: a class is always held by reference, so its
    /// name alone is its type.
    Source,
    /// The reader of a dump, where owning and naming an object are two things.
    Storage,
}

/// The template name and the arguments of a generic instance. Its registered name
/// is an identity, spelled for the name table; a reader is shown the arguments
/// as the rest of the type is shown.
fn instance_arguments(types: &[(TypeId, HirTypeDef)], id: TypeId) -> Option<(&str, &[HirType])> {
    let (_, def) = types.iter().find(|(known, _)| *known == id)?;
    let (HirTypeDef::Class {
        name, type_args, ..
    }
    | HirTypeDef::Struct {
        name, type_args, ..
    }) = def
    else {
        return None;
    };
    let template = name.split('<').next()?;
    (!type_args.is_empty()).then_some((template, type_args.as_slice()))
}

/// Whether `ty` names an object, whose owner the source does not mark.
fn names_an_object(types: &[(TypeId, HirTypeDef)], ty: &HirType) -> bool {
    let HirType::User(id) = ty else {
        return false;
    };
    types.iter().any(|(known, def)| {
        known == id && matches!(def, HirTypeDef::Class { .. } | HirTypeDef::Exception { .. })
    })
}

/// Like [`pretty_type`] but resolves [`HirType::TypeParam`] indices against
/// `names` — the declared generic type-parameter names of the enclosing
/// function or class. Falls back to `T{idx}` when the index is out of range.
///
/// Used by the LSP to render generic-function signatures with their declared
/// names (`fn id<T>(x: T) : T`) instead of positional placeholders (`T0`).
pub fn pretty_type_named(types: &[(TypeId, HirTypeDef)], ty: &HirType, names: &[String]) -> String {
    pretty_with(types, ty, Spelling::Source, &|idx| {
        names
            .get(idx.index())
            .cloned()
            .unwrap_or_else(|| format!("T{idx}"))
    })
}

/// The single type-rendering recursion, parameterised by how a
/// [`HirType::TypeParam`] index is spelled (`render_param`). [`pretty_type`]
/// spells it positionally; [`pretty_type_named`] resolves it to a declared
/// name.
///
/// Threading one closure through every compound arm keeps a nested
/// `TypeParam` (e.g. inside a `Vec` lane) rendered the same way at any depth,
/// rather than reverting to positional at the first non-name-aware arm.
fn pretty_with(
    types: &[(TypeId, HirTypeDef)],
    ty: &HirType,
    spelling: Spelling,
    render_param: &dyn Fn(TypeParamIndex) -> String,
) -> String {
    let rec = |inner: &HirType| pretty_with(types, inner, spelling, render_param);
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
        HirType::User(id) => match instance_arguments(types, *id) {
            Some((template, args)) => {
                let parts: Vec<String> = args.iter().map(&rec).collect();
                format!("{template}<{}>", parts.join(", "))
            }
            None => pretty_type_id(types, *id),
        },

        // In the source form the user wrote: `Source<i32>`.
        HirType::TraitObject { trait_id, args } => {
            let parts: Vec<String> = args.iter().map(&rec).collect();
            format!("{}<{}>", pretty_type_id(types, *trait_id), parts.join(", "))
        }
        HirType::HeapOwned(inner) => match spelling {
            Spelling::Source if names_an_object(types, inner) => rec(inner),
            Spelling::Source | Spelling::Storage => format!("{}*", rec(inner)),
        },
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
            // Only a nullable element needs the parentheses; every other element
            // type prints bare, so the remaining shapes share one arm.
            #[allow(clippy::wildcard_enum_match_arm)]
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
        HirType::Bounded { base, window } => {
            format!("{}<{}>", rec(base), window.written(base.int_kind()))
        }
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

/// What a diagnostic names a type whose id the program table does not hold.
/// The internal `TypeId(N)` form never reaches a user (CONV-009).
pub const UNRESOLVED_TYPE_NAME: &str = "<unresolved type>";

/// Render a [`TypeId`] for user-facing diagnostics: declared name
/// if available, [`UNRESOLVED_TYPE_NAME`] if the id hasn't been
/// registered yet.
pub fn pretty_type_id(types: &[(TypeId, HirTypeDef)], id: TypeId) -> String {
    type_name(types, id)
        .map(str::to_owned)
        .unwrap_or_else(|| UNRESOLVED_TYPE_NAME.to_owned())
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
    use axle_hir_core::positions::TypeParamIndex;
    use axle_hir_core::ty::FnAbi;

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
                traits: vec![],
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
    fn unregistered_user_type_never_shows_the_internal_id() {
        let rendered = pretty_type(&[], &HirType::User(TypeId::new(99)));
        assert_eq!(rendered, UNRESOLVED_TYPE_NAME);
        assert!(!rendered.contains("TypeId"));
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
        let sig = axle_hir_core::ty::FunctionSig {
            params: vec![HirType::I32, HirType::Bool],
            return_type: Box::new(HirType::I64),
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
        assert_eq!(
            pretty_type_named(&[], &HirType::TypeParam(TypeParamIndex::new(0)), &names),
            "T"
        );
        assert_eq!(
            pretty_type_named(&[], &HirType::TypeParam(TypeParamIndex::new(1)), &names),
            "U"
        );
    }

    #[test]
    fn test_pretty_type_named_falls_back_when_idx_out_of_range() {
        assert_eq!(
            pretty_type_named(&[], &HirType::TypeParam(TypeParamIndex::new(5)), &[]),
            "T5"
        );
    }

    #[test]
    fn test_pretty_type_named_survives_into_vec_lane() {
        // A named `TypeParam` nested in a `Vec` lane keeps its declared name:
        // the one recursion threads the renderer through every arm, so no arm
        // can fall back to the unnamed `T0` spelling.
        let names = vec!["T".to_string()];
        let ty = HirType::Vec {
            elem: Box::new(HirType::TypeParam(TypeParamIndex::new(0))),
            lanes: 4,
        };
        assert_eq!(pretty_type_named(&[], &ty, &names), "Tx4");
    }

    #[test]
    fn test_pretty_type_every_primitive_renders_to_a_distinct_nonempty_name() {
        let primitives = [
            HirType::I8,
            HirType::I16,
            HirType::I32,
            HirType::I64,
            HirType::U8,
            HirType::U16,
            HirType::U32,
            HirType::U64,
            HirType::F32,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
            HirType::String,
            HirType::Unit,
        ];
        let names: std::collections::HashSet<String> =
            primitives.iter().map(|ty| pretty_type(&[], ty)).collect();
        assert!(names.iter().all(|name| !name.is_empty()));
        assert_eq!(names.len(), primitives.len());
    }

    #[test]
    fn test_pretty_type_signed_and_unsigned_of_each_width_render_differently() {
        let pairs = [
            (HirType::I8, HirType::U8),
            (HirType::I16, HirType::U16),
            (HirType::I32, HirType::U32),
            (HirType::I64, HirType::U64),
        ];
        for (signed, unsigned) in pairs {
            assert_ne!(pretty_type(&[], &signed), pretty_type(&[], &unsigned));
        }
    }

    #[test]
    fn test_pretty_type_heap_wrappers_each_keep_their_own_spelling() {
        let owned = HirType::HeapOwned(Box::new(HirType::I32));
        let shared = HirType::HeapShared(Box::new(HirType::I32));
        let weak = HirType::HeapWeak(Box::new(HirType::I32));
        let borrow = HirType::Borrow(Box::new(HirType::I32));
        assert_eq!(pretty_type(&[], &owned), "i32*");
        assert_eq!(pretty_type(&[], &shared), "Shared<i32>");
        assert_eq!(pretty_type(&[], &weak), "Weak<i32>");
        assert_eq!(pretty_type(&[], &borrow), "&i32");
    }

    #[test]
    fn test_pretty_type_raw_pointer_with_and_without_a_pointee_differ() {
        let bare = HirType::Ptr(None);
        let typed = HirType::Ptr(Some(Box::new(HirType::I32)));
        assert_eq!(pretty_type(&[], &bare), "ptr");
        assert_eq!(pretty_type(&[], &typed), "ptr<i32>");
    }

    #[test]
    fn test_pretty_type_zero_length_static_array_renders_its_zero_bound() {
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(0),
        };
        assert_eq!(pretty_type(&[], &ty), "i32[0]");
    }

    #[test]
    fn test_pretty_type_static_array_at_i32_max_renders_the_bound_not_a_placeholder() {
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(2147483647),
        };
        assert_eq!(pretty_type(&[], &ty), "i32[2147483647]");
    }

    #[test]
    fn test_pretty_type_dynamic_and_static_arrays_of_one_element_differ() {
        let dynamic = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let fixed = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(3),
        };
        assert_eq!(pretty_type(&[], &dynamic), "i32[]");
        assert_eq!(pretty_type(&[], &fixed), "i32[3]");
    }

    #[test]
    fn test_pretty_type_null_literal_type_and_void_differ() {
        let null_type = HirType::Nullable(Box::new(HirType::Unit));
        assert_eq!(pretty_type(&[], &null_type), "null");
        assert_eq!(pretty_type(&[], &HirType::Unit), "void");
    }

    #[test]
    fn test_pretty_type_range_future_and_tuple_each_render_their_wrapper() {
        let range = HirType::Range(Box::new(HirType::I64));
        let future = HirType::Future(Box::new(HirType::I64));
        let tuple = HirType::Tuple(vec![HirType::I64].into());
        assert_eq!(pretty_type(&[], &range), "Range<i64>");
        assert_eq!(pretty_type(&[], &future), "Future<i64>");
        assert_eq!(pretty_type(&[], &tuple), "(i64)");
    }

    #[test]
    fn test_pretty_type_vector_lane_count_is_part_of_the_name() {
        let four = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
        };
        let eight = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 8,
        };
        assert_eq!(pretty_type(&[], &four), "f32x4");
        assert_eq!(pretty_type(&[], &eight), "f32x8");
    }

    #[test]
    fn test_pretty_type_unnamed_type_param_falls_back_to_its_index() {
        assert_eq!(
            pretty_type(&[], &HirType::TypeParam(TypeParamIndex::new(7))),
            "T7"
        );
    }

    #[test]
    fn test_pretty_type_function_parameter_and_return_are_not_interchangeable() {
        let sig = |param: HirType, ret: HirType| {
            HirType::Function(axle_hir_core::ty::FunctionSig {
                params: vec![param],
                return_type: Box::new(ret),
                is_variadic: false,
                abi: FnAbi::Axle,
            })
        };
        let widening_return = sig(HirType::I32, HirType::I64);
        let widening_param = sig(HirType::I64, HirType::I32);
        assert_eq!(pretty_type(&[], &widening_return), "fn(i32) : i64");
        assert_eq!(pretty_type(&[], &widening_param), "fn(i64) : i32");
    }

    #[test]
    fn test_pretty_type_two_declared_types_render_their_own_names() {
        let declared = |name: &str| HirTypeDef::Struct {
            name: name.into(),
            fields: vec![],
            traits: vec![],
            methods: vec![],
            span: Span::dummy(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        };
        let types = vec![
            (TypeId::new(0), declared("Point")),
            (TypeId::new(1), declared("Vec2")),
        ];
        assert_eq!(pretty_type(&types, &HirType::User(TypeId::new(0))), "Point");
        assert_eq!(pretty_type(&types, &HirType::User(TypeId::new(1))), "Vec2");
    }

    #[test]
    fn test_pretty_type_named_wraps_named_param_in_pointer() {
        let names = vec!["T".to_string()];
        assert_eq!(
            pretty_type_named(
                &[],
                &HirType::HeapOwned(Box::new(HirType::TypeParam(TypeParamIndex::new(0)))),
                &names,
            ),
            "T*"
        );
    }
}
