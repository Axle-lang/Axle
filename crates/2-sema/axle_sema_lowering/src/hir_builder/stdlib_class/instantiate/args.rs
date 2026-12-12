//! Validation of a generic application's type arguments.
//!
//! Entry: the template an application names, with its written arguments or the
//! same arguments already resolved (what a rebinding hands over). Exit: the
//! validated arguments with the FFI dimension of each, or the type the
//! application answers with when no instance is minted.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty;
use axle_hir_core::ty::HirType;

use axle_ast::types::AxleType;

use super::mint::TemplateShape;
use super::{bounds, SemanticError};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;

/// The template an application names, and where it is written.
pub(super) struct Site<'a> {
    pub(super) name: &'a str,
    pub(super) template_id: TypeId,
    pub(super) shape: &'a TemplateShape,
    pub(super) span: Span,
}

/// What validating an application produced.
pub(super) enum Resolution {
    /// Validated arguments, with the FFI dimension each collapses to.
    Ready {
        resolved_args: Vec<HirType>,
        mono_dims: Vec<&'static str>,
    },
    /// No instance is minted: an argument failed to resolve or was refused, or
    /// the template stands for the application.
    Answered(HirType),
}

impl Resolution {
    /// Arguments that depend on a type parameter. An abstract instance's FFI
    /// shims are never linked, so an argument with no flat shape takes the class
    /// dimension.
    fn open(resolved_args: Vec<HirType>) -> Self {
        let mono_dims = resolved_args
            .iter()
            .map(|arg| mono_dimension_in(arg).unwrap_or(ty::MONO_DIM_I64))
            .collect();
        Self::Ready {
            resolved_args,
            mono_dims,
        }
    }
}

impl Site<'_> {
    /// Resolve the written arguments, then [`Self::check`] them.
    pub(super) fn resolve(&self, ctx: &mut LowerCtx, generic_args: &[AxleType]) -> Resolution {
        let resolved_args = generic_args
            .iter()
            .map(|arg| resolve_type(ctx, arg, self.span))
            .collect();
        self.check(ctx, resolved_args)
    }

    /// Validate arguments that are already resolved.
    pub(super) fn check(&self, ctx: &mut LowerCtx, resolved_args: Vec<HirType>) -> Resolution {
        if resolved_args
            .iter()
            .any(|arg| ctx.program.type_is_abstract(arg))
        {
            return self.defer(ctx, resolved_args);
        }
        // `resolve_type` already reported the argument that failed to resolve.
        if resolved_args
            .iter()
            .any(|arg| matches!(arg, HirType::Error))
        {
            return Resolution::Answered(HirType::Error);
        }
        let mono_dims = match self.flat_dimensions(&resolved_args) {
            Ok(dims) => dims,
            Err(index) => {
                ctx.errors.push(self.refusal(&resolved_args[index], index));
                return Resolution::Answered(HirType::Error);
            }
        };
        if !bounds::verify(ctx, self.template_id, &resolved_args, self.span) {
            return Resolution::Answered(HirType::Error);
        }
        Resolution::Ready {
            resolved_args,
            mono_dims,
        }
    }

    /// The FFI dimension of each argument, or the index of the first one that
    /// has no flat shape.
    fn flat_dimensions(&self, args: &[HirType]) -> Result<Vec<&'static str>, usize> {
        args.iter()
            .enumerate()
            .map(|(index, arg)| mono_dimension_in(arg).ok_or(index))
            .collect()
    }

    /// Why `arg`, the `index`th argument (numbered from 1 in diagnostics), has
    /// no flat shape: a `Future<T>` handle is named as such.
    fn refusal(&self, arg: &HirType, index: usize) -> SemanticError {
        let position = index + 1;
        if arg.is_future_handle() {
            SemanticError::generic_arg_future_handle(self.name, position, self.span)
        } else {
            SemanticError::generic_arg_no_flat_abi(self.name, position, self.span)
        }
    }

    /// An application over a type parameter, `Wrapper<T>` written in `Box<T>`.
    ///
    /// A struct is refused: its layout is the instantiation. The template
    /// answers when it [`stands for itself`](Self::stands_for_itself).
    /// Otherwise the application becomes an abstract instance, whose bounds are
    /// checked when each enclosing instantiation rebinds it to arguments.
    fn defer(&self, ctx: &mut LowerCtx, resolved_args: Vec<HirType>) -> Resolution {
        if matches!(self.shape, TemplateShape::Struct { .. }) {
            ctx.errors
                .push(SemanticError::generic_struct_forwarded_params(
                    self.name, self.span,
                ));
            return Resolution::Answered(HirType::Error);
        }
        if self.stands_for_itself(ctx) {
            return Resolution::Answered(super::wrap_class_or_handle(ctx, self.template_id));
        }
        Resolution::open(resolved_args)
    }

    /// No other class owns the application: it is written in the template
    /// itself, or outside a class body (a generic function, a trait). The
    /// library's own build mints abstract instances like any other, and the
    /// class that names one exports it (`HirClassExport::abstract_instances`).
    fn stands_for_itself(&self, ctx: &LowerCtx) -> bool {
        ctx.generics
            .owner_of_application(self.template_id)
            .is_none()
    }
}

