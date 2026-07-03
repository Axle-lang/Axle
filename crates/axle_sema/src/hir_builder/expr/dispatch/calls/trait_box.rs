//! Primitive→trait box coercion (§5.11.5).
//!
//! A primitive (`i32`, `f64`, …) can *satisfy* a trait bound through the
//! trait's `impl Self` table, but a trait-typed slot wants a pointer whose
//! leading `__type_id` word selects the concrete body (codegen's
//! `trait_dispatch` reads that word off the receiver). A bare primitive has
//! no such header. This module bridges the gap **additively** — class→trait
//! assignability and `trait_dispatch.rs` are untouched.
//!
//! When a primitive flows into a trait-typed call argument and the trait has
//! an `impl Self` body for that primitive, [`try_box_coercion`] wraps the
//! argument in a freshly synthesised one-field *box class*:
//!
//! * the box lays its single field after the `__type_id` header like any
//!   class, so its RTTI tag sits at offset 0 (the shape `trait_dispatch`
//!   loads);
//! * a synthesised ctor stores the primitive into the field;
//! * one *unbox shim* per trait method loads the field and tail-calls the
//!   existing `impl Self` value-self body;
//! * the box is recorded in [`axle_hir::HirProgram::trait_box_rows`] so
//!   `hir_analyses::trait_box_synth` can materialise the
//!   `trait_vtables[(trait, box_class)]` dispatch row.
//!
//! The wrap is a `HeapAlloc` typed `HeapOwned<box>`; the escape analysis
//! demotes it to a stack box when the value does not escape (no drop), and
//! keeps it on the heap — freed once by the ordinary owned-object drop
//! machinery — when it does. No new `HirExprKind` is introduced.

use crate::hir_builder::ctx::LowerCtx;
use axle_common::id_alloc::IdAllocator;
use axle_hir::{
    naming, FunctionId, HirAllocStrategy, HirAllocation, HirAssignExpr, HirBlock, HirCallExpr,
    HirCallTarget, HirExpr, HirExprKind, HirField, HirFieldExpr, HirFunction, HirFunctionKind,
    HirLValue, HirParameter, HirStmt, HirStmtKind, HirTraitMethod, HirType, HirTypeDef,
    TraitBoxRow, TypeId,
};

/// If `arg` is a primitive flowing into a trait-typed parameter `pty` that
/// has an `impl Self` body for that primitive, box it: replace `arg` with a
/// `HeapOwned<box>` allocation carrying the primitive, and return `true` so
/// the caller skips the ordinary assignability / widening path. Returns
/// `false` (leaving `arg` untouched) for every other shape.
pub(crate) fn try_box_coercion(ctx: &mut LowerCtx, arg: &mut HirExpr, pty: &HirType) -> bool {
    let HirType::User(trait_id) = *pty else {
        return false;
    };
    if !matches!(ctx.program.type_def(trait_id), HirTypeDef::Trait { .. }) {
        return false;
    }
    // Only a scalar value needs boxing; a class flowing into a trait slot
    // keeps the zero-cost class→trait path. The `impl Self` body must exist
    // for this exact primitive, else there is no method to dispatch.
    if !is_boxable(&arg.ty) {
        return false;
    }
    let prim = arg.ty.clone();
    if !has_impl_self(ctx, trait_id, &prim) {
        return false;
    }

    let box_id = get_or_synth_box(ctx, trait_id, &prim);
    let span = arg.span;
    // Move the primitive operand out behind a placeholder; `inner` keeps its own
    // node id. The wrapping `HeapAlloc` gets a FRESH id — reusing the operand's
    // would make two distinct nodes share one identity and corrupt any id-keyed
    // analysis (escape sets, per-node caches).
    let inner = std::mem::replace(arg, HirExpr::error(arg.id, span, prim.clone()));
    *arg = HirExpr {
        id: ctx.alloc_hir_node_id(),
        span,
        ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
        kind: HirExprKind::HeapAlloc(HirAllocation {
            ty: box_id,
            args: vec![inner],
            strategy: HirAllocStrategy::default(),
        }),
    };
    true
}

/// `true` for a **trivially-copyable** scalar that can be wrapped in a box.
/// The box ctor does a plain field store, so only a value type the box can
/// own by copy is safe to box: `String` is excluded because the box copies
/// just the pointer and carries no destructor — an escaping boxed string
/// would dereference freed memory in the unbox shim. (`String` boxing waits
/// on the box owning/refcounting its field.) A `User` / pointer / array /
/// tuple type is excluded too: a class reaches a trait slot through the
/// zero-cost class→trait path, and the rest carry no `impl Self` body.
fn is_boxable(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
}

