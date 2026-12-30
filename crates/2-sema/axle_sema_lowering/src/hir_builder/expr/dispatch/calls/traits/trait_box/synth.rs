//! Box class / ctor / unbox-shim synthesis for value→trait coercion.
//!
//! Sibling of [`super`]: given a classified [`super::Boxable`], materialise
//! the one-field box class, its field-storing constructor, and one unbox shim
//! per trait contract method, then record the dispatch row in
//! [`axle_hir::program::HirProgram::trait_box_rows`]. The shim resolves the concrete
//! body (an impl-block arm, or the struct/enum's inherent method / grafted
//! default) and passes the receiver in the shape that body's own `self` slot
//! declares.

use axle_common::id_alloc::IdAllocator;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, ClassOrigin, HirFunctionKind, SelfAbiKind};

use axle_ast::declaration::OwnershipKind;
use axle_hir::expr::{
    HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr, HirLValue,
};
use axle_hir::program::{
    HirField, HirFunction, HirParameter, HirTraitMethod, HirTypeDef, TraitBoxRow,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::{type_name_of, BoxKind, Boxable};
use crate::hir_builder::ctx::LowerCtx;

/// Synthesise the full box machinery for `(trait, boxable)` and return the box
/// class id. Param/local counters are saved/restored so the synthesised
/// functions number their params from zero without disturbing the caller's
/// in-flight body.
pub(super) fn synth_box(ctx: &mut LowerCtx, trait_id: TypeId, boxable: &Boxable) -> TypeId {
    let span = type_span(ctx, trait_id);
    let trait_name = type_name_of(ctx, trait_id);
    let box_name = naming::trait_box_class(&trait_name, &boxable.tag);

    // Reserve the class id first so the ctor / shims can reference it.
    let box_id = ctx.program.push_type(HirTypeDef::Class {
        name: box_name,
        base: None,
        traits: Vec::new(),
        fields: vec![HirField {
            name: naming::TRAIT_BOX_FIELD.to_string(),
            ty: boxable.field_ty.clone(),
            span,
            visibility: Visibility::Public,
        }],
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span,
        // Not a class the front-end lowered from source: a coercion box this
        // pass mints so a primitive can satisfy `trait_id`. Stated here, where
        // the trait it stands for and the value it wraps are both in hand.
        facts: axle_hir::program::ClassFacts {
            origin: ClassOrigin::TraitBox {
                trait_id,
                value_ty: boxable.field_ty.clone(),
            },
            ..Default::default()
        },
    });

    let saved_local = ctx.fn_ctx.next_local_id.high_water();
    let saved_param = ctx.fn_ctx.next_param_id.high_water();

    synth_ctor(ctx, box_id, &boxable.field_ty, span);
    let shims = synth_shims(ctx, trait_id, box_id, boxable, span);

    ctx.fn_ctx.next_local_id = IdAllocator::new(saved_local);
    ctx.fn_ctx.next_param_id = IdAllocator::new(saved_param);

    ctx.program.trait_box_rows.push(TraitBoxRow {
        trait_id,
        value_ty: boxable.field_ty.clone(),
        box_class: box_id,
        shims,
    });
    box_id
}

/// Synthesise the box constructor `(self, value)` with body
/// `self.<field> = value`, registered as `Constructor { class: box_id }` so
/// `TypeIndices` finds it and the allocation's constructor call stores the field.
fn synth_ctor(
    ctx: &mut LowerCtx,
    box_id: TypeId,
    field_ty: &HirType,
    span: axle_diagnostics::Span,
) {
    ctx.fn_ctx.next_param_id = IdAllocator::new(0);
    let self_id = ctx.alloc_param_id();
    let value_id = ctx.alloc_param_id();
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(box_id)));
    let params = vec![
        HirParameter {
            id: self_id,
            ..HirParameter::self_ptr(box_id, span)
        },
        HirParameter::new(
            value_id,
            naming::TRAIT_BOX_FIELD.to_string(),
            field_ty.clone(),
            // A struct / enum value is *moved* into the box field so it may
            // outlive the ctor call; a borrow could not be stored (it would
            // dangle). A primitive copies, so its ownership is immaterial.
            field_ownership(field_ty),
            span,
        ),
    ];
    // `self.<field> = value` — receiver is `SelfExpr` so the ctor-init analysis
    // and codegen field-write path treat it like a hand-written ctor body.
    let receiver = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        self_ty,
        HirExprKind::SelfExpr,
    );
    let value = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        field_ty.clone(),
        HirExprKind::Param(value_id),
    );
    let assign = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        field_ty.clone(),
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(receiver),
                index: FieldIndex::new(0),
                origin: box_id,
                bytes: AccessBytes::default(),
            },
            value: Box::new(value),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(assign), span)],
        span,
    );
    ctx.program.push_function(HirFunction {
        name: naming::ctor_of(&type_name_of(ctx, box_id)),
        kind: HirFunctionKind::Constructor {
            class: box_id,
            self_param: self_id,
        },
        params,
        return_type: HirType::Unit,
        body,
        span,
        ..Default::default()
    });
}

