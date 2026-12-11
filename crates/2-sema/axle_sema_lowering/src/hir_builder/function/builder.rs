//! `HirFunctionBuilder` — shared implementation behind the four
//! `convert_*` entry points (top-level fn, method, constructor,
//! destructor).
//!
//! The common shape:
//!   1. `ctx.begin_function()` — scope reset, id counters reset.
//!   2. Optionally inject a leading `self` parameter bound to
//!      `ctx.fn_ctx.current_self_param`.
//!   3. Lower user parameters (via `lower_param`) and register
//!      them in scope.
//!   4. Resolve return type + `throws` list.
//!   5. Optionally pin `ctx.fn_ctx.current_class` / `ctx.fn_ctx.current_self_param`
//!      around the body walk so implicit-self field access resolves.
//!   6. Lower the body, drain `ctx.fn_ctx.current_locals`, emit the
//!      `HirFunction` with the computed `name`.
//!
//! Each `convert_*` boils down to constructing the builder with
//! the appropriate shape and calling `.build(body)`.

use std::mem;

use axle_ast::declaration::ExternLink;
use axle_ast::declaration::Parameter;
use axle_ast::statement::Block as AstBlock;
use axle_diagnostics::Span;
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{Heat, HirFunctionKind, InlineRequest};

use super::declared::Declared;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::window_store;
use crate::hir_builder::function::receiver::{self, SelfBinding, UserParams};
use crate::hir_builder::rebound::rebound_names;
use crate::hir_builder::stmt::block;

/// Provisional kind tag carried by the builder while the implicit
/// `self_param` id is still being allocated. `build()` resolves the
/// template into a concrete [`HirFunctionKind`] once `self_param` is
/// known.
///
/// `Destructor(class)` mirrors `Constructor(class)` so the implicit
/// `self` parameter is tracked the same way for both. Without that
/// dedicated variant, `convert_destructor` would lower to
/// `HirFunctionKind::Free` and the body would lose its `self.field`
/// resolution — and codegen would miss the destructor
/// classification it needs to wire the dtor table.
#[derive(Debug, Clone, Copy)]
pub(in super::super) enum KindTemplate {
    Free,
    Method(TypeId),
    /// `static fn …` declared inside `class C { … }`. No implicit
    /// `self` parameter — the call-site dispatch in
    /// [`crate::hir_builder::expr::dispatch::calls::method::method_call`]
    /// skips the synthesised receiver, and the FFI signature
    /// matches a plain free function with the class only in the
    /// LLVM symbol mangling.
    StaticMethod(TypeId),
    Constructor(TypeId),
    Destructor(TypeId),
}

/// Builder for [`HirFunction`]. Construct one, chain setters for the
/// bits that apply (self param, params, return type, class pinning),
/// then call [`HirFunctionBuilder::build`] with the body.
pub(in super::super) struct HirFunctionBuilder<'a> {
    ctx: &'a mut LowerCtx,
    name: String,
    span: Span,
    /// If set, a leading `self : HeapOwned<User(class)>` is injected
    /// before user params. Stored `(class_id, pin_self_param)`: when
    /// `pin_self_param=true`, `ctx.fn_ctx.current_self_param` is updated
    /// around the body walk so bare-name field access resolves.
    self_class: Option<SelfBinding>,
    /// If set, a leading by-value `self : <ty>` is injected before user
    /// params (an impl-block body over a value receiver such as a
    /// primitive). `self` in the body resolves to a `Param` read of `ty`
    /// via `ctx.fn_ctx.current_value_self`. Mutually exclusive with
    /// `self_class` (an object receiver).
    value_self: Option<HirType>,
    user_params: UserParams<'a>,
    return_type: HirType,
    throws: Vec<HirType>,
    is_async: bool,
    /// Which side of the FFI boundary the declaration sits on, if any: an
    /// import has no body here, an export is defined here and callable from
    /// outside.
    extern_link: Option<ExternLink>,
    /// Class `TypeId` to pin into `ctx.fn_ctx.current_class` around the body
    /// walk. Set for methods, constructors, and destructors.
    pin_class: Option<TypeId>,
    /// What this function represents (Free / Method / Ctor / Dtor)
    /// — finalised in [`HirFunctionBuilder::build`] once the
    /// implicit `self_param` id is allocated.
    kind_template: KindTemplate,
    /// What the declaration's annotations decided — see [`Declared`].
    declared: Declared,
    /// Generic type-parameter names for a generic free function. Non-empty
    /// marks the abstract template (skipped by codegen, instantiated per call).
    type_params: Vec<String>,
    /// The trait whose default body this is, pinned into
    /// `ctx.fn_ctx.serving_trait` around the body walk.
    serving_trait: Option<TypeId>,
}

