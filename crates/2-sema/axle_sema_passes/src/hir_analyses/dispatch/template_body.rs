//! Per-function "is a generic-template body" analysis.
//!
//! Stamps [`axle_hir::program::HirFunction::is_template_body`] `true` on every
//! method (instance / static / ctor / dtor) whose owning class is an
//! **un-instantiated generic template** — a `HirTypeDef::Class` that
//! still carries `type_params` and no `type_args`. Those bodies hold
//! unsubstituted `TypeParam(i)` annotations with no LLVM mapping; sema's
//! `stdlib_class::instantiate` has already cloned a fully-substituted
//! instance per `Class<T1,…>` site, and only the instance is reachable.
//! An **abstract instance** — a class applied to a type parameter of the
//! template that names it (`Wrapper<T>` inside `Box<T>`) — is the same kind of
//! body: typed in the enclosing template's parameter space, replaced in each
//! `Box<C>` by `Wrapper<C>`, never emitted.
//!
//! It also stamps `true` on a generic **free function** (`fn id<T>(…)`) whose
//! own `type_params` are non-empty. Three shapes carry them: the abstract
//! template; a specialisation cut at an argument that was still a type
//! parameter of the calling template (`stdlib_class::instantiate::free_fn`),
//! typed in the caller's parameter space and re-cut once that space is
//! concrete (`instantiate::respecialise`); and a copy the substitution left
//! abstract. None can be emitted; the per-call instantiation with empty
//! `type_params` is.
//!
//! Codegen's pass 3 reads the stamped flag to skip body emission, instead
//! of re-deriving the "is this a template?" fact from the shape at emit time —
//! the shape decision stays in sema (CONV-001). A fully instantiated clone
//! (class carrying `type_args`, or a free fn with empty `type_params`) is
//! stamped `false` and emitted normally.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

/// Run the template-body analysis over every function in `program`,
/// writing the result to each [`axle_hir::program::HirFunction::is_template_body`].
///
/// Idempotent — a second invocation overwrites the previous result with
/// the same value provided the type table didn't change in between.
pub(crate) fn run(program: &mut HirProgram) {
    // Snapshot the set of un-instantiated template class ids first: a
    // `Class` with `type_params` non-empty and `type_args` empty. Taking
    // the set up front avoids borrowing `program.types` while iterating
    // `program.functions` mutably below.
    let template_classes: HashSet<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Class {
                type_params,
                type_args,
                ..
            } if !type_params.is_empty() && type_args.is_empty() => Some(*id),
            _ => None,
        })
        .collect();
    // An abstract instance (`Wrapper<T>` named inside `Box<T>`) has empty
    // `type_params` and non-empty `type_args`, so the shape above misses it;
    // its bodies are typed in the enclosing template's parameter space and no
    // emitted function may call them.
    let abstract_instances: HashSet<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, _)| program.class_is_abstract_instance(*id).then_some(*id))
        .collect();

    for f in program.functions.iter_mut() {
        let is_template = f
            .kind
            .class()
            .is_some_and(|class| {
                template_classes.contains(&class) || abstract_instances.contains(&class)
            })
            // A generic free function's abstract template carries its own
            // `type_params`; only its per-call instantiations (empty
            // `type_params`) emit.
            || !f.type_params.is_empty();
        f.set_is_template_body(is_template);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ParamId, TypeId};
    use axle_hir_core::positions::TypeParamIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
    use axle_hir::stmt::HirBlock;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn empty_body() -> HirBlock {
        HirBlock::new(vec![], sp())
    }

    /// `class Box<T> { … }` registered as an un-instantiated template:
    /// `type_params = [T]`, `type_args = []`.
    fn push_template_class(prog: &mut HirProgram) -> TypeId {
        prog.add_type(HirTypeDef::Class {
            name: "Box".into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            type_params: vec!["T".into()],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    /// `Box<i32>` registered as a fully-substituted instance:
    /// `type_params = []`, `type_args = [i32]`.
    fn push_instance_class(prog: &mut HirProgram, template: TypeId) -> TypeId {
        prog.add_type(HirTypeDef::Class {
            name: "Box<i32>".into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![HirType::I32],
            template_id: Some(template),
            span: sp(),
            facts: Default::default(),
        })
    }

    fn method_of(class: TypeId) -> HirFunction {
        HirFunction {
            name: "get".into(),
            kind: HirFunctionKind::Method {
                class,
                self_param: ParamId::new(0),
            },
            body: empty_body(),
            span: sp(),
            ..Default::default()
        }
    }

    #[test]
    fn test_template_class_method_is_stamped_template_body() {
        let mut prog = HirProgram::new();
        let template = push_template_class(&mut prog);
        prog.push_function(method_of(template));
        run(&mut prog);
        assert!(prog.functions[0].is_template_body);
    }

    #[test]
    fn test_instance_class_method_is_not_template_body() {
        let mut prog = HirProgram::new();
        let template = push_template_class(&mut prog);
        let instance = push_instance_class(&mut prog, template);
        prog.push_function(method_of(instance));
        run(&mut prog);
        assert!(!prog.functions[0].is_template_body);
    }

    /// `Box<T0>` — an instance whose argument is still a type parameter of the
    /// template naming it. It has empty `type_params` and non-empty
    /// `type_args`, so only the abstractness query stamps its methods.
    #[test]
    fn test_abstract_instance_method_is_stamped_template_body() {
        let mut prog = HirProgram::new();
        let template = push_template_class(&mut prog);
        let abstract_instance = prog.add_type(HirTypeDef::Class {
            name: "Box<T0>".into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![HirType::TypeParam(TypeParamIndex::new(0))],
            template_id: Some(template),
            span: sp(),
            facts: Default::default(),
        });
        prog.push_function(method_of(abstract_instance));
        run(&mut prog);
        assert!(prog.functions[0].is_template_body);
    }

    #[test]
    fn test_free_function_is_not_template_body() {
        let mut prog = HirProgram::new();
        push_template_class(&mut prog);
        prog.push_function(HirFunction {
            name: "free".into(),
            body: empty_body(),
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        assert!(!prog.functions[0].is_template_body);
    }

    #[test]
    fn test_run_is_idempotent() {
        let mut prog = HirProgram::new();
        let template = push_template_class(&mut prog);
        prog.push_function(method_of(template));
        run(&mut prog);
        run(&mut prog);
        assert!(prog.functions[0].is_template_body);
    }
}
