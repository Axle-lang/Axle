//! The two functions a struct's gestures call, synthesised on first use.
//!
//! `copy a` calls a function that reads its parameter and returns a literal
//! built from a duplicate of each field; `own a` calls one that takes its
//! parameter `own` and returns it. Both are ordinary functions, so the checks
//! and passes after lowering read them as they read any call: the transfer
//! charges its source and withholds that source's release, and a value a call
//! is proven to hand over is released by the binding that receives it.
//!
//! Entry: a struct's [`TypeId`], whose fields may not be lowered yet. Exit: a
//! [`FunctionId`] whose signature is final. A transfer's body is final at once.
//! A copy's body is written by [`settle`], run after the crate's declarations
//! are lowered, when every struct it reaches has its fields.

use std::collections::HashMap;
use std::mem;

use axle_common::id_alloc::IdAllocator;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_ast::declaration::OwnershipKind;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::contract::{self, WholeRead};
use super::copy_source::CopySource;
use super::grants::{self, Grants};
use super::lower::ValueGesture;
use crate::hir_builder::ctx::LowerCtx;

/// The name of the one parameter each synthesised function takes.
const VALUE_PARAM: &str = "value";

/// The functions synthesised so far, and the copies whose body is owed.
#[derive(Default)]
pub(crate) struct ValueGestureFns {
    copies: HashMap<TypeId, FunctionId>,
    transfers: HashMap<TypeId, FunctionId>,
    /// The array copies, by the user type their elements name.
    array_copies: HashMap<TypeId, FunctionId>,
    unwritten_copies: Vec<UnwrittenCopy>,
    /// The whole reads noted while lowering, judged once the fields are known.
    whole_reads: Vec<WholeRead>,
    /// The `mut a` / `own a` markers written over values that are not structs.
    pub(crate) grants: Grants,
}

impl ValueGestureFns {
    /// The gesture `function` was synthesised for, when it is one of these.
    pub(super) fn gesture_of(&self, function: FunctionId) -> Option<ValueGesture> {
        let synthesised_for = |table: &HashMap<TypeId, FunctionId>| {
            table.values().any(|synthesised| *synthesised == function)
        };
        if synthesised_for(&self.copies) {
            Some(ValueGesture::Copy)
        } else if synthesised_for(&self.transfers) {
            Some(ValueGesture::Own)
        } else {
            None
        }
    }

    /// The function that duplicates an array of `element`, once requested.
    pub(super) fn array_copy(&self, element: TypeId) -> Option<FunctionId> {
        self.array_copies.get(&element).copied()
    }

    /// Record `function` as the copy of an array of `element`.
    pub(super) fn note_array_copy(&mut self, element: TypeId, function: FunctionId) {
        self.array_copies.insert(element, function);
    }

    /// Keep `read` for [`settle`].
    pub(super) fn note(&mut self, read: WholeRead) {
        self.whole_reads.push(read);
    }

    /// The reads noted so far, leaving none behind.
    pub(super) fn take_reads(&mut self) -> Vec<WholeRead> {
        mem::take(&mut self.whole_reads)
    }
}

/// A copy function whose signature exists and whose body waits for the
/// struct's fields.
struct UnwrittenCopy {
    struct_id: TypeId,
    function: FunctionId,
    param: ParamId,
    /// The `copy` that first asked, where a field with no duplicate is
    /// reported.
    requested_at: Span,
}

/// The function `copy` calls for a value of struct `struct_id`.
pub(super) fn copy_fn(ctx: &mut LowerCtx, struct_id: TypeId, requested_at: Span) -> FunctionId {
    if let Some(function) = ctx.value_gestures.copies.get(&struct_id) {
        return *function;
    }
    let unwritten = declare_unwritten(
        ctx,
        UnwrittenSignature {
            keyed_by: struct_id,
            name_of: naming::value_copy_fn,
            param_name: VALUE_PARAM,
            param_ty: HirType::User(struct_id),
            ownership: OwnershipKind::Borrowed,
            span: requested_at,
        },
    );
    ctx.value_gestures
        .copies
        .insert(struct_id, unwritten.function);
    ctx.value_gestures.unwritten_copies.push(UnwrittenCopy {
        struct_id,
        function: unwritten.function,
        param: unwritten.param,
        requested_at,
    });
    unwritten.function
}

