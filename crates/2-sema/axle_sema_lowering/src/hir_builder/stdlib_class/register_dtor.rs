//! Destructor binding for a stdlib class that declares its own `drop()`.
//!
//! Pipeline role: the class's destructor body is compiled into `stdlib.bc`, so
//! the user program binds it instead of synthesising one from the exported
//! fields — only the declaration knows what the body releases (a descriptor, a
//! buffer). Entry: a synthesised non-handle class whose export says
//! `has_destructor`. Exit: a bodiless `Destructor`-kind function linked to the
//! compiled symbol, which the destructor registry then picks up like any other.

use axle_common::abi::symbol_dispatch::mangle_method;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::naming::{dtor_of, DTOR_NAME};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::HirBlock;

use super::ctor_shape::ctor_self_abi;
use super::free_function::with_saved_fn_counters;
use crate::hir_builder::ctx::LowerCtx;

/// The class a destructor is bound for, and the module that compiled it.
#[derive(Clone, Copy)]
pub(super) struct DtorSite<'a> {
    pub(super) class_id: TypeId,
    pub(super) class_name: &'a str,
    pub(super) module_path: &'a str,
    pub(super) span: Span,
}

/// Bind the `Class::__dtor` compiled into `stdlib.bc` as the class's
/// destructor.
///
/// The function has no Axle-side body: `kind = Destructor` makes the registry
/// report it for the class, and `is_native` makes codegen emit an extern
/// declaration under `link_symbol`, which is the mangled symbol the body is
/// compiled under. The receiver is the object pointer, as for every other
/// destructor.
pub(super) fn register_external_dtor(ctx: &mut LowerCtx, site: &DtorSite<'_>) -> FunctionId {
    let DtorSite {
        class_id,
        class_name,
        module_path,
        span,
    } = *site;
    let ffi_symbol = mangle_method(module_path, class_name, DTOR_NAME);
    with_saved_fn_counters(ctx, |ctx| {
        let function = HirFunction {
            id: FunctionId::new(0),
            name: dtor_of(class_name),
            kind: HirFunctionKind::Destructor {
                class: class_id,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter::self_ptr(class_id, span)],
            return_type: HirType::Unit,
            body: HirBlock::empty(span),
            is_native: true,
            span,
            self_abi: ctor_self_abi(ctx, class_id),
            link_symbol: Some(ffi_symbol),
            ..Default::default()
        };
        let function_id = ctx.program.push_function(function);
        ctx.naming
            .ids
            .insert_function(dtor_of(class_name), function_id);
        function_id
    })
}
