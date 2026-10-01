//! Class-side queries on [`HirProgram`] — the taxonomy questions an analysis
//! asks of the type table before it can trust a field key.
//!
//! Entry: the frozen type and function tables. Exit: sets and iterators over
//! the class-like definitions. Nothing here mutates, and nothing here decides
//! anything about a *field* — the shape questions live on
//! [`HirTypeDef`](crate::HirTypeDef) itself.

use std::collections::HashSet;

use crate::ids::TypeId;
use crate::program::HirProgram;
use crate::program::HirTypeDef;

impl HirProgram {
    /// Every class-like definition, with its id — [`HirTypeDef::Class`] and
    /// its structural twin [`HirTypeDef::Exception`], the two shapes that
    /// carry a base and a field list.
    ///
    /// The shape a pass walking the type table wants: `types` holds structs,
    /// traits, enums and aliases too, and a pass that spelled the filter
    /// itself would also be spelling which variants count — a decision that
    /// belongs here, beside the taxonomy.
    pub fn class_like(&self) -> impl Iterator<Item = (TypeId, &HirTypeDef)> {
        self.types
            .iter()
            .filter(|(_, def)| def.class_fields().is_some())
            .map(|(id, def)| (*id, def))
    }

    /// The ids of every class named as somebody's base.
    ///
    /// A field of a base is keyed under the base's id in the base's own
    /// methods and under the subclass's id in a subclass's, so an analysis
    /// keying on `HirFieldExpr::origin` has to know which classes are bases
    /// before it can trust a key. Answered as a set because that is how the
    /// question is asked: *is this one*.
    pub fn base_class_ids(&self) -> HashSet<TypeId> {
        self.class_like()
            .filter_map(|(_, def)| def.base_class())
            .collect()
    }

    /// The ids of every class owning at least one function whose body is not
    /// in the HIR — a native shim, whose stores no walk of this program can
    /// see. An analysis that must observe every write to a class's fields
    /// has to drop such a class whole.
    ///
    /// Keyed on the property (`kind.class()` plus `is_native`) rather than on
    /// the class's `methods` list, which is one spelling of where such a
    /// function is registered: a constructor, a destructor and a method all
    /// answer the same `kind.class()`.
    pub fn classes_with_a_native_fn(&self) -> HashSet<TypeId> {
        self.functions
            .iter()
            .filter(|f| f.is_native)
            .filter_map(|f| f.kind.class())
            .collect()
    }