impl<'a> HirFunctionBuilder<'a> {
    pub(in super::super) fn new(
        ctx: &'a mut LowerCtx,
        name: impl Into<String>,
        span: Span,
    ) -> Self {
        Self {
            ctx,
            name: name.into(),
            span,
            self_class: None,
            value_self: None,
            user_params: UserParams::Declared(&[]),
            return_type: HirType::Unit,
            throws: Vec::new(),
            is_async: false,
            extern_link: None,
            pin_class: None,
            serving_trait: None,
            kind_template: KindTemplate::Free,
            declared: Declared::default(),
            type_params: Vec::new(),
        }
    }

    /// Record the generic type-parameter names of a generic free function,
    /// so the built `HirFunction` is recognised as a template.
    pub(in super::super) fn with_type_params(mut self, names: Vec<String>) -> Self {
        self.type_params = names;
        self
    }

    /// Stamp what the declaration's annotations decided. See [`Declared`].
    pub(in super::super) fn declared(mut self, declared: Declared) -> Self {
        self.declared = declared;
        self
    }

    /// Tag the function with its role (Method / Constructor /
    /// Destructor) before `build()`. Free functions need no call —
    /// it's the default.
    pub(in super::super) fn with_kind(mut self, template: KindTemplate) -> Self {
        self.kind_template = template;
        self
    }

    /// Inject a leading `self : HeapOwned<User(class)>` parameter.
    /// `pin_self_param` controls whether `ctx.fn_ctx.current_self_param` is
    /// updated for the body walk — methods need it, destructors (no
    /// user body references to `self`) can skip it.
    pub(in super::super) fn with_self(
        mut self,
        class_type_id: TypeId,
        pin_self_param: bool,
        ownership: axle_common::OwnershipKind,
    ) -> Self {
        self.self_class = Some(SelfBinding {
            class_type_id,
            pin_self_param,
            ownership,
        });
        self
    }

    pub(in super::super) fn with_params(mut self, params: &'a [Parameter]) -> Self {
        self.user_params = UserParams::Declared(params);
        self
    }

    /// Take the user parameters already resolved, for a body lowered away from
    /// the namespace its signature was written in.
    pub(in super::super) fn with_resolved_params(mut self, params: &'a [HirParameter]) -> Self {
        self.user_params = UserParams::Resolved(params);
        self
    }

    /// Inject a leading by-value `self : ty` parameter for an impl-block
    /// body whose receiver is a value type (a primitive).
    /// `build()` pins `ctx.fn_ctx.current_value_self` so `self` in the body
    /// resolves to a `Param` read of `ty`.
    pub(in super::super) fn with_value_self(mut self, ty: HirType) -> Self {
        self.value_self = Some(ty);
        self
    }

    pub(in super::super) fn with_return_type(mut self, ty: HirType) -> Self {
        self.return_type = ty;
        self
    }

    pub(in super::super) fn with_throws(mut self, throws: Vec<HirType>) -> Self {
        self.throws = throws;
        self
    }

    pub(in super::super) fn async_flag(mut self, is_async: bool) -> Self {
        self.is_async = is_async;
        self
    }

    /// Record the declaration's FFI direction. One marker decides both
    /// `is_native` (import) and `c_export` (export), so the two can never
    /// both be set.
    pub(in super::super) fn with_extern_link(mut self, link: Option<ExternLink>) -> Self {
        self.extern_link = link;
        self
    }

    /// Pin `ctx.fn_ctx.current_class` to the given class `TypeId` during
    /// the body walk so bare-name references to class fields resolve
    /// as implicit `self.field`.
    pub(in super::super) fn pin_class(mut self, class_type_id: TypeId) -> Self {
        self.pin_class = Some(class_type_id);
        self
    }

    /// Mark the body as a default of `trait_id`, so a bare call it makes
    /// to a method the implementer answers once per trait reaches
    /// `trait_id`'s member.
    pub(in super::super) fn serving_trait(mut self, trait_id: Option<TypeId>) -> Self {
        self.serving_trait = trait_id;
        self
    }

