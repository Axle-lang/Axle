//! Collect the `Named { name }` references inside an `AxleType` tree.
//!
//! Drives lazy stdlib-class synthesis in [`super::resolve_type`]: every
//! referenced name is synthesised from stdlib metadata before the
//! read-only resolver runs.

use axle_ast::AxleType;

/// Walk an `AxleType` tree and collect every `Named { name }` it
/// contains (including nested in `Pointer` / `Array` / `Nullable` /
/// `Range` / `Future` / `Tuple` / `Function` wrappers).
pub(super) fn collect_named_refs(ty: &AxleType, out: &mut Vec<String>) {
    match ty {
        AxleType::Named { name, generic_args } => {
            out.push(name.clone());
            for g in generic_args {
                collect_named_refs(g, out);
            }
        }
        AxleType::Pointer(Some(inner)) => collect_named_refs(inner, out),
        AxleType::Pointer(None) => {}
        AxleType::Nullable(inner)
        | AxleType::Range(inner)
        | AxleType::Future(inner)
        | AxleType::AsyncFuture(inner) => collect_named_refs(inner, out),
        AxleType::Array { element_type, .. } => collect_named_refs(element_type, out),
        AxleType::Tuple(elems) => {
            for e in elems {
                collect_named_refs(e, out);
            }
        }
        AxleType::Function {
            params,
            return_type,
            ..
        } => {
            for p in params {
                collect_named_refs(p, out);
            }
            collect_named_refs(return_type, out);
        }
        _ => {}
    }
}
