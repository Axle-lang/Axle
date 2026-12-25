//! The constructor and the destructor of every class, found by the class's name.
//!
//! A pass that follows calls needs this for the whole program at once, so each
//! index is one pass over the functions rather than a scan per class.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use crate::program::HirProgram;

impl HirProgram {
    /// Every class and exception that has a constructor, beside it.
    ///
    /// A class that declares several maps to the first: a later one carries its
    /// index in its name ([`naming::ctor_of_indexed`]).
    pub fn ctor_fid_by_class(&self) -> HashMap<TypeId, FunctionId> {
        let constructors = self.member_by_class_name(naming::CTOR_SUFFIX);

        self.class_like()
            .filter_map(|(class, def)| {
                let constructor = constructors.get(def.name())?;
                Some((class, *constructor))
            })
            .collect()
    }

    /// The function named `{class}{suffix}`, by class name, where `suffix` is
    /// [`naming::CTOR_SUFFIX`] or [`naming::DTOR_SUFFIX`].
    ///
    /// Only the functions that carry the suffix are entered: they are few beside
    /// the methods and free functions of a program.
    pub fn member_by_class_name(&self, suffix: &str) -> HashMap<&str, FunctionId> {
        self.functions
            .iter()
            .filter_map(|function| {
                let class = function.name.strip_suffix(suffix)?;
                Some((class, function.id))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::program::{DeclaredKind, HirFunction, HirTypeDef};
    use crate::stmt::HirBlock;

    fn declare(program: &mut HirProgram, kind: DeclaredKind, name: &str) -> TypeId {
        program.push_type(HirTypeDef::reserved(kind, name, Span::dummy()))
    }

    fn define(program: &mut HirProgram, name: &str) -> FunctionId {
        program.push_function(HirFunction {
            name: name.to_string(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        })
    }

    /// A class without a constructor and a struct with one are both left out.
    #[test]
    fn test_ctor_fid_by_class_maps_a_class_to_its_constructor_only() {
        let mut program = HirProgram::new();
        let ctor = define(&mut program, &naming::ctor_of("Box"));
        define(&mut program, &naming::ctor_of("Point"));
        let boxed = declare(&mut program, DeclaredKind::Class, "Box");
        declare(&mut program, DeclaredKind::Class, "Bare");
        declare(&mut program, DeclaredKind::Struct, "Point");

        assert_eq!(program.ctor_fid_by_class(), HashMap::from([(boxed, ctor)]));
    }

    #[test]
    fn test_ctor_fid_by_class_maps_an_exception_by_its_constructor_name() {
        let mut program = HirProgram::new();
        let ctor = define(&mut program, &naming::ctor_of("Oops"));
        let oops = declare(&mut program, DeclaredKind::Exception, "Oops");

        assert_eq!(program.ctor_fid_by_class(), HashMap::from([(oops, ctor)]));
    }

    #[test]
    fn test_ctor_fid_by_class_of_an_overloaded_constructor_is_the_first() {
        let mut program = HirProgram::new();
        let first = define(&mut program, &naming::ctor_of_indexed("Box", 0));
        define(&mut program, &naming::ctor_of_indexed("Box", 1));
        let boxed = declare(&mut program, DeclaredKind::Class, "Box");

        assert_eq!(program.ctor_fid_by_class(), HashMap::from([(boxed, first)]));
    }

    /// A member is found under its class's whole name, module included, and each
    /// suffix lists its own members alone.
    #[test]
    fn test_member_by_class_name_lists_only_the_members_with_the_suffix() {
        const QUALIFIED: &str = "geometry::Box";
        let mut program = HirProgram::new();
        let ctor = define(&mut program, &naming::ctor_of(QUALIFIED));
        let dtor = define(&mut program, &naming::dtor_of(QUALIFIED));
        define(&mut program, "take");

        assert_eq!(
            program.member_by_class_name(naming::CTOR_SUFFIX),
            HashMap::from([(QUALIFIED, ctor)])
        );
        assert_eq!(
            program.member_by_class_name(naming::DTOR_SUFFIX),
            HashMap::from([(QUALIFIED, dtor)])
        );
    }
}
