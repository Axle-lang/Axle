//! Recursive questions about what a [`HirType`] contains, answered by a walk
//! over the type tree.
//!
//! Exit invariant: `contained_types` is exhaustive, so a new variant declares
//! what it contains before any recursive question can stop descending into it.

use std::iter;

use crate::ty::HirType;

/// Recursive questions about what a type *contains* — the ones a walk
/// over the type tree answers, rather than a look at its outermost
/// constructor.
impl HirType {
    /// `true` when a `Weak<T>` appears anywhere in this type.
    ///
    /// A weak reference is a non-owning view, so a pass that has to know
    /// whether a value participates in the weak/strong protocol has to
    /// look through every wrapper, element and field type to find one.
    pub fn mentions_weak(&self) -> bool {
        if matches!(self, HirType::HeapWeak(_)) {
            return true;
        }
        self.contained_types().iter().any(|t| t.mentions_weak())
    }

    /// `true` when a type parameter appears anywhere in this type — the
    /// question that separates a generic template from an instantiation.
    pub fn contains_type_param(&self) -> bool {
        if matches!(self, HirType::TypeParam(_)) {
            return true;
        }
        self.contained_types()
            .iter()
            .any(|t| t.contains_type_param())
    }

    /// `true` when `HirType::Error` appears anywhere in this type — the
    /// question that separates a program sema left clean from one it refused.
    pub fn contains_error(&self) -> bool {
        if matches!(self, HirType::Error) {
            return true;
        }
        self.contained_types().iter().any(|t| t.contains_error())
    }

    /// The types this one is built out of, one level down.
    ///
    /// A `User(id)` is **not** expanded: its fields live in the program,
    /// not in the type, and a walker that needs them says so by asking
    /// the program. Enumerated with no wildcard, so a new variant has to
    /// declare what it contains before a recursive question can silently
    /// stop descending into it.
    pub fn contained_types(&self) -> Vec<&HirType> {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _)
            | HirType::Nullable(inner)
            | HirType::Array { elem: inner, .. }
            | HirType::Range(inner)
            | HirType::Future(inner)
            | HirType::Vec { elem: inner, .. } => vec![inner],
            HirType::Ptr(inner) => inner.iter().map(|b| b.as_ref()).collect(),
            HirType::Tuple(parts) => parts.iter().collect(),
            // The arguments live in the type, so a walk must descend into them:
            // `Source<T>` in a contract names a type parameter.
            HirType::TraitObject { args, .. } => args.iter().collect(),
            HirType::Function(sig) => sig
                .params
                .iter()
                .chain(iter::once(sig.return_type.as_ref()))
                .collect(),
            // The window carries no type of its own to descend into.
            HirType::Bounded { .. }
            | HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::String
            | HirType::Unit
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TypeId;
    use crate::positions::TypeParamIndex;

    #[test]
    fn test_contains_type_param_finds_one_under_any_nesting() {
        let nested =
            |inner: HirType| HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(inner))));
        assert!(HirType::TypeParam(TypeParamIndex::new(0)).contains_type_param());
        assert!(nested(HirType::TypeParam(TypeParamIndex::new(1))).contains_type_param());
        assert!(
            HirType::Ptr(Some(Box::new(HirType::TypeParam(TypeParamIndex::new(2)))))
                .contains_type_param()
        );

        assert!(!nested(HirType::String).contains_type_param());
        assert!(!HirType::User(TypeId::new(1)).contains_type_param());
    }
}
