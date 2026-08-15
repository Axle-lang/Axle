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

use super::lower_param::lower_param;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::stmt::block;
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::Parameter;
use axle_ast::statement::Block as AstBlock;
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirFunction, HirFunctionKind, HirParameter, HirType, TypeId};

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
    /// params (a trait `impl Self` body over a value receiver such as a
    /// primitive). `self` in the body resolves to a `Param` read of `ty`
    /// via `ctx.fn_ctx.current_value_self`. Mutually exclusive with
    /// `self_class` (an object receiver).
    value_self: Option<HirType>,
    user_params: &'a [Parameter],
    return_type: HirType,
    throws: Vec<HirType>,
    is_async: bool,
    is_native: bool,
    is_inline: bool,
    /// Class `TypeId` to pin into `ctx.fn_ctx.current_class` around the body
    /// walk. Set for methods, constructors, and destructors.
    pin_class: Option<TypeId>,
    /// What this function represents (Free / Method / Ctor / Dtor)
    /// — finalised in [`HirFunctionBuilder::build`] once the
    /// implicit `self_param` id is allocated.
    kind_template: KindTemplate,
    /// Explicit LLVM symbol override extracted from a `@link_name("...")`
    /// annotation. When `Some`, codegen and the stdlib build pipeline
    /// skip the standard `__axle_stdlib_*` mangling and emit the symbol
    /// verbatim, enabling direct libc / libm bindings without a Rust
    /// wrapper.
    link_name: Option<String>,
    /// Floating-point contraction mode from a `@fast` / `@strict`
    /// annotation. Defaults to `Contract` (fma fusion, nothing else);
    /// `@fast` opts the whole function into `reassoc`/`nnan`/… and
    /// `@strict` pins strict IEEE-754. Read by codegen's fast-math
    /// flag stampers.
    fp_mode: axle_hir::FpMode,
    /// Generic type-parameter names for a generic free function. Non-empty
    /// marks the abstract template (skipped by codegen, instantiated per call).
    type_params: Vec<String>,
}

