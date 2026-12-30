//! What tearing an instance of a class down runs.
//!
//! The question has two forms, and answering one for the other is a leak or a
//! wrong `drop()`:
//!
//! | What is known of the object | Who asks | Answered by |
//! |---|---|---|
//! | its own class | a stack object, the end of a destructor | [`DtorIndex::of_exactly`] |
//! | the type of its owner: a field, a slot, a handle | every other release | [`DtorIndex::of_object`] |
//!
//! A teardown names a class and carries no call site, so a pass that follows
//! calls alone never sees the body it runs.
//!
//! Entry: a program whose type and function tables are settled. Exit: an index
//! never written again, so a pass that adds a destructor builds its own
//! afterwards.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::DTOR_SUFFIX;

use crate::program::HirProgram;

/// Class `TypeId` → the function a teardown of it runs.
#[derive(Debug, Default, Clone)]
pub struct DtorIndex {
    /// The class's own destructor, written or synthesised.
    by_class: HashMap<TypeId, FunctionId>,
    /// The program's [`HirProgram::class_teardown_fns`].
    by_runtime_class: HashMap<TypeId, FunctionId>,
}

impl DtorIndex {
    /// Index every destructor of `program`: by the kind of the function, then by
    /// the name of the class for one registered as a plain function.
    pub fn build(program: &HirProgram) -> Self {
        let mut by_class = HashMap::new();
        for function in &program.functions {
            if let Some(class) = function.kind.destructor_class() {
                let earlier = by_class.insert(class, function.id);
                assert!(earlier.is_none(), "two destructors for {class:?}");
            }
        }
        let by_name = program.member_by_class_name(DTOR_SUFFIX);
        for (class, def) in program.class_like() {
            if let Some(destructor) = by_name.get(def.name()) {
                by_class.entry(class).or_insert(*destructor);
            }
        }
        DtorIndex {
            by_class,
            by_runtime_class: program.class_teardown_fns.clone(),
        }
    }

    /// The destructor of an object of exactly `class`, or `None` when tearing one
    /// down runs nothing.
    pub fn of_exactly(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }

    /// What tears down an object owned under the type `class`, which may be a
    /// subclass of it: the function that asks the object its class when a subclass
    /// has more to release, the destructor of `class` otherwise.
    pub fn of_object(&self, class: TypeId) -> Option<FunctionId> {
        self.by_runtime_class
            .get(&class)
            .copied()
            .or_else(|| self.of_exactly(class))
    }

    /// Whether tearing an instance of `class` down runs anything.
    pub fn contains(&self, class: TypeId) -> bool {
        self.by_class.contains_key(&class)
    }

    /// Every class with a destructor, in no particular order.
    pub fn classes(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.by_class.keys().copied()
    }
}

impl HirProgram {
    /// The classes with a destructor, user-written **or** synthesised: a
    /// synthesised one releases owned fields exactly as a written one does.
    ///
    /// A class in this set is a **non-leaf owned graph**: it must never be
    /// arena-promoted (the arena reset skips per-object destructors), never
    /// counts as a stack-promotable leaf child, and its value cannot be
    /// released by a bare `free`: the destructor has to run first.
    ///
    /// Derived on demand rather than stamped, because `synth_destructors` adds
    /// to the set.
    pub fn destructor_classes(&self) -> HashSet<TypeId> {
        DtorIndex::build(self).classes().collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::naming;
    use axle_hir_core::verdict::HirFunctionKind;

    use super::*;
    use crate::program::{HirFunction, HirTypeDef};

    fn push_class(program: &mut HirProgram, name: &str) -> TypeId {
        program.push_type(HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        })
    }

    fn push_function(program: &mut HirProgram, name: &str, kind: HirFunctionKind) -> FunctionId {
        program.push_function(HirFunction {
            name: name.into(),
            kind,
            ..Default::default()
        })
    }

    fn destructor_of(class: TypeId) -> HirFunctionKind {
        HirFunctionKind::Destructor {
            class,
            self_param: ParamId::new(0),
        }
    }

    #[test]
    fn test_class_without_destructor_runs_nothing() {
        let mut program = HirProgram::new();
        let plain = push_class(&mut program, "Plain");
        let index = DtorIndex::build(&program);
        assert_eq!(index.of_exactly(plain), None);
        assert_eq!(index.of_object(plain), None);
        assert!(!index.contains(plain));
    }

    #[test]
    fn test_lone_class_answers_both_questions_alike() {
        let mut program = HirProgram::new();
        let class = push_class(&mut program, "Box");
        // A symbol the standard library build has already mangled.
        let destructor = push_function(&mut program, "axle_box_drop", destructor_of(class));
        let index = DtorIndex::build(&program);
        assert_eq!(index.of_exactly(class), Some(destructor));
        assert_eq!(index.of_object(class), Some(destructor));
    }

    #[test]
    fn test_plain_function_is_found_by_its_name() {
        let mut program = HirProgram::new();
        let class = push_class(&mut program, "Box");
        let name = naming::dtor_of("Box");
        let destructor = push_function(&mut program, &name, HirFunctionKind::Free);
        let index = DtorIndex::build(&program);
        assert_eq!(index.of_exactly(class), Some(destructor));
    }

    #[test]
    fn test_kind_wins_over_name() {
        let mut program = HirProgram::new();
        let class = push_class(&mut program, "Box");
        let name = naming::dtor_of("Box");
        push_function(&mut program, &name, HirFunctionKind::Free);
        let nominated = push_function(&mut program, "axle_box_drop", destructor_of(class));
        let index = DtorIndex::build(&program);
        assert_eq!(index.of_exactly(class), Some(nominated));
    }

    #[test]
    fn test_owner_typed_by_a_base_asks_the_object() {
        let mut program = HirProgram::new();
        let base = push_class(&mut program, "Base");
        let destructor = push_function(&mut program, "Base::__dtor", destructor_of(base));
        let asks = push_function(
            &mut program,
            &naming::class_teardown("Base"),
            HirFunctionKind::Free,
        );
        program.set_class_teardown_fns(HashMap::from([(base, asks)]));
        let index = DtorIndex::build(&program);
        assert_eq!(index.of_exactly(base), Some(destructor));
        assert_eq!(index.of_object(base), Some(asks));
        assert_eq!(index.classes().collect::<Vec<_>>(), vec![base]);
    }
}