/// The FFI dimension an argument collapses to: the width class its shim is
/// mangled for. `None` when it has no flat shape (an array, a tuple…).
///
/// A class, through any pointer wrapper, is `i64`: a 64-bit pointer routed
/// through the `i32` dimension would truncate every handle a container stores.
pub(super) fn mono_dimension_in(ty: &HirType) -> Option<&'static str> {
    if ty.peel_class_id().is_some() {
        return Some(ty::MONO_DIM_I64);
    }
    ty.mono_dimension()
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::HirType;

    use axle_hir::program::{HirProgram, HirTypeDef};

    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    /// How many classes minted from the generic class `template` carry exactly `args`.
    fn instances_at(program: &HirProgram, template: &str, args: &[HirType]) -> usize {
        let Some(template_id) = program.types.iter().find_map(|(id, def)| match def {
            HirTypeDef::Class {
                name, type_params, ..
            } if name == template && !type_params.is_empty() => Some(*id),
            _ => None,
        }) else {
            panic!("no generic class named `{template}` in the program");
        };
        program
            .types
            .iter()
            .filter(|(_, def)| {
                matches!(
                    def,
                    HirTypeDef::Class { template_id: Some(t), type_args, .. }
                        if *t == template_id && type_args.as_slice() == args
                )
            })
            .count()
    }

    const HOLDER_TWICE: &str = "class Holder<T> {\n    pub(file) v : T;\n    constructor(x : T) { self.v = x; }\n}\n\nfn main() : i32 {\n    let a : Holder<i32> = new Holder<i32>(1);\n    let b : Holder<i32> = new Holder<i32>(2);\n    return a.v + b.v;\n}\n";
    const HOLDER_TWICE_AND_WIDER: &str = "class Holder<T> {\n    pub(file) v : T;\n    constructor(x : T) { self.v = x; }\n}\n\nfn main() : i32 {\n    let a : Holder<i32> = new Holder<i32>(1);\n    let b : Holder<i32> = new Holder<i32>(2);\n    let c : Holder<i64> = new Holder<i64>(3);\n    return a.v + b.v;\n}\n";

    /// A generic struct cannot be instantiated with another generic's parameters: a
    /// struct's layout is the instantiation, so forwarding would read the wrong bytes.
    #[test]
    fn test_generic_struct_forwarding_a_class_parameter_is_refused_e0001() {
        let (_, errors) = analyze_code_recovering(
            "struct Slot<A, B> { k : A; v : B; }\n\nclass Box<A, B> {\n    e : Slot<A, B>[];\n    constructor() { self.e = new Slot<A, B>[4]; }\n}\n\nfn main() : i32 {\n    let b : Box<i64, f64> = new Box<i64, f64>();\n    return 0;\n}\n",
        );
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0001),
            "{errors:?}"
        );
    }

    /// The same argument written at two applications names one instance: the cache
    /// answers the second with the class the first minted.
    #[test]
    fn test_generic_application_at_the_same_argument_twice_mints_one_instance() {
        let (program, errors) = analyze_code_recovering(HOLDER_TWICE);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(instances_at(&program, "Holder", &[HirType::I32]), 1);
    }

    /// A different argument is a different instance, and it does not displace the
    /// one already minted for the first argument.
    #[test]
    fn test_generic_application_at_two_arguments_mints_two_instances() {
        let (program, errors) = analyze_code_recovering(HOLDER_TWICE_AND_WIDER);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(instances_at(&program, "Holder", &[HirType::I32]), 1);
        assert_eq!(instances_at(&program, "Holder", &[HirType::I64]), 1);
    }

    /// A container of handles is refused once, naming the handle, and the
    /// array that holds handles is what the hint offers.
    #[test]
    fn test_resolve_future_type_argument_is_refused_as_a_handle() {
        let (_hir, errors) = analyze_code_recovering(
            "use std::collections::ArrayList;\n\
             fn main() : i32 {\n\
                 let l : ArrayList<Future<i64>> = new ArrayList<Future<i64>>();\n\
                 return 0;\n\
             }\n",
        );
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("is a `Future<T>` handle")),
            "{errors:?}"
        );
        assert!(
            !errors
                .iter()
                .any(|e| e.message.contains("no flat ABI representation")),
            "{errors:?}"
        );
    }
}