struct SelfBinding {
    class_type_id: TypeId,
    pin_self_param: bool,
    /// Declared receiver ownership (`self` → `Borrowed`, `mut self` →
    /// `Mutable`, `own self` → `Owned`). Stamped on the injected receiver
    /// param so the receiver const-correctness check reads it.
    ownership: axle_common::OwnershipKind,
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
            user_params: &[],
            return_type: HirType::Unit,
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            is_inline: false,
            pin_class: None,
            kind_template: KindTemplate::Free,
            link_name: None,
            // The builder's own default; the real value is threaded in via
            // `.fp_mode()`. Spelled `Contract` (not `::default()`) so the
            // HirFunction-literal watchdog doesn't false-positive on this
            // builder-struct field, which shares the name.
            fp_mode: axle_hir::FpMode::Contract,
            type_params: Vec::new(),
        }
    }

    /// Record the generic type-parameter names of a generic free function,
    /// so the built `HirFunction` is recognised as a template.
    pub(in super::super) fn with_type_params(mut self, names: Vec<String>) -> Self {
        self.type_params = names;
        self
    }

    /// Stamp the LLVM symbol override from a `@link_name("...")`
    /// annotation. Codegen will emit the function as
    /// `declare <ret> @<symbol>(...)` instead of the standard
    /// stdlib-mangled form.
    pub(in super::super) fn with_link_name(mut self, link_name: Option<String>) -> Self {
        self.link_name = link_name;
        self
    }

    /// Stamp the FP contraction mode from a `@fast` / `@strict`
    /// annotation. Codegen reads it to attach LLVM fast-math flags.
    pub(in super::super) fn fp_mode(mut self, fp_mode: axle_hir::FpMode) -> Self {
        self.fp_mode = fp_mode;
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
        self.user_params = params;
        self
    }

    /// Inject a leading by-value `self : ty` parameter for a trait
    /// `impl Self` body whose receiver is a value type (a primitive).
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

    pub(in super::super) fn native_flag(mut self, is_native: bool) -> Self {
        self.is_native = is_native;
        self
    }

    /// `inline fn` — `inline_decision` escalates the hint to at least `Hint`.
    pub(in super::super) fn inline_flag(mut self, is_inline: bool) -> Self {
        self.is_inline = is_inline;
        self
    }

    /// Pin `ctx.fn_ctx.current_class` to the given class `TypeId` during
    /// the body walk so bare-name references to class fields resolve
    /// as implicit `self.field`.
    pub(in super::super) fn pin_class(mut self, class_type_id: TypeId) -> Self {
        self.pin_class = Some(class_type_id);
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
            is_native,
            is_inline,
            pin_class,
            kind_template,
            link_name,
            fp_mode,
            type_params,
        } = self;

        ctx.begin_function();

        // A value-self receiver (primitive `impl Self`) injects a leading
        // by-value `self` param and pins `current_value_self` so `self`
        // resolves to a `Param` read. Exclusive with `self_class`.
        let value_self_param = match (&self_class, value_self) {
            (None, Some(ty)) => {
                let id = ctx.alloc_param_id();
                ctx.fn_ctx.scope.declare(
                    naming::SELF_PARAM_NAME.to_string(),
                    Symbol {
                        kind: SymbolKind::Param(id),
                        ty: ty.clone(),
                        mutability: axle_ast::Mutability::Mutable,
                    },
                );
                let p = HirParameter {
                    id,
                    name: naming::SELF_PARAM_NAME.to_string(),
                    ty: ty.clone(),
                    ..Default::default()
                };
                Some((p, id, ty))
            }
            _ => None,
        };

        let (self_param, self_param_id) = match self_class {
            Some(binding) => {
                let id = ctx.alloc_param_id();
                // Override the pre-allocated `id` (the call counter is
                // owned by `ctx.fn_ctx`, not `ParamId::new(0)`); the
                // pointer shape the body emits comes from `self_ptr`.
                let p = HirParameter {
                    id,
                    // Carry the declared receiver ownership (`self` /
                    // `mut self` / `own self`) so the receiver
                    // const-correctness check reads it off the param.
                    ownership: binding.ownership,
                    ..HirParameter::self_ptr(binding.class_type_id, span)
                };
                ctx.fn_ctx.scope.declare(
                    naming::SELF_PARAM_NAME.to_string(),
                    Symbol {
                        kind: SymbolKind::Param(id),
                        ty: p.ty.clone(),
                        mutability: axle_ast::Mutability::Mutable,
                    },
                );
                let pinned = binding.pin_self_param.then_some(id);
                (Some(p), pinned)
            }
            None => (None, None),
        };

        let value_self_pin = value_self_param
            .as_ref()
            .map(|(_, id, ty)| (*id, ty.clone()));
        // The id of the *injected* receiver (object `self` or value `self`),
        // captured before the params vec is built. Using this instead of
        // `params.first()` is load-bearing: a Method/Ctor/Dtor template built
        // without a receiver but WITH user params would otherwise bind
        // `self_param` to the first user argument (a corrupt `self`/GEP).
        let injected_self_id = self_param
            .as_ref()
            .map(|p| p.id)
            .or_else(|| value_self_param.as_ref().map(|(p, _, _)| p.id));
        // The receiver's ABI shape, declared where the receiver is injected —
        // the only point that knows one was injected at all. Two of the callers
        // that reach here leave the kind `Free` (a trait default body grafted
        // onto an implementing class, a primitive `impl Self` method), so
        // `HirFunctionKind::self_param` alone would not say a receiver exists,
        // and `HirFunction::receiver_param` reads both.
        let self_abi = if self_param.is_some() {
            axle_hir::SelfAbiKind::Pointer
        } else if value_self_param.is_some() {
            axle_hir::SelfAbiKind::Value
        } else {
            axle_hir::SelfAbiKind::None
        };
        let mut params: Vec<HirParameter> = self_param
            .into_iter()
            .chain(value_self_param.map(|(p, _, _)| p))
            .collect();
        params.extend(user_params.iter().map(|p| lower_param(ctx, p)));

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
        let hir_body = block::convert(ctx, body);
        ctx.fn_ctx.current_return_type = prev_return;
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

        // Translate the template into a concrete `HirFunctionKind`
        // now that we know the `self_param`'s id (or that there's
        // none for free functions). The kind carries `current_class`
        // so codegen reads it instead of name-parsing.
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
            // A Method/Ctor/Dtor template with no injected receiver means
            // the caller forgot `with_self`/`with_value_self`. Every
            // `convert_*` entry injects the receiver, so this is
            // unreachable — pin it in debug and fall back to Free in release
            // so the HIR stays consistent rather than binding `self` to a
            // stray user param.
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
        let visibility = axle_hir::Visibility::of_member_name(&name);

        HirFunction {
            id: FunctionId::new(0),
            name,
            kind,
            crate_id: ctx.current_crate,
            params,
            return_type,
            body: hir_body,
            throws,
            is_async,
            is_native,
            is_inline,
            visibility,
            locals,
            // Carry the lowering counter forward: it knows the `for-of`
            // induction ids, which never enter `locals`.
            next_local_id: ctx.fn_ctx.next_local_id.high_water(),
            span,
            self_abi,
            link_name,
            fp_mode,
            type_params,
            ..Default::default()
        }
    }
}

/// Resolve a `throws` clause list to `HirType`s.
pub(in super::super) fn resolve_throws(
    ctx: &mut LowerCtx,
    throws: &[axle_ast::types::AxleType],
    span: Span,
) -> Vec<HirType> {
    throws.iter().map(|t| resolve_type(ctx, t, span)).collect()
}