    /// Emit the [`HirFunction`]. The caller is expected to install
    /// it on `ctx.program` via `push_function` to get a real id; the
    /// builder assigns a placeholder `FunctionId::new(0)`.
    pub(in super::super) fn build(self, body: &AstBlock) -> HirFunction {
        let Self {
            ctx,
            name,
            span,
            self_class,
            value_self,
            user_params,
            return_type,
            throws,
            is_async,
            extern_link,
            pin_class,
            kind_template,
            declared,
            type_params,
            serving_trait,
        } = self;

        if declared.inline_request == InlineRequest::Always && declared.heat == Heat::Cold {
            ctx.err(SemanticError::always_inline_declared_cold(span));
        }

        ctx.begin_function();

        let receiver::InjectedReceiver {
            params,
            self_param_id,
            value_self_pin,
            injected_self_id,
            self_abi,
        } = receiver::inject(ctx, self_class, value_self, user_params, span);

        // Pin the ctor class so `lvalue::convert` permits `readonly`
        // field writes on `self` inside the constructor body.
        let ctor_class = match kind_template {
            KindTemplate::Constructor(c) => Some(c),
            _ => None,
        };
        let prev_class = pin_class.map(|c| ctx.fn_ctx.current_class.replace(c));
        let prev_self = self_param_id.map(|id| ctx.fn_ctx.current_self_param.replace(id));
        let prev_ctor = ctor_class.map(|c| ctx.fn_ctx.current_ctor_class.replace(c));
        let prev_value_self = value_self_pin.map(|pin| ctx.fn_ctx.current_value_self.replace(pin));
        // Pin the declared return type so `return expr;` can box a primitive
        // flowing into a trait-typed return slot (primitive→trait coercion).
        let prev_return = ctx.fn_ctx.current_return_type.replace(return_type.clone());
        let prev_serving = mem::replace(&mut ctx.fn_ctx.serving_trait, serving_trait);
        // Which names this body re-binds, asked before the walk because the
        // reader — `promote_array_size` — decides a local's slot shape at its
        // declaration, and a slot is emitted, not revisable.
        let prev_rebound = mem::replace(&mut ctx.fn_ctx.rebound_names, rebound_names(body));
        // A `void` body yields nothing: its last statement is one more statement,
        // not a value the exit must keep alive. Parked as the result, a tail
        // store (`k.table = o.table;`) read as the body's value and kept `o`
        // and everything it owns.
        let hir_body = match return_type {
            HirType::Unit => block::convert_as_statement(ctx, body),
            _ => block::convert(ctx, body),
        };
        // The implicit `return` of the tail is a store into the result slot, held
        // to its window like an explicit one.
        let hir_body = window_store::check_tail_into_window(ctx, hir_body, &return_type);
        ctx.fn_ctx.rebound_names = prev_rebound;
        ctx.fn_ctx.current_return_type = prev_return;
        ctx.fn_ctx.serving_trait = prev_serving;
        if let Some(p) = prev_class {
            ctx.fn_ctx.current_class = p;
        }
        if let Some(p) = prev_self {
            ctx.fn_ctx.current_self_param = p;
        }
        if let Some(p) = prev_ctor {
            ctx.fn_ctx.current_ctor_class = p;
        }
        if let Some(p) = prev_value_self {
            ctx.fn_ctx.current_value_self = p;
        }
        let locals = ctx.take_current_locals();

        // The template becomes a concrete `HirFunctionKind` once the
        // `self_param` id is known, so codegen reads the class off the kind
        // instead of parsing a name.
        let kind = match (kind_template, injected_self_id) {
            (KindTemplate::Free, _) => HirFunctionKind::Free,
            (KindTemplate::StaticMethod(class), _) => HirFunctionKind::StaticMethod { class },
            (KindTemplate::Method(class), Some(self_param)) => {
                HirFunctionKind::Method { class, self_param }
            }
            (KindTemplate::Constructor(class), Some(self_param)) => {
                HirFunctionKind::Constructor { class, self_param }
            }
            (KindTemplate::Destructor(class), Some(self_param)) => {
                HirFunctionKind::Destructor { class, self_param }
            }
            // A Method/Ctor/Dtor template with no receiver means the caller
            // skipped `with_self`/`with_value_self`; every `convert_*` entry
            // injects one. Pinned in debug; release falls back to Free rather than
            // binding `self` to a stray user param.
            (
                KindTemplate::Method(_)
                | KindTemplate::Constructor(_)
                | KindTemplate::Destructor(_),
                None,
            ) => {
                debug_assert!(
                    false,
                    "Method/Constructor/Destructor template built without an \
                     injected self param (missing with_self/with_value_self)"
                );
                HirFunctionKind::Free
            }
        };

        // Materialise the `__`-convention privacy onto the HIR now, so the
        // relational positivity / grow-precondition discharges read a stamped
        // field rather than re-parsing the name (mirrors `HirField::visibility`).
        let visibility = Visibility::of_member_name(&name);

        HirFunction {
            id: FunctionId::new(0),
            name,
            kind,
            crate_id: ctx.crate_ctx.current_crate,
            params,
            return_type,
            body: hir_body,
            throws,
            is_async,
            is_native: extern_link.is_some_and(ExternLink::is_import),
            c_export: extern_link.is_some_and(ExternLink::is_export),
            visibility,
            locals,
            // Carry the lowering counter forward: it knows the `for-of`
            // induction ids, which never enter `locals`.
            next_local_id: ctx.fn_ctx.next_local_id.high_water(),
            span,
            self_abi,
            link_symbol: declared.binding.link_symbol,
            fp_mode: declared.fp_mode,
            upsert_role: declared.upsert_role,
            heat: declared.heat,
            inline_request: declared.inline_request,
            wait: declared.binding.wait,
            type_params,
            ..Default::default()
        }
    }
}