/// Short, identifier-safe tag for a boxable primitive — used to name the box
/// class. The caller restricts `ty` to the [`is_boxable`] scalar set (which
/// excludes `string`); the catch-all is a defensive fallback for an
/// unexpected shape, never reached on the gated path.
fn prim_tag(ty: &HirType) -> &'static str {
    match ty {
        HirType::I8 => "i8",
        HirType::I16 => "i16",
        HirType::I32 => "i32",
        HirType::I64 => "i64",
        HirType::F32 => "f32",
        HirType::F64 => "f64",
        HirType::Bool => "bool",
        HirType::Char => "char",
        _ => "prim",
    }
}

/// `true` when the trait has an `impl Self` value-self body for `prim`.
fn has_impl_self(ctx: &LowerCtx, trait_id: TypeId, prim: &HirType) -> bool {
    ctx.program
        .impl_self_methods
        .iter()
        .any(|m| m.trait_id == trait_id && &m.receiver == prim)
}

/// The box class for `(trait, prim)`, synthesising it (class + ctor + unbox
/// shims + recorded dispatch row) on first use and reusing the cached one
/// afterwards.
fn get_or_synth_box(ctx: &mut LowerCtx, trait_id: TypeId, prim: &HirType) -> TypeId {
    if let Some(row) = ctx
        .program
        .trait_box_rows
        .iter()
        .find(|r| r.trait_id == trait_id && &r.prim == prim)
    {
        return row.box_class;
    }
    synth_box(ctx, trait_id, prim)
}

/// Synthesise the full box machinery for `(trait, prim)` and return the box
/// class id. Param/local counters are saved/restored so the synthesised
/// functions number their params from zero without disturbing the caller's
/// in-flight body.
fn synth_box(ctx: &mut LowerCtx, trait_id: TypeId, prim: &HirType) -> TypeId {
    let span = type_span(ctx, trait_id);
    let trait_name = type_name_of(ctx, trait_id);
    let box_name = naming::trait_box_class(&trait_name, prim_tag(prim));

    // Reserve the class id first so the ctor / shims can reference it.
    let box_id = ctx.program.push_type(HirTypeDef::Class {
        name: box_name,
        base: None,
        traits: Vec::new(),
        fields: vec![HirField {
            name: naming::TRAIT_BOX_FIELD.to_string(),
            ty: prim.clone(),
            span,
        }],
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span,
    });

    let saved_local = ctx.fn_ctx.next_local_id.high_water();
    let saved_param = ctx.fn_ctx.next_param_id.high_water();

    synth_ctor(ctx, box_id, prim, span);
    let shims = synth_shims(ctx, trait_id, box_id, prim, span);

    ctx.fn_ctx.next_local_id = IdAllocator::new(saved_local);
    ctx.fn_ctx.next_param_id = IdAllocator::new(saved_param);

    ctx.program.trait_box_rows.push(TraitBoxRow {
        trait_id,
        prim: prim.clone(),
        box_class: box_id,
        shims,
    });
    box_id
}

/// Synthesise the box constructor `(self, value)` with body
/// `this.<field> = value`, registered as `Constructor { class: box_id }` so
/// `TypeIndices` finds it and codegen's `invoke_ctor` stores the field.
fn synth_ctor(ctx: &mut LowerCtx, box_id: TypeId, prim: &HirType, span: axle_diagnostics::Span) {
    ctx.fn_ctx.next_param_id = IdAllocator::new(0);
    let self_id = ctx.alloc_param_id();
    let value_id = ctx.alloc_param_id();
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(box_id)));
    let params = vec![
        HirParameter {
            id: self_id,
            ty: self_ty.clone(),
            ..HirParameter::self_param(box_id, span)
        },
        HirParameter {
            id: value_id,
            name: naming::TRAIT_BOX_FIELD.to_string(),
            ty: prim.clone(),
            ownership: axle_ast::OwnershipKind::default(),
            span,
            slot_class: axle_hir::SlotClass::default(),
            abi_attrs: axle_hir::ParamAbiAttrs::default(),
            container_move: axle_hir::ContainerMove::None,
        },
    ];
    // `this.<field> = value` — receiver is `This` so the ctor-init analysis
    // and codegen field-write path treat it like a hand-written ctor body.
    let receiver = HirExpr::new(ctx.alloc_hir_node_id(), span, self_ty, HirExprKind::This);
    let value = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        prim.clone(),
        HirExprKind::Param(value_id),
    );
    let assign = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        prim.clone(),
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(receiver),
                index: 0,
                origin: box_id,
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

