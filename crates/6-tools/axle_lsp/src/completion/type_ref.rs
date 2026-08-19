//! Rendering of the pre-sema syntactic [`HirTypeRef`] surface.
//!
//! Distinct from `crate::render` (which renders resolved `HirType`): the
//! stdlib metadata carries shallow `HirTypeRef`s that never go through
//! sema, so they have no resolved-type equivalent and are spelled here.

use axle_hir::stdlib_metadata::HirTypeRef;

/// Render a stdlib export's syntactic type reference to its Axle spelling.
pub(crate) fn format_type_ref(t: &HirTypeRef) -> String {
    use HirTypeRef::*;
    match t {
        Void => "void".into(),
        Bool => "bool".into(),
        I8 => "i8".into(),
        I16 => "i16".into(),
        I32 => "i32".into(),
        I64 => "i64".into(),
        U8 => "u8".into(),
        U16 => "u16".into(),
        U32 => "u32".into(),
        U64 => "u64".into(),
        F32 => "f32".into(),
        F64 => "f64".into(),
        Char => "char".into(),
        String => "string".into(),
        User(name) => name.clone(),
        HeapOwned(inner) => format_type_ref(inner),
        HeapShared(inner) => format!("Shared<{}>", format_type_ref(inner)),
        ArenaRef(inner) => format!("arena<{}>", format_type_ref(inner)),
        Borrow(inner) => format!("&{}", format_type_ref(inner)),
        Nullable(inner) => format!("{}?", format_type_ref(inner)),
        Array { elem, size } => match size {
            Some(n) => format!("[{}; {}]", format_type_ref(elem), n),
            None => format!("[{}]", format_type_ref(elem)),
        },
        Tuple(parts) => {
            let inner: Vec<_> = parts.iter().map(format_type_ref).collect();
            format!("({})", inner.join(", "))
        }
        Range(inner) => format!("Range<{}>", format_type_ref(inner)),
        Task(inner) => format!("Task<{}>", format_type_ref(inner)),
        Future(inner) => format!("Future<{}>", format_type_ref(inner)),
        Ptr(None) => "ptr".into(),
        Ptr(Some(inner)) => format!("ptr<{}>", format_type_ref(inner)),
        TypeParam(idx) => format!("T{idx}"),
        Function {
            params,
            return_type,
            ..
        } => {
            let ps: Vec<_> = params.iter().map(format_type_ref).collect();
            format!("({}) => {}", ps.join(", "), format_type_ref(return_type))
        }
    }
}
