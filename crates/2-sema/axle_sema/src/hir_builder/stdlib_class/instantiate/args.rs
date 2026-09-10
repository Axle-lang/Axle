//! Resolving and validating a generic application's type arguments.
//!
//! Everything between "the template was found" and "mint the instance": each
//! argument resolved, a forwarded application answered, an unresolvable argument
//! bailed on without stacking a second diagnostic on the same span, and the flat
//! ABI shape each argument must have for the FFI mangling to name it.
//!
//! Extracted so `mod.rs`'s `try_instantiate_inner` reads as the sequence it is.

use axle_diagnostics::Span;
use axle_hir::{HirType, TypeId};

use super::bounds;
use super::mint::TemplateShape;
use super::subst::contains_type_param;
use super::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;

/// What the caller hands over — one named group rather than five positionals,
/// two of which are `&str`/`TypeId` shaped alike (CONV-014).
pub(super) struct Request<'a> {
    pub(super) name: &'a str,
    pub(super) template_id: TypeId,
    pub(super) shape: &'a TemplateShape,
    pub(super) generic_args: &'a [axle_ast::AxleType],
    pub(super) span: Span,
}

/// Either the validated arguments, or a `HirType` the caller must return as-is.
pub(super) enum Resolution {
    Ready {
        resolved_args: Vec<HirType>,
        mono_dims: Vec<&'static str>,
    },
    /// The application is already answered — a forwarded generic, an argument
    /// that failed to resolve, or a rejected one.
    Answered(HirType),
}

pub(super) fn resolve(ctx: &mut LowerCtx, req: Request<'_>) -> Resolution {
    let Request {
        name,
        template_id,
        shape,
        generic_args,
        span,
    } = req;
    let resolved_args: Vec<HirType> = generic_args
        .iter()
        .map(|g| resolve_type(ctx, g, span))
        .collect();

    // Forwarded generic (`class ArrayList<T> implements List<T>`):
    // don't materialise — the real instantiation happens at user
    // sites with concrete args. The template itself is never allocated
    // through this value (it only names a trait type *inside* the
    // template body), but route it through `wrap_class_or_handle` so its
    // representation matches every other success path: a class template
    // surfaces as `HeapOwned<User>`, a handle template stays bare.
    if resolved_args.iter().any(contains_type_param) {
        // A **struct** cannot forward here. A class template surfaces as a
        // pointer, so deferring costs nothing: the real instantiation happens at
        // the use site and the pointer's width is the same either way. A struct
        // is a *value*, and its layout is the instantiation — falling back to the
        // template keeps the template's own field lowering, which silently reads
        // and writes the wrong bytes as soon as the instance's types differ from
        // it (`Box<i64, f64>` returned a wrong `f64` and still exited 0). Reject
        // it rather than emit that.
        if matches!(shape, TemplateShape::Struct { .. }) {
            ctx.errors
                .push(SemanticError::generic_struct_forwarded_params(name, span));
            return Resolution::Answered(HirType::Error);
        }
        return Resolution::Answered(super::wrap_class_or_handle(ctx, template_id));
    }

    // An arg that failed to resolve (`ArrayList<Unknown>`) already
    // pushed its E0014 in `resolve_type`. Bail before the mono-dim scan
    // so we don't stack a second, redundant `generic_arg_no_flat_abi`
    // diagnostic on the same span for the one underlying cause.
    if resolved_args.iter().any(|a| matches!(a, HirType::Error)) {
        return Resolution::Answered(HirType::Error);
    }

    // Refuse args with no flat ABI shape (Array, Tuple, …).
    let mut mono_dims: Vec<&'static str> = Vec::with_capacity(resolved_args.len());
    for (idx, arg) in resolved_args.iter().enumerate() {
        match mono_dimension_in(arg) {
            Some(dim) => mono_dims.push(dim),
            None => {
                ctx.errors
                    .push(SemanticError::generic_arg_no_flat_abi(name, idx + 1, span));
                return Resolution::Answered(HirType::Error);
            }
        }
    }

    // Verify each concrete argument satisfies its parameter's trait
    // bounds (`class Cache<K: Hashable, V>` rejects a non-Hashable `K`).
    if !bounds::verify(ctx, template_id, &resolved_args, span) {
        return Resolution::Answered(HirType::Error);
    }

    // Cache on the CONCRETE arguments (identity), not the FFI dimension,
    // so each concrete instance keeps its own exact `type_args` (closing
    // the frozen-return hole — see the module doc).

    Resolution::Ready {
        resolved_args,
        mono_dims,
    }
}

/// The FFI **mono dimension** an argument collapses to — the width class the
/// stdlib shim is mangled for. `None` when the argument has no flat ABI shape
/// (an `Array`, a `Tuple`, …), which is what rejects it.
///
/// Handle classes MUST collapse to `"i64"`, never `"i32"`: a 64-bit raw pointer
/// routed through the `_i32` mono dimension would silently truncate every
/// `ArrayList<File>` / `HashMap<…, Socket>` store at the call boundary.
pub(super) fn mono_dimension_in(ty: &HirType) -> Option<&'static str> {
    if ty.peel_class_id().is_some() {
        return Some(axle_hir::ty::MONO_DIM_I64);
    }
    ty.mono_dimension()
}