/// Synthesise one unbox shim per trait contract method. Each shim takes the
/// box pointer as `self`, loads the boxed primitive, and tail-calls the
/// `impl Self` value-self body with `[primitive, …forwarded params]`. The
/// returned `Vec` is the dispatch row in contract order.
fn synth_shims(
    ctx: &mut LowerCtx,
    trait_id: TypeId,
    box_id: TypeId,
    prim: &HirType,
    span: axle_diagnostics::Span,
) -> Vec<FunctionId> {
    let HirTypeDef::Trait { methods, .. } = ctx.program.type_def(trait_id) else {
        return Vec::new();
    };
    let methods: Vec<HirTraitMethod> = methods.clone();
    methods
        .iter()
        .filter_map(|m| synth_one_shim(ctx, trait_id, box_id, prim, m, span))
        .collect()
}

/// One shim for trait method `m`. `None` when no `impl Self` body resolves
/// for `(trait, prim)` — the row would then be short and codegen leaves the
/// pair absent, exactly as the class path does for a missing body.
fn synth_one_shim(
    ctx: &mut LowerCtx,
    trait_id: TypeId,
    box_id: TypeId,
    prim: &HirType,
    method: &HirTraitMethod,
    span: axle_diagnostics::Span,
) -> Option<FunctionId> {
    let impl_fid = ctx
        .program
        .impl_self_methods
        .iter()
        .find(|im| im.trait_id == trait_id && &im.receiver == prim)
        .map(|im| im.function)?;
    let ret = method.return_type.clone();

    ctx.fn_ctx.next_param_id = IdAllocator::new(0);
    let self_id = ctx.alloc_param_id();
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(box_id)));
    let mut params = vec![HirParameter {
        id: self_id,
        ty: self_ty,
        ..HirParameter::self_param(box_id, span)
    }];
    // Forward the trait method's own parameters verbatim, re-id'd for this
    // standalone function.
    let mut fwd_ids = Vec::with_capacity(method.params.len());
    for p in &method.params {
        let pid = ctx.alloc_param_id();
        fwd_ids.push(pid);
        params.push(HirParameter {
            id: pid,
            ..p.clone()
        });
    }

    // `self.<field>` — the boxed primitive.
    let receiver = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        HirType::HeapOwned(Box::new(HirType::User(box_id))),
        HirExprKind::Param(self_id),
    );
    let field = HirExpr::new(
        ctx.alloc_hir_node_id(),
        span,
        prim.clone(),
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(receiver),
            index: 0,
            origin: box_id,
            load_attrs: Default::default(),
        }),
    );
    let mut call_args = Vec::with_capacity(1 + fwd_ids.len());
    call_args.push(field);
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
        kind: HirFunctionKind::Free,
        params,
        return_type: ret,
        body,
        throws: method.throws.clone(),
        span,
        ..Default::default()
    });
    Some(fid)
}

/// Name of a trait / class type id, falling back to a placeholder so a
/// degenerate program never panics during synthesis.
fn type_name_of(ctx: &LowerCtx, id: TypeId) -> String {
    match ctx.program.type_def(id) {
        HirTypeDef::Trait { name, .. } | HirTypeDef::Class { name, .. } => name.clone(),
        _ => format!("Type{}", id.0),
    }
}

/// Span of a type definition — used as the synthesis span for the box's
/// class / ctor / shims so diagnostics point at the trait declaration.
fn type_span(ctx: &LowerCtx, id: TypeId) -> axle_diagnostics::Span {
    match ctx.program.type_def(id) {
        HirTypeDef::Struct { span, .. }
        | HirTypeDef::Class { span, .. }
        | HirTypeDef::Trait { span, .. }
        | HirTypeDef::Enum { span, .. }
        | HirTypeDef::Alias { span, .. } => *span,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_boxable_accepts_trivially_copyable_scalars() {
        for ty in [
            HirType::I8,
            HirType::I32,
            HirType::I64,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
        ] {
            assert!(is_boxable(&ty), "{ty:?} should be boxable");
        }
    }

    #[test]
    fn test_is_boxable_rejects_string() {
        // The box copies only the string pointer and has no destructor, so an
        // escaping boxed string would be a use-after-free — excluded until the
        // box owns its field.
        assert!(!is_boxable(&HirType::String));
    }

    #[test]
    fn test_is_boxable_rejects_aggregates_and_pointers() {
        // A class flowing into a trait slot keeps the zero-cost class→trait
        // path; arrays / unit / nullable carry no `impl Self` body. None box.
        for ty in [
            HirType::User(TypeId::new(3)),
            HirType::Unit,
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::Nullable(Box::new(HirType::I32)),
        ] {
            assert!(!is_boxable(&ty), "{ty:?} must not be boxable");
        }
    }

    #[test]
    fn test_prim_tag_is_identifier_safe_and_distinct() {
        assert_eq!(prim_tag(&HirType::I32), "i32");
        assert_eq!(prim_tag(&HirType::F64), "f64");
        assert_ne!(prim_tag(&HirType::I32), prim_tag(&HirType::I64));
    }
}
