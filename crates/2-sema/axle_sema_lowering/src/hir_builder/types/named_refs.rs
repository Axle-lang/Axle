//! Collect the `Named { name }` references inside an `AxleType` tree.
//!
//! Drives lazy stdlib-class synthesis in [`super::resolve_type`]: every
//! referenced name is synthesised from stdlib metadata before the
//! read-only resolver runs.

use axle_ast::types::AxleType;

/// Walk an `AxleType` tree and collect every `Named { name }` it
/// contains (including nested in `Pointer` / `Array` / `Nullable` /
/// `Range` / `Future` / `Tuple` / `Function` wrappers).
pub(super) fn collect_named_refs(ty: &AxleType, out: &mut Vec<String>) {
    match ty {
        AxleType::Named {
            name, generic_args, ..
        } => {
            out.push(name.clone());
            for g in generic_args {
                collect_named_refs(g, out);
            }
        }
        AxleType::Pointer(Some(inner)) => collect_named_refs(inner, out),
        AxleType::Pointer(None) => {}
        AxleType::Nullable(inner) | AxleType::Range(inner) | AxleType::Future(inner) => {
            collect_named_refs(inner, out)
        }
        AxleType::Array { element_type, .. } => collect_named_refs(element_type, out),
        AxleType::Tuple(elems, _) => {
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
        // A SIMD lane is a primitive, but descend anyway so a
        // named lane is synthesised rather than silently missed.
        AxleType::Simd { lane, .. } => collect_named_refs(lane, out),
        // The base is a primitive; descending keeps the walk total.
        AxleType::Bounded { base, .. } => collect_named_refs(base, out),
        // Leaves carry no named reference. Enumerated (no `_`) so a
        // new `AxleType` variant bearing a named sub-type breaks
        // compilation here instead of being silently skipped.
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
        | AxleType::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(n: &str) -> AxleType {
        AxleType::Named {
            name: n.to_string(),
            generic_args: vec![],
        }
    }

    #[test]
    fn test_collect_named_refs_bare_name() {
        let mut out = Vec::new();
        collect_named_refs(&named("Foo"), &mut out);
        assert_eq!(out, vec!["Foo".to_string()]);
    }

    #[test]
    fn test_collect_named_refs_nested_generic_args() {
        let ty = AxleType::Named {
            name: "ArrayList".to_string(),
            generic_args: vec![named("Bar")],
        };
        let mut out = Vec::new();
        collect_named_refs(&ty, &mut out);
        assert_eq!(out, vec!["ArrayList".to_string(), "Bar".to_string()]);
    }

    #[test]
    fn test_collect_named_refs_descends_wrappers() {
        let ty = AxleType::Nullable(Box::new(AxleType::Array {
            element_type: Box::new(named("Baz")),
            size: None,
        }));
        let mut out = Vec::new();
        collect_named_refs(&ty, &mut out);
        assert_eq!(out, vec!["Baz".to_string()]);
    }

    #[test]
    fn test_collect_named_refs_primitive_collects_nothing() {
        let mut out = Vec::new();
        collect_named_refs(&AxleType::I32, &mut out);
        collect_named_refs(&AxleType::Pointer(None), &mut out);
        collect_named_refs(
            &AxleType::Simd {
                lane: Box::new(AxleType::I8),
                lanes: 16,
            },
            &mut out,
        );
        assert!(out.is_empty());
    }
}
