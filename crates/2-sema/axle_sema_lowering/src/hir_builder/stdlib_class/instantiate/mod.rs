//! Generic-class instantiation: `ArrayList<i32>` → fresh
//! substituted `HirTypeDef::Class`, cached on
//! the instance cache (`LowerCtx::cached_instance`) keyed by `(template_id, concrete-arg
//! identity)` — **full monomorphisation**: `ArrayList<File>` and
//! `ArrayList<Socket>` are two distinct instances, each with its own
//! exact `type_args`.
//!
//! - Fields: cloned with `TypeParam(i) → type_args[i]`.
//! - Methods: cloned per-instantiation with FFI symbols mangled
//!   through `mangle_generic_method` and signatures substituted.
//! - Method tables: rebuilt from the cloned methods so dispatch
//!   never falls back to the template (which still carries
//!   TypeParam in its signatures).
//! - Inheritance hooks: `stdlib_handle_classes` /
//!   `class_type_ids` inherited from the template.
//!
//! `try_instantiate` returns `Some(HirType::Error)` on type
//! errors (arity mismatch, non-generic class with args, arg with
//! no flat ABI representation) and `None` when the name isn't a
//! generic class (caller falls back to the standard resolver).
//!
//! ## Instances are per concrete type; the FFI dimension is per shim
//!
//! Cache identity keys on the concrete arguments ([`InstantiationKey`]),
//! so `ArrayList<File>` ≠ `ArrayList<Socket>` and each keeps its real
//! `type_args` (the frozen-return hole closes). FFI mangling still
//! collapses each arg to its mono dimension ([`mono_dimension_in`]) — both
//! link the same `_i64` shim, since `File`/`Socket` are one 64-bit handle.
//!
//! ## A generic class applied to its own type parameter
//!
//! `Wrapper<T>` written inside `Box<T>` cannot be instantiated: `T` has no
//! argument yet. It is minted as an **abstract instance** — the same class, over
//! the enclosing class's parameters — so the body that names it type-checks
//! against `Wrapper`'s real members, and recorded as a use of `Box`. Each
//! instantiation of `Box` then [`rebinding`] those uses onto the concrete
//! instances its own arguments determine (`Box<i32>` → `Wrapper<i32>`).
//!
//! Split into per-concern submodules:
//! * [`args`]         — resolving and validating the arguments.
//! * [`build`]        — minting one instance from a template.
//! * [`rebinding`]    — abstract instance → concrete instance.
//! * [`subst`]        — `substitute`, `remap_user_id`,
//!                      `contains_type_param`.
//! * [`method_clone`] — `clone_method_for_instance` +
//!                      `parse_stdlib_method_symbol`.

mod args;
mod body_subst;
mod bounds;
mod build;
mod element_ownership;
mod element_reclaim;
mod free_fn;
mod fuse_entries;
mod match_type_fold;
mod method_clone;
mod mint;
mod queries;
mod rebinding;
mod respecialise;
mod slot_ownership;
mod subst;
mod table_rebuild;
mod when_materialise;

pub(crate) use bounds::settle_awaited_elements;
pub(in crate::hir_builder) use free_fn::monomorphise_call as monomorphise_free_fn_call;
pub use mint::TemplateKind;
pub(crate) use queries::method_substitution;
pub(crate) use queries::type_name;
use queries::wrap_class_or_handle;
pub(crate) use subst::{
    contains_type_param, map_user_ids, rebind_kind_class, remap_signature_ids, substitute,
};

use axle_common::limits::MAX_INSTANTIATE_DEPTH;
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_ast::types::AxleType;

use super::synthesize;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use build::{Build, Candidate, Template};