/// Synthesise one unbox shim per trait contract method. The returned `Vec` is
/// the dispatch row in contract order.
fn synth_shims(
    ctx: &mut LowerCtx,
    trait_id: TypeId,
    box_id: TypeId,
    boxable: &Boxable,
    span: axle_diagnostics::Span,
) -> Vec<FunctionId> {
    let HirTypeDef::Trait { methods, .. } = ctx.program.type_def(trait_id) else {
        return Vec::new();
    };
    let methods: Vec<HirTraitMethod> = methods.clone();
    methods
        .iter()
        .filter_map(|m| synth_one_shim(ctx, trait_id, box_id, boxable, m, span))
        .collect()
}

/// The concrete body for trait method `name` on a boxed value: the impl
/// block's arm, or the struct/enum's inherent method (falling back to a
/// grafted trait default). `None` leaves the row short — codegen omits the
/// pair, exactly as the class path does for a missing body.
fn resolve_body(
    ctx: &LowerCtx,
    trait_id: TypeId,
    boxable: &Boxable,
    name: &str,
) -> Option<FunctionId> {
    ctx.program
        .impl_method(trait_id, &boxable.field_ty, name)
        .or_else(|| match boxable.kind {
            BoxKind::ValueType(vid) => ctx.program.trait_slot_body(vid, trait_id, name),
            BoxKind::Primitive => None,
        })
}

/// Leading parameters of a concrete body that carry its receiver.
const RECEIVER_SLOTS: usize = 1;

/// One shim for trait method `m`. The shim takes the box pointer as `self`,
/// loads the boxed value, and tail-calls the concrete body with
/// `[receiver, …forwarded params]`, where the receiver is `&self.value` when
/// that body's own `self` slot is a pointer (a struct / grafted-default body)
/// and the loaded value otherwise (a primitive or by-value enum receiver).
fn synth_one_shim(
    ctx: &mut LowerCtx,
    trait_id: TypeId,
    box_id: TypeId,
    boxable: &Boxable,
    method: &HirTraitMethod,
    span: axle_diagnostics::Span,
) -> Option<FunctionId> {
    let impl_fid = resolve_body(ctx, trait_id, boxable, &method.name)?;
    // A body of another arity answers no slot of this contract: the row stays
    // short, and the mismatch is reported where the body is judged against it.
    let body_arity = ctx.program.function(impl_fid).params.len();
    if body_arity != RECEIVER_SLOTS + method.params.len() {
        return None;
    }
    // The concrete body's own `self` slot decides the receiver shape.
    let wants_ptr = matches!(
        ctx.program.function(impl_fid).params.first().map(|p| &p.ty),
        Some(HirType::HeapOwned(_))
    );
    let ret = method.return_type.clone();

    ctx.fn_ctx.next_param_id = IdAllocator::new(0);
    let self_id = ctx.alloc_param_id();
    let mut params = vec![HirParameter {
        id: self_id,
        ..HirParameter::self_ptr(box_id, span)
    }];
    // Forward the trait method's own parameters, re-id'd for this standalone
    // function, each with the ownership the concrete body gave it: a body that
    // only reads a parameter its contract declares `mut` honours the contract,
    // and a shim that kept the contract's `mut` would be a `mut` parameter its
    // own body never writes.
    let body_params: Vec<OwnershipKind> = ctx
        .program
        .function(impl_fid)
        .params
        .iter()
        .skip(RECEIVER_SLOTS)
        .map(|p| p.ownership)
        .collect();
    let mut fwd_ids = Vec::with_capacity(method.params.len());
    for (p, ownership) in method.params.iter().zip(body_params) {
        let pid = ctx.alloc_param_id();
        fwd_ids.push(pid);
        params.push(HirParameter {
            id: pid,
            ownership,
            ..p.clone()
        });
    }

    // `self.<field>` — the boxed value.
    let box_ptr = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::HeapOwned(Box::new(HirType::User(box_id))),
        HirExprKind::Param(self_id),
    );
    let field = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        boxable.field_ty.clone(),
        HirExprKind::Field(HirFieldExpr::new(
            Box::new(box_ptr),
            FieldIndex::new(0),
            box_id,
        )),
    );
    let receiver = if wants_ptr {
        // A struct / grafted-default body takes `self` by pointer: pass the
        // address of the box's own field so a `mut self` write lands there.
        HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            HirType::HeapOwned(Box::new(boxable.field_ty.clone())),
            HirExprKind::AddrOf(Box::new(field)),
        )
    } else {
        field
    };

    let mut call_args = Vec::with_capacity(1 + fwd_ids.len());
    call_args.push(receiver);
    for (pid, p) in fwd_ids.iter().zip(method.params.iter()) {
        call_args.push(HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            p.ty.clone(),
            HirExprKind::Param(*pid),
        ));
    }
    let call = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        ret.clone(),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(impl_fid),
            args: call_args,
            callee_span: span,
            effect: Default::default(),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Return(Some(call)), span)],
        span,
    );
    let fid = ctx.program.push_function(HirFunction {
        name: naming::trait_box_shim(&type_name_of(ctx, box_id), &method.name),
        // `Free` because the call site dispatches the shim through the box's
        // row rather than as a method on the box class. It still *has* a
        // receiver — the box pointer — so the shape is declared here, where it
        // is prepended, and `HirFunction::receiver_param` reads it.
        kind: HirFunctionKind::Free,
        self_abi: SelfAbiKind::Pointer,
        params,
        return_type: ret,
        body,
        throws: method.throws.clone(),
        span,
        ..Default::default()
    });
    Some(fid)
}