    /// The ids of every class a function whose body is not in the HIR can
    /// reach — named anywhere in its signature, at any depth.
    ///
    /// [`Self::classes_with_a_native_fn`] answers the *method* channel: the
    /// class owns the shim, so `kind.class()` names it. This answers the
    /// other one, and it is the one a `kind.class()` lookup cannot see —
    /// `extern "C" fn reset(b : Box) : void` owns nothing, and its body is
    /// free to replace `b`'s every field. An analysis that must observe every
    /// write to a class's fields has to drop such a class whole, exactly as it
    /// drops one owning a shim.
    ///
    /// A native's *return* type counts as much as a parameter: handing an
    /// instance back is handing out a reference the callee may keep.
    pub fn classes_reachable_from_a_native_fn(&self) -> HashSet<TypeId> {
        let mut out = HashSet::new();
        for f in self.functions.iter().filter(|f| f.is_native) {
            for p in &f.params {
                p.ty.collect_class_ids(&mut out);
            }
            f.return_type.collect_class_ids(&mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::ids::ParamId;
    use crate::program::{ClassFacts, HirField, HirFunction, HirFunctionKind};
    use crate::stdlib_metadata::Visibility;
    use crate::stmt::HirBlock;
    use crate::ty::{ArraySize, HirType};

    fn dyn_arr() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    fn field(name: &str) -> HirField {
        HirField {
            name: name.to_string(),
            ty: dyn_arr(),
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    fn class(name: &str, base: Option<TypeId>, fields: Vec<HirField>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.to_string(),
            base,
            traits: Vec::new(),
            fields,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: ClassFacts::default(),
            span: Span::dummy(),
        }
    }

    /// A program with a root class, a subclass, an exception, an alias and an
    /// enum — one of every shape the taxonomy has to tell apart.
    fn fixture() -> (HirProgram, TypeId, TypeId, TypeId) {
        let mut p = HirProgram::new();
        let root = p.push_type(class("Rows", None, vec![field("data")]));
        let sub = p.push_type(class("Wide", Some(root), Vec::new()));
        let exc = p.push_type(HirTypeDef::Exception {
            name: "Boom".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![field("payload")],
            methods: Vec::new(),
            span: Span::dummy(),
        });
        p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
            span: Span::dummy(),
        });
        p.push_type(HirTypeDef::Enum {
            name: "Colour".into(),
            backing: HirType::I32,
            variants: Vec::new(),
            implements: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        (p, root, sub, exc)
    }

    /// `class_like` is the shape filter: a class and an exception carry a
    /// field list and a base, an alias and an enum carry neither, and a pass
    /// that walked `types` raw would have to say so itself.
    #[test]
    fn test_class_like_yields_classes_and_exceptions_only() {
        let (p, root, sub, exc) = fixture();
        let ids: Vec<TypeId> = p.class_like().map(|(id, _)| id).collect();
        assert_eq!(ids, vec![root, sub, exc]);
    }

    /// Only the class somebody extends is a base. The subclass is not one,
    /// and neither is a class nobody extends — the distinction a field key
    /// keyed on the receiver's static type depends on.
    #[test]
    fn test_base_class_ids_names_the_extended_class_only() {
        let (p, root, sub, exc) = fixture();
        let bases = p.base_class_ids();
        assert!(bases.contains(&root));
        assert!(!bases.contains(&sub));
        assert!(!bases.contains(&exc));
        assert_eq!(bases.len(), 1);
    }

    /// A class owning a bodiless function is opaque to any walk of this
    /// program; one owning only ordinary functions is not. The verdict is
    /// keyed on `is_native` and `kind.class()`, so a constructor, a
    /// destructor and a method all reach it.
    #[test]
    fn test_classes_with_a_native_fn_names_the_owner_of_a_bodiless_function() {
        let (mut p, root, sub, _) = fixture();
        p.push_function(HirFunction {
            name: "shim".into(),
            kind: HirFunctionKind::Method {
                class: root,
                self_param: ParamId::new(0),
            },
            is_native: true,
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        p.push_function(HirFunction {
            name: "ordinary".into(),
            kind: HirFunctionKind::Method {
                class: sub,
                self_param: ParamId::new(0),
            },
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let opaque = p.classes_with_a_native_fn();
        assert!(opaque.contains(&root));
        assert!(!opaque.contains(&sub));
    }

    /// The two shape questions answer for the same two variants and `None`
    /// for the rest — a caller that read one and matched on the other would
    /// be reading two different taxonomies.
    #[test]
    fn test_class_fields_and_base_class_answer_for_the_same_shapes() {
        let (p, root, sub, exc) = fixture();
        assert_eq!(p.type_def(root).class_fields().map(<[_]>::len), Some(1));
        assert_eq!(p.type_def(sub).base_class(), Some(root));
        assert_eq!(p.type_def(exc).class_fields().map(<[_]>::len), Some(1));
        assert_eq!(p.type_def(exc).base_class(), None);

        // An alias and an enum answer `None` to both: a shape carrying no
        // field list carries no base either, which is what lets `class_like`
        // filter on one of the two and mean both.
        let taxonomy_agrees = p
            .types
            .iter()
            .filter(|(_, def)| def.class_fields().is_none())
            .all(|(_, def)| def.base_class().is_none());
        assert!(taxonomy_agrees);
    }
}
