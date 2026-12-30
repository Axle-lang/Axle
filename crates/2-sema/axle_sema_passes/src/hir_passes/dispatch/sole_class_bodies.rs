//! The one body a trait call on a class-typed receiver can run.
//!
//! A bounded generic body calls through its type parameter as a
//! [`axle_hir::expr::HirCallTarget::TraitMethod`]; after instantiation the receiver is
//! a known class `C` and the call still dispatches on the receiver's runtime
//! `__type_id`. The dynamic type is `C` or one of its descendants, so when every
//! one of those that declares the trait runs the same body for the method,
//! the dispatch has a single answer and the call can be static.
//!
//! The answer is read off the dispatch rows
//! ([`axle_sema_facts::call::trait_rows::build_table`]), the table
//! codegen's `switch` is built from, so this table and the dispatch cannot
//! disagree about which body a class runs.
//!
//! Which way it errs: a method any descendant overrides, or a row that is
//! absent, gets no entry and the call keeps its dynamic dispatch. Static
//! dispatch is what lets the ownership walks prove what the callee returns, so
//! declining here costs a leak, never a release.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_facts::call::trait_rows;

/// `(trait, method index, class)` → the body every instance of `class` and of its
/// descendants runs for that trait method.
#[derive(Default)]
pub(super) struct SoleClassBodies {
    bodies: HashMap<(TypeId, usize, TypeId), FunctionId>,
}

impl SoleClassBodies {
    /// Read the table off `program`.
    pub(super) fn of(program: &HirProgram) -> Self {
        let rows = trait_rows::build_table(program);
        let descendants = Descendants::of(program);
        let mut bodies = HashMap::new();
        for ((trait_id, class), row) in &rows {
            for (index, body) in row.iter().enumerate() {
                let agreed = descendants.of_class(*class).iter().all(|descendant| {
                    rows.get(&(*trait_id, *descendant))
                        .is_none_or(|other| other.get(index) == Some(body))
                });
                if agreed {
                    bodies.insert((*trait_id, index, *class), *body);
                }
            }
        }
        Self { bodies }
    }

    /// The only body `class` can run for method `method_index` of `trait_id`.
    pub(super) fn get(
        &self,
        trait_id: TypeId,
        method_index: TraitMethodIndex,
        class: TypeId,
    ) -> Option<FunctionId> {
        self.bodies
            .get(&(trait_id, method_index.index(), class))
            .copied()
    }
}

/// Every class's strict descendants, by [`TypeId`].
struct Descendants {
    by_class: HashMap<TypeId, Vec<TypeId>>,
}

impl Descendants {
    fn of(program: &HirProgram) -> Self {
        let mut children: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
        for (id, def) in &program.types {
            if let HirTypeDef::Class {
                base: Some(base), ..
            } = def
            {
                children.entry(*base).or_default().push(*id);
            }
        }
        let mut by_class = HashMap::new();
        for (id, def) in &program.types {
            if matches!(def, HirTypeDef::Class { .. }) {
                let mut below = Vec::new();
                let mut pending = children.get(id).cloned().unwrap_or_default();
                while let Some(next) = pending.pop() {
                    below.push(next);
                    pending.extend(children.get(&next).into_iter().flatten().copied());
                }
                by_class.insert(*id, below);
            }
        }
        Self { by_class }
    }

    fn of_class(&self, class: TypeId) -> &[TypeId] {
        self.by_class.get(&class).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::{HirFunction, HirTraitMethod};
    use axle_hir::stmt::HirBlock;

    use super::*;

    const FIRST_METHOD: u32 = 0;

    fn method_fn(class: &str, method: &str) -> HirFunction {
        HirFunction {
            name: naming::llvm_name(class, method),
            return_type: HirType::I32,
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        }
    }

    fn reader() -> HirTypeDef {
        HirTypeDef::Trait {
            name: "Reader".into(),
            type_params: Vec::new(),
            methods: vec![HirTraitMethod {
                name: "read".into(),
                receiver: None,
                params: Vec::new(),
                return_type: HirType::I32,
                throws: Vec::new(),
                span: Span::dummy(),
                has_default: false,
            }],
            extends: Vec::new(),
            span: Span::dummy(),
        }
    }

    fn class(
        name: &str,
        base: Option<TypeId>,
        traits: Vec<TypeId>,
        methods: Vec<FunctionId>,
    ) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base,
            traits,
            fields: Vec::new(),
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    /// `Base : Reader`, `Derived extends Base`; `Derived` declares its
    /// own `read` when `overrides`.
    fn hierarchy(overrides: bool) -> (HirProgram, TypeId, TypeId, TypeId, FunctionId) {
        let mut p = HirProgram::new();
        let reader = p.push_type(reader());
        let read = p.push_function(method_fn("Base", "read"));
        let base = p.push_type(class("Base", None, vec![reader], vec![read]));
        let derived_methods = if overrides {
            vec![p.push_function(method_fn("Derived", "read"))]
        } else {
            Vec::new()
        };
        let derived = p.push_type(class("Derived", Some(base), Vec::new(), derived_methods));
        (p, reader, base, derived, read)
    }

    #[test]
    fn test_get_a_body_every_descendant_shares_is_the_sole_body() {
        let (p, reader, base, derived, read) = hierarchy(false);
        let bodies = SoleClassBodies::of(&p);
        assert_eq!(
            bodies.get(reader, TraitMethodIndex::new(FIRST_METHOD), base),
            Some(read)
        );
        assert_eq!(
            bodies.get(reader, TraitMethodIndex::new(FIRST_METHOD), derived),
            Some(read)
        );
    }

    #[test]
    fn test_get_an_overridden_method_has_no_sole_body_on_the_base() {
        let (p, reader, base, derived, _) = hierarchy(true);
        let bodies = SoleClassBodies::of(&p);
        assert_eq!(
            bodies.get(reader, TraitMethodIndex::new(FIRST_METHOD), base),
            None,
            "a Base-typed receiver may hold a Derived, which runs another body"
        );
        assert!(
            bodies
                .get(reader, TraitMethodIndex::new(FIRST_METHOD), derived)
                .is_some(),
            "nothing is below Derived, so its own body is the only one"
        );
    }

    #[test]
    fn test_get_a_class_the_trait_does_not_reach_has_no_body() {
        let mut p = HirProgram::new();
        let reader = p.push_type(reader());
        let loner = p.push_type(class("Loner", None, Vec::new(), Vec::new()));
        assert_eq!(
            SoleClassBodies::of(&p).get(reader, TraitMethodIndex::new(FIRST_METHOD), loner),
            None
        );
    }
}