/// The function `own` calls for a value of struct `struct_id`.
pub(super) fn transfer_fn(ctx: &mut LowerCtx, struct_id: TypeId, span: Span) -> FunctionId {
    if let Some(function) = ctx.value_gestures.transfers.get(&struct_id) {
        return *function;
    }
    let unwritten = declare_unwritten(
        ctx,
        UnwrittenSignature {
            keyed_by: struct_id,
            name_of: naming::value_transfer_fn,
            param_name: VALUE_PARAM,
            param_ty: HirType::User(struct_id),
            ownership: OwnershipKind::Owned,
            span,
        },
    );
    ctx.value_gestures
        .transfers
        .insert(struct_id, unwritten.function);
    let handed_back = ctx.make_expr(
        span,
        HirType::User(struct_id),
        HirExprKind::Param(unwritten.param),
    );
    write_body(ctx, unwritten.function, handed_back, span);
    unwritten.function
}

/// Write the body of every copy function requested so far, then report the
/// whole reads that needed a gesture.
///
/// Writing one may request another: a struct nested by value is expanded in
/// place, but nothing stops a later request from arriving while this runs, so
/// the queue is drained rather than iterated.
pub(crate) fn settle(ctx: &mut LowerCtx) {
    while let Some(copy) = ctx.value_gestures.unwritten_copies.pop() {
        let source = CopySource::Param {
            id: copy.param,
            ty: HirType::User(copy.struct_id),
        };
        let duplicate = source.duplicate(ctx, copy.requested_at);
        write_body(ctx, copy.function, duplicate, copy.requested_at);
    }
    contract::settle_reads(ctx);
    grants::settle_unreached(ctx);
}

/// The first parameter of a function being synthesised: numbered from zero
/// for the new function, with the counter of the body being lowered put back
/// as it was found.
fn fresh_param(ctx: &mut LowerCtx) -> ParamId {
    let saved_param = ctx.fn_ctx.next_param_id.high_water();
    ctx.fn_ctx.next_param_id = IdAllocator::new(0);
    let param = ctx.alloc_param_id();
    ctx.fn_ctx.next_param_id = IdAllocator::new(saved_param);
    param
}

/// A synthesised function whose signature is final and whose body is not
/// written: the id callers name, and the parameter its body will read.
pub(super) struct UnwrittenFunction {
    pub(super) function: FunctionId,
    pub(super) param: ParamId,
}

/// The signature of a synthesised `(param : T) : T`.
pub(super) struct UnwrittenSignature {
    /// The user type whose name the function carries.
    pub(super) keyed_by: TypeId,
    pub(super) name_of: fn(&str, usize) -> String,
    pub(super) param_name: &'static str,
    /// The parameter's type, which is also the return type.
    pub(super) param_ty: HirType,
    pub(super) ownership: OwnershipKind,
    pub(super) span: Span,
}

/// Push a function with the given signature and an empty body.
pub(super) fn declare_unwritten(
    ctx: &mut LowerCtx,
    signature: UnwrittenSignature,
) -> UnwrittenFunction {
    let param = fresh_param(ctx);
    let type_name = ctx.program.type_def(signature.keyed_by).name().to_string();
    let slot = ctx.program.functions.len();
    let function = ctx.program.push_function(HirFunction {
        name: (signature.name_of)(&type_name, slot),
        kind: HirFunctionKind::Free,
        params: vec![HirParameter::new(
            param,
            signature.param_name.to_string(),
            signature.param_ty.clone(),
            signature.ownership,
            signature.span,
        )],
        return_type: signature.param_ty,
        body: HirBlock::new(Vec::new(), signature.span),
        crate_id: ctx.crate_ctx.current_crate,
        span: signature.span,
        ..Default::default()
    });
    UnwrittenFunction { function, param }
}

/// Give `function` the body `return <result>;`, filling the slot its unwritten
/// reserved.
fn write_body(ctx: &mut LowerCtx, function: FunctionId, result: HirExpr, span: Span) {
    let mut written = ctx.program.function(function).clone();
    written.body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Return(Some(result)), span)],
        span,
    );
    ctx.program.set_function(function, written);
}
