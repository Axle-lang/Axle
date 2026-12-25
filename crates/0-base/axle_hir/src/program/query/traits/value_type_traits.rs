//! The traits a struct or an enum declares, and the methods that answer them.
//!
//! A value type has no base, so it is asked directly where a class is asked up
//! its chain ([`HirProgram::declared_trait_closure`],
//! [`HirProgram::resolve_class_method_fid`]). Conformance and the boxing of a
//! value into a trait read the same two answers.

use axle_hir_core::ids::{FunctionId, TypeId};

use crate::program::query::queries::simple_method_name;
use crate::program::{self, HirProgram};

impl HirProgram {
    /// Every trait the value type `id` declares and every trait those extend,
    /// each once, in visit order. Empty when `id` is no value type.
    pub fn value_type_trait_closure(&self, id: TypeId) -> Vec<TypeId> {
        let mut closure = Vec::new();
        if !self.is_value_type(id) {
            return closure;
        }

        for &declared in self.type_def(id).declared_traits() {
            program::collect_trait_closure(self, declared, &mut closure);
        }
        closure
    }

    /// The method the value type `id` declares under the simple name `method`.
    /// `None` when `id` is no value type.
    pub fn resolve_value_method_fid(&self, id: TypeId, method: &str) -> Option<FunctionId> {
        if !self.is_value_type(id) {
            return None;
        }

        self.type_def(id)
            .method_slots()
            .iter()
            .copied()
            .find(|&fid| simple_method_name(&self.function(fid).name) == method)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::program::{DeclaredKind, HirFunction, HirTypeDef};
    use crate::stmt::HirBlock;

    fn declare_trait(program: &mut HirProgram, parents: &[TypeId]) -> TypeId {
        let mut def = HirTypeDef::reserved(DeclaredKind::Trait, "Contract", Span::dummy());
        if let HirTypeDef::Trait { extends, .. } = &mut def {
            extends.extend_from_slice(parents);
        }
        program.push_type(def)
    }

    /// A type of `kind` that declares `declared` and holds one method, `name`.
    fn declare(
        program: &mut HirProgram,
        kind: DeclaredKind,
        declared: &[TypeId],
        name: &str,
    ) -> (TypeId, FunctionId) {
        let fid = program.push_function(HirFunction {
            name: name.to_string(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let mut def = HirTypeDef::reserved(kind, "Pt", Span::dummy());
        if let HirTypeDef::Struct {
            traits, methods, ..
        }
        | HirTypeDef::Enum {
            traits, methods, ..
        }
        | HirTypeDef::Class {
            traits, methods, ..
        } = &mut def
        {
            traits.extend_from_slice(declared);
            methods.push(fid);
        }
        (program.push_type(def), fid)
    }

    #[test]
    fn test_value_type_trait_closure_lists_each_trait_once_across_a_diamond() {
        for kind in [DeclaredKind::Struct, DeclaredKind::Enum] {
            let mut program = HirProgram::new();
            let base = declare_trait(&mut program, &[]);
            let left = declare_trait(&mut program, &[base]);
            let right = declare_trait(&mut program, &[base]);
            let (value, _) = declare(&mut program, kind, &[left, right], "Pt.len");

            assert_eq!(program.value_type_trait_closure(value), [left, base, right]);
        }
    }

    #[test]
    fn test_value_type_trait_closure_of_a_class_is_empty() {
        let mut program = HirProgram::new();
        let contract = declare_trait(&mut program, &[]);
        let (class, _) = declare(&mut program, DeclaredKind::Class, &[contract], "Pt.len");

        assert!(program.value_type_trait_closure(class).is_empty());
    }

    #[test]
    fn test_resolve_value_method_fid_matches_the_simple_name_after_the_separator() {
        let mut program = HirProgram::new();
        let (point, len) = declare(&mut program, DeclaredKind::Struct, &[], "Pt.len");

        assert_eq!(program.resolve_value_method_fid(point, "len"), Some(len));
        assert_eq!(program.resolve_value_method_fid(point, "Pt.len"), None);
    }

    #[test]
    fn test_resolve_value_method_fid_matches_an_unqualified_name_whole() {
        let mut program = HirProgram::new();
        let (point, area) = declare(&mut program, DeclaredKind::Enum, &[], "area");

        assert_eq!(program.resolve_value_method_fid(point, "area"), Some(area));
    }

    #[test]
    fn test_resolve_value_method_fid_of_a_class_is_none() {
        let mut program = HirProgram::new();
        let (class, _) = declare(&mut program, DeclaredKind::Class, &[], "Pt.len");

        assert_eq!(program.resolve_value_method_fid(class, "len"), None);
    }
}
