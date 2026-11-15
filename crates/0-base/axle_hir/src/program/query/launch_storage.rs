//! Which launch arguments are objects a task must own or co-own.
//!
//! A task or thread outlives the call that launched it, so an object it reads
//! must be kept alive by something that does not end with the launching frame:
//! a count (`Shared<T>`, `Weak<T>`) or the task itself (an `own` hand-over).
//! This is the type half of that rule; whether the *place* the argument comes
//! from is a borrow is the sema check's.
//!
//! Entry: a type. Exit: a verdict; nothing is written.
//!
//! Which way the line runs: a value struct, a `string` and a counted handle are
//! not objects here. A struct is copied into the argument block, a `string` is
//! released by the owned-string analysis, and a count keeps its own block alive.
//! Treating one as an object would refuse programs the runtime already keeps
//! sound, so the verdict errs towards accepting them.

use crate::program::HirProgram;
use crate::ty::HirType;

impl HirProgram {
    /// Whether a launch argument of type `ty` is a class object, a `dyn Trait`
    /// value or a dynamic array — storage whose owner is not a count. A stdlib
    /// handle is a registry index, not storage, and is not one.
    pub fn is_launch_object(&self, ty: &HirType) -> bool {
        let counted = ty.is_strong_refcounted() || ty.is_weak_handle();
        let bare = match ty {
            HirType::Nullable(inner) => inner.as_ref(),
            other => other,
        };
        !counted && (self.is_pointer_represented(ty) || bare.is_dynamic_array())
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::ids::TypeId;
    use crate::program::HirTypeDef;
    use crate::ty::ArraySize;

    fn class(name: &str) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    fn structure(name: &str) -> HirTypeDef {
        HirTypeDef::Struct {
            name: name.into(),
            fields: vec![],
            implements: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
        }
    }

    /// Ids of a class, a struct, a stdlib handle class and a trait, in a
    /// program that declares them.
    struct Types {
        program: HirProgram,
        class: TypeId,
        structure: TypeId,
        handle: TypeId,
        shape: TypeId,
    }

    fn types() -> Types {
        let mut program = HirProgram::new();
        program.push_type(class("Dummy"));
        let class_id = program.push_type(class("Node"));
        let structure_id = program.push_type(structure("Pair"));
        let handle = program.push_type(class("Latch"));
        let shape = program.push_type(HirTypeDef::Trait {
            name: "Shape".into(),
            type_params: vec![],
            methods: vec![],
            extends: vec![],
            span: Span::dummy(),
        });
        program.add_stdlib_handle_class(handle);
        Types {
            program,
            class: class_id,
            structure: structure_id,
            handle,
            shape,
        }
    }

    #[test]
    fn test_is_launch_object_a_class_in_either_spelling_is_an_object() {
        let t = types();
        assert!(t.program.is_launch_object(&HirType::User(t.class)));
        assert!(t
            .program
            .is_launch_object(&HirType::HeapOwned(Box::new(HirType::User(t.class)))));
        assert!(t
            .program
            .is_launch_object(&HirType::Nullable(Box::new(HirType::User(t.class)))));
    }

    #[test]
    fn test_is_launch_object_a_trait_value_and_a_dynamic_array_are_objects() {
        let t = types();
        let dyn_shape = HirType::TraitObject {
            trait_id: t.shape,
            args: vec![],
        };
        assert!(t.program.is_launch_object(&dyn_shape));
        let buffer = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        };
        assert!(t.program.is_launch_object(&buffer));
    }

    #[test]
    fn test_is_launch_object_a_counted_handle_is_not_an_object() {
        let t = types();
        let shared = HirType::HeapShared(Box::new(HirType::User(t.class)));
        let weak = HirType::HeapWeak(Box::new(HirType::User(t.class)));
        assert!(!t.program.is_launch_object(&shared));
        assert!(!t.program.is_launch_object(&weak));
        assert!(!t
            .program
            .is_launch_object(&HirType::Nullable(Box::new(shared))));
    }

    #[test]
    fn test_is_launch_object_values_and_stdlib_handles_are_not_objects() {
        let t = types();
        assert!(!t.program.is_launch_object(&HirType::User(t.structure)));
        assert!(!t.program.is_launch_object(&HirType::User(t.handle)));
        assert!(!t.program.is_launch_object(&HirType::I64));
        assert!(!t.program.is_launch_object(&HirType::String));
        assert!(!t.program.is_launch_object(&HirType::Bool));
    }
}