/// Ownership for the box ctor's `value` param: `own` for a struct / enum
/// value that is moved into the field (a borrow would dangle once stored),
/// the default borrow for a primitive (copied, so ownership is immaterial).
fn field_ownership(field_ty: &HirType) -> axle_ast::declaration::OwnershipKind {
    match field_ty {
        HirType::User(_) => OwnershipKind::Owned,
        _ => OwnershipKind::default(),
    }
}

/// Span of a type definition — used as the synthesis span so diagnostics point
/// at the trait declaration.
fn type_span(ctx: &LowerCtx, id: TypeId) -> axle_diagnostics::Span {
    match ctx.program.type_def(id) {
        HirTypeDef::Struct { span, .. }
        | HirTypeDef::Class { span, .. }
        | HirTypeDef::Exception { span, .. }
        | HirTypeDef::Trait { span, .. }
        | HirTypeDef::Enum { span, .. }
        | HirTypeDef::Alias { span, .. } => *span,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::ParamId;

    use axle_hir::program::ImplMethod;

    use super::*;

    const METHOD: &str = "scale";

    fn value_param(id: u32, name: &str, ownership: OwnershipKind) -> HirParameter {
        HirParameter::new(
            ParamId::new(id),
            name.to_string(),
            HirType::I32,
            ownership,
            Span::dummy(),
        )
    }

    /// A contract `scale(by, bias)`, and an `i32` impl-block body that takes
    /// `value_params` after its receiver.
    fn shim_over(value_params: Vec<HirParameter>) -> (LowerCtx, Option<FunctionId>) {
        let mut ctx = LowerCtx::new();
        let contract = HirTraitMethod {
            name: METHOD.to_string(),
            receiver: Some(OwnershipKind::default()),
            params: vec![
                value_param(0, "by", OwnershipKind::Mutable),
                value_param(1, "bias", OwnershipKind::default()),
            ],
            return_type: HirType::I32,
            throws: Vec::new(),
            span: Span::dummy(),
            has_default: false,
        };
        let trait_id = ctx.program.push_type(HirTypeDef::Trait {
            name: "Scalable".into(),
            type_params: Vec::new(),
            methods: vec![contract.clone()],
            extends: Vec::new(),
            span: Span::dummy(),
        });
        let mut params = vec![value_param(0, "self", OwnershipKind::default())];
        params.extend(value_params);
        let body = ctx.program.push_function(HirFunction {
            name: "i32_scale".into(),
            params,
            return_type: HirType::I32,
            ..Default::default()
        });
        ctx.program.record_impl_method(ImplMethod {
            trait_id,
            receiver: HirType::I32,
            method: METHOD.to_string(),
            function: body,
        });
        let boxable = Boxable {
            field_ty: HirType::I32,
            kind: BoxKind::Primitive,
            tag: "i32".into(),
        };
        let box_id = ctx.program.push_type(HirTypeDef::Trait {
            name: "Box".into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::dummy(),
        });
        let shim = synth_one_shim(
            &mut ctx,
            trait_id,
            box_id,
            &boxable,
            &contract,
            Span::dummy(),
        );
        (ctx, shim)
    }

    /// The shim forwards every contract parameter, each under the ownership
    /// the body gave it.
    #[test]
    fn test_synth_one_shim_forwards_each_parameter_with_the_body_ownership() {
        let (ctx, shim) = shim_over(vec![
            value_param(1, "by", OwnershipKind::default()),
            value_param(2, "bias", OwnershipKind::default()),
        ]);
        let shim = ctx
            .program
            .function(shim.expect("the body answers the contract"));
        let forwarded: Vec<OwnershipKind> =
            shim.params.iter().skip(1).map(|p| p.ownership).collect();
        assert_eq!(forwarded, vec![OwnershipKind::default(); 2]);
    }

    /// A body that takes fewer parameters than the contract gets no shim: one
    /// built from the shorter list would answer the slot with the wrong
    /// signature.
    #[test]
    fn test_synth_one_shim_refuses_a_body_of_another_arity() {
        let (_, shim) = shim_over(vec![value_param(1, "by", OwnershipKind::default())]);
        assert_eq!(shim, None);
    }
}