/// Reduce the `HirType` returned by [`try_instantiate`] to the bare
/// instantiation `TypeId`, so an allocation site can build its own
/// outer wrapper (`HeapOwned` / `HeapShared` / `ArenaRef`) over the
/// class id.
///
/// `try_instantiate` wraps user-class instantiations in `HeapOwned`
/// (matching the reference shape a non-generic `let x : Bag` gets);
/// the bare `User(id)` form is also produced for handle classes.
/// Centralising the unpack here keeps the allocation site from
/// re-implementing the same `HirType → TypeId` reduction — the only
/// place that must change if the wrap shape changes (for example a
/// `share new Box<T>()` returning `HeapShared`).
pub(in crate::hir_builder) fn instantiated_type_id(t: &HirType) -> Option<TypeId> {
    match t {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) => match inner.as_ref() {
            HirType::User(id) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Try to instantiate a generic class. Returns:
///
/// - `Some(HirType::User(instantiation_id))` on success — the
///   substituted instantiation is registered (or retrieved from
///   cache).
/// - `Some(HirType::Error)` on instantiation error (already
///   reported through `ctx.errors`).
/// - `None` when the name does NOT refer to a known generic class
///   — caller should fall back to the standard resolver.
pub(in crate::hir_builder) fn try_instantiate(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    span: Span,
) -> Option<HirType> {
    // RAII bump of `GenericsCtx::depth`: the decrement runs on every exit path —
    // early return, `?`, panic — so a leak can never persist. The counter lives on
    // `LowerCtx`, so a missed decrement would hit the cap early and reject later
    // legitimate instantiations with a spurious "generic too deep".
    let mut depth = DepthGuard::enter(ctx);
    if depth.exceeds_bound(name, span) {
        return Some(HirType::Error);
    }
    try_instantiate_inner(depth.ctx, name, generic_args, span)
}

/// A template applied to arguments already resolved to types — what a
/// rebinding or a carried class's abstract instance asks for, where no source
/// spelling is left to resolve.
pub(super) struct Resolved {
    pub(super) template_id: TypeId,
    /// The template's declared name, for the diagnostics.
    pub(super) template_name: String,
    pub(super) args: Vec<HirType>,
    pub(super) span: Span,
}

impl Resolved {
    /// Instantiate the application.
    ///
    /// Answers `HirType::Error` with the diagnostic filed when the
    /// instantiation fails, like [`try_instantiate`]; the template was seen
    /// instantiable by whoever asks, so a not-a-template answer is table drift
    /// and is reported as one.
    pub(super) fn instantiate(self, ctx: &mut LowerCtx) -> HirType {
        let Self {
            template_id,
            template_name: name,
            args: resolved_args,
            span,
        } = self;
        let mut depth = DepthGuard::enter(ctx);
        if depth.exceeds_bound(&name, span) {
            return HirType::Error;
        }
        let template = depth
            .ctx
            .program
            .types
            .get(template_id.0 as usize)
            .map(|(_, def)| def.clone())
            .map(Template::classify);
        let Some(Candidate::Generic(template)) = template else {
            depth
                .ctx
                .errors
                .push(SemanticError::instantiation_shape_invalid(&name, span));
            return HirType::Error;
        };
        let site = args::Site {
            name: &name,
            template_id,
            shape: &template.shape,
            span,
        };
        match site.check(depth.ctx, resolved_args) {
            args::Resolution::Ready {
                resolved_args,
                mono_dims,
            } => Build {
                name: &name,
                template_id,
                template,
                resolved_args,
                mono_dims,
                span,
            }
            .instance(depth.ctx),
            args::Resolution::Answered(answer) => answer,
        }
    }
}

/// RAII guard that bumps `GenericsCtx::depth` on construction
/// and decrements it on `Drop`, so the recursion-depth counter stays
/// balanced on every exit path of [`try_instantiate`] instead of relying
/// on a hand-matched decrement before each `return`.
struct DepthGuard<'a> {
    ctx: &'a mut LowerCtx,
}

impl<'a> DepthGuard<'a> {
    fn enter(ctx: &'a mut LowerCtx) -> Self {
        ctx.generics.depth += 1;
        Self { ctx }
    }

    /// `true` — with the diagnostic filed — when the nesting bound is exceeded.
    fn exceeds_bound(&mut self, name: &str, span: Span) -> bool {
        if self.ctx.generics.depth <= MAX_INSTANTIATE_DEPTH {
            return false;
        }
        self.ctx
            .errors
            .push(SemanticError::generic_instantiation_too_deep(
                name,
                MAX_INSTANTIATE_DEPTH,
                span,
            ));
        true
    }
}

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.ctx.generics.depth -= 1;
    }
}

fn try_instantiate_inner(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    span: Span,
) -> Option<HirType> {
    // Lazy-synthesise stdlib classes on first reference. Non-prelude
    // library classes require an explicit `use`; synthesise anyway so
    // downstream errors don't cascade past the actionable diagnostic.
    let template_id = ctx.naming.ids.lookup_type(name).or_else(|| {
        if let Some((module_path, _)) = ctx.stdlib_meta.find_class_any_module(name) {
            if !ctx.stdlib_meta.is_prelude_auto_visible(name) && !ctx.opts.is_stdlib_module {
                let module_path = module_path.to_owned();
                ctx.errors.push(SemanticError::stdlib_type_needs_use(
                    name,
                    &module_path,
                    span,
                ));
            }
            synthesize(ctx, name, span)
        } else {
            None
        }
    })?;
    // One snapshot of the template's class def covers every fetch
    // below. Bounds-checked: `naming.ids` may have a pre-pass entry
    // whose `program.types` slot isn't filled yet — bail rather
    // than panic.
    let template_def = ctx
        .program
        .types
        .get(template_id.0 as usize)
        .map(|(_, def)| def.clone())?;
    let template = match Template::classify(template_def) {
        Candidate::Generic(template) => template,
        Candidate::NonGeneric => {
            ctx.errors
                .push(SemanticError::non_generic_class_with_type_args(name, span));
            return Some(HirType::Error);
        }
        // Neither a class nor a struct — let the standard resolver handle
        // it (e.g. `Future<T>` is a builtin wrapper).
        Candidate::NotATemplate => return None,
    };

    if generic_args.len() != template.arity {
        ctx.errors.push(SemanticError::generic_arity_mismatch(
            name,
            template.arity,
            generic_args.len(),
            span,
        ));
        return Some(HirType::Error);
    }

    let site = args::Site {
        name,
        template_id,
        shape: &template.shape,
        span,
    };
    let (resolved_args, mono_dims) = match site.resolve(ctx, generic_args) {
        args::Resolution::Ready {
            resolved_args,
            mono_dims,
        } => (resolved_args, mono_dims),
        args::Resolution::Answered(ty) => return Some(ty),
    };

    Some(
        Build {
            name,
            template_id,
            template,
            resolved_args,
            mono_dims,
            span,
        }
        .instance(ctx),
    )
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
