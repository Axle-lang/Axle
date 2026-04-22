//! Builder that collapses the four `convert_*` entry points in
//! `function.rs` (top-level fn, method, constructor, destructor)
//! onto one shared implementation. Audit v5 Phase G / §15.1.
//!
//! The common shape:
//!   1. `ctx.begin_function()` — scope reset, id counters reset.
//!   2. Optionally inject a leading `self` parameter bound to
//!      `ctx.current_self_param`.
//!   3. Lower user parameters (via `function::lower_param`) and
//!      register them in scope.
//!   4. Resolve return type + `throws` list.
//!   5. Optionally pin `ctx.current_class` / `ctx.current_self_param`
//!      around the body walk so implicit-self field access resolves.
//!   6. Lower the body, drain `ctx.current_locals`, emit the
//!      `HirFunction` with the computed `name`.
//!
//! Each `convert_*` now boils down to constructing the builder with
//! the appropriate shape and calling `.build(body)`.

use super::ctx::SemaCtx;
use super::function::lower_param;
use super::scope::{Symbol, SymbolKind};
use super::stmt::block;
use super::types::resolve_type;
use axle_ast::declaration::Parameter;
use axle_ast::statement::Block as AstBlock;
use axle_ast::OwnershipKind;
use axle_common::Span;
use axle_hir::{naming, FunctionId, HirFunction, HirParameter, HirType, TypeId};

/// Builder for [`HirFunction`]. Construct one, chain setters for the
/// bits that apply (self param, params, return type, class pinning),
/// then call [`HirFunctionBuilder::build`] with the body.
pub(super) struct HirFunctionBuilder<'a> {
    ctx: &'a mut SemaCtx,
    name: String,
    span: Span,
    /// If set, a leading `self : HeapOwned<User(class)>` is injected
    /// before user params. Stored `(class_id, pin_self_param)`: when
    /// `pin_self_param=true`, `ctx.current_self_param` is updated
    /// around the body walk so bare-name field access resolves.
    self_class: Option<SelfBinding>,
    user_params: &'a [Parameter],
    return_type: HirType,
    throws: Vec<HirType>,
    is_async: bool,
    is_native: bool,
    /// Class `TypeId` to pin into `ctx.current_class` around the body
    /// walk. Set for methods, constructors, and destructors.
    pin_class: Option<TypeId>,
}

struct SelfBinding {
    class_type_id: TypeId,
    pin_self_param: bool,
}

impl<'a> HirFunctionBuilder<'a> {
    pub(super) fn new(ctx: &'a mut SemaCtx, name: impl Into<String>, span: Span) -> Self {
        Self {
            ctx,
            name: name.into(),
            span,
            self_class: None,
            user_params: &[],
            return_type: HirType::Unit,
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            pin_class: None,
        }
    }

    /// Inject a leading `self : HeapOwned<User(class)>` parameter.
    /// `pin_self_param` controls whether `ctx.current_self_param` is
    /// updated for the body walk — methods need it, destructors (no
    /// user body references to `self`) can skip it.
    pub(super) fn with_self(
        mut self,
        class_type_id: TypeId,
        pin_self_param: bool,
    ) -> Self {
        self.self_class = Some(SelfBinding {
            class_type_id,
            pin_self_param,
        });
        self
    }

    pub(super) fn with_params(mut self, params: &'a [Parameter]) -> Self {
        self.user_params = params;
        self
    }

    pub(super) fn with_return_type(mut self, ty: HirType) -> Self {
        self.return_type = ty;
        self
    }

    pub(super) fn with_throws(mut self, throws: Vec<HirType>) -> Self {
        self.throws = throws;
        self
    }

    pub(super) fn async_flag(mut self, is_async: bool) -> Self {
        self.is_async = is_async;
        self
    }

    pub(super) fn native_flag(mut self, is_native: bool) -> Self {
        self.is_native = is_native;
        self
    }

    /// Pin `ctx.current_class` to the given class `TypeId` during
    /// the body walk so bare-name references to class fields resolve
    /// as implicit `this.field` (audit §5.1).
    pub(super) fn pin_class(mut self, class_type_id: TypeId) -> Self {
        self.pin_class = Some(class_type_id);
        self
    }

    /// Emit the [`HirFunction`]. The caller is expected to install
    /// it on `ctx.program` via `push_function` to get a real id; the
    /// builder assigns a placeholder `FunctionId::new(0)`.
    pub(super) fn build(self, body: &AstBlock) -> HirFunction {
        let Self {
            ctx,
            name,
            span,
            self_class,
            user_params,
            return_type,
            throws,
            is_async,
            is_native,
            pin_class,
        } = self;

        ctx.begin_function();

        let (self_param, self_param_id) = match self_class {
            Some(binding) => {
                let id = ctx.alloc_param_id();
                let ty = HirType::HeapOwned(Box::new(HirType::User(binding.class_type_id)));
                ctx.scope.declare(
                    naming::SELF_PARAM_NAME.to_string(),
                    Symbol {
                        kind: SymbolKind::Param(id),
                        ty: ty.clone(),
                        mutability: axle_ast::Mutability::Mutable,
                    },
                );
                let pinned = binding.pin_self_param.then_some(id);
                let p = HirParameter {
                    id,
                    name: naming::SELF_PARAM_NAME.to_string(),
                    ty,
                    ownership: OwnershipKind::Borrowed,
                    span,
                };
                (Some(p), pinned)
            }
            None => (None, None),
        };

        let mut params: Vec<HirParameter> = self_param.into_iter().collect();
        params.extend(user_params.iter().map(|p| lower_param(ctx, p)));

        let prev_class = pin_class.map(|c| ctx.current_class.replace(c));
        let prev_self = self_param_id.map(|id| ctx.current_self_param.replace(id));
        let hir_body = block::convert(ctx, body);
        if let Some(p) = prev_class {
            ctx.current_class = p;
        }
        if let Some(p) = prev_self {
            ctx.current_self_param = p;
        }
        let locals = ctx.take_current_locals();

        HirFunction {
            id: FunctionId::new(0),
            name,
            params,
            return_type,
            body: hir_body,
            throws,
            is_async,
            is_native,
            locals,
            span,
        }
    }
}

/// Resolve a `throws` clause list to `HirType`s.
pub(super) fn resolve_throws(
    ctx: &mut SemaCtx,
    throws: &[axle_ast::types::AxleType],
    span: Span,
) -> Vec<HirType> {
    throws.iter().map(|t| resolve_type(ctx, t, span)).collect()
}
