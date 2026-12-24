//! `getU32BE(buf, i)` / `setU16LE(buf, i, v)` and their siblings — a 16-, 32-
//! or 64-bit integer read out of, or written into, a byte buffer at a byte
//! index, in a stated byte order (`axle_common::word_access`).
//!
//! Each lowers to a call of its builtin with the buffer, the index, the
//! buffer's **length** and, for a store, the value coerced to the word's
//! width. The length is an `ArrayLen` over the same place, stamped like every
//! other length read, so the span guard codegen emits compares against the
//! source every element guard on that buffer compares against.
//!
//! That is why the buffer must be a **place** — a variable, a parameter,
//! `self` or a field chain over them — of type `u8[]` / `i8[]` (E0763): the
//! length and the address are two reads of one buffer, and a computed buffer
//! would be evaluated twice. Binding it to a temporary instead would hand the
//! array to the ownership machinery as a second owner.
//!
//! The unchecked rows skip the span guard on the caller's word and are confined
//! to `unsafe { … }` (E0708), exactly like `getUnchecked`.
//!
//! A builtin call is opaque to every pass that looks for memory effects, and
//! the store rows are declared as writing caller memory
//! (`axle_hir_core::tables::builtins`), so no analysis reads through a word store — the
//! conservative direction for a write under a type the buffer never declared.

use axle_common::word_access;
use axle_common::word_access::{WordGuard, WordOp};
use axle_diagnostics::Span;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirLenSource;

use axle_ast::expression::Expression as AstExpression;
use axle_hir::build::refresh_subtree_ids;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirArrayLen, HirCallTarget, HirExpr, HirExprKind, PlaceRef};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::access_grp::access::require_integer_index;
use crate::hir_builder::expr::convert_expression;

/// Whether `name` is a word-access intrinsic's name — reserved like
/// `getUnchecked`, so no user declaration can shadow it.
pub(crate) fn is_word_intrinsic_name(name: &str) -> bool {
    word_access::by_surface(name).is_some()
}

/// Recognise and lower a word-access intrinsic. `None` for any other callee so
/// the normal free-function cascade runs.
pub(crate) fn try_word_access(
    ctx: &mut LowerCtx,
    name: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let intrinsic = word_access::by_surface(name)?;
    let access = intrinsic.access;
    if matches!(access.guard, WordGuard::Unchecked) && !ctx.in_unsafe() {
        ctx.err(SemanticError::unchecked_index_outside_unsafe(name, span));
        ctx.walk_args_for_errors(args);
        return Some(ctx.make_error(span, HirType::Error));
    }
    let want = match access.op {
        WordOp::Get => 2,
        WordOp::Set => 3,
    };
    if args.len() != want {
        ctx.err(SemanticError::wrong_argument_count(want, args.len(), span));
        ctx.walk_args_for_errors(args);
        return Some(ctx.make_error(span, HirType::Error));
    }

    let buffer = convert_expression(ctx, &args[0]);
    let idx = convert_expression(ctx, &args[1]);
    require_integer_index(ctx, &idx, span);
    let Some(len_source) = byte_array_len_source(&buffer.ty) else {
        let pretty = ctx.pretty_type(&buffer.ty);
        ctx.err(SemanticError::word_access_not_a_byte_array(
            name,
            &pretty,
            buffer.span,
        ));
        ctx.walk_args_for_errors(&args[2..]);
        return Some(ctx.make_error(span, HirType::Error));
    };
    if !is_place(&buffer) {
        ctx.err(SemanticError::word_access_buffer_not_a_place(
            name,
            buffer.span,
        ));
        ctx.walk_args_for_errors(&args[2..]);
        return Some(ctx.make_error(span, HirType::Error));
    }
    let mut len_receiver = buffer.clone();
    refresh_subtree_ids(&mut len_receiver, ctx.node_ids());
    let len = ctx.make_expr(
        buffer.span,
        HirType::I64,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(len_receiver),
            len_source,
        }),
    );
    let word_ty = builtins::word_value_type(access.width);
    let mut call_args = vec![buffer, idx, len];
    if let WordOp::Set = access.op {
        call_args.push(coerced_value(ctx, &args[2], &word_ty));
    }
    let ret = match access.op {
        WordOp::Get => word_ty,
        WordOp::Set => HirType::Unit,
    };
    let id = builtins::id_for(intrinsic.builtin)
        .expect("the builtin table carries one row per word intrinsic, built from the same table");
    Some(ctx.make_call(span, ret, HirCallTarget::Builtin(id), call_args, span))
}

/// Where a byte array's length is read from, or `None` when `ty` is not an
/// array of bytes.
fn byte_array_len_source(ty: &HirType) -> Option<HirLenSource> {
    let HirType::Array { elem, size } = ty else {
        return None;
    };
    if !matches!(**elem, HirType::U8 | HirType::I8) {
        return None;
    }
    Some(match size {
        ArraySize::Static(n) => HirLenSource::Const(*n),
        ArraySize::Dynamic => HirLenSource::Header,
    })
}

/// A read of a buffer that names it without computing it. An index or a
/// tuple projection computes, a `?.` may yield no buffer at all, and a global
/// or a static path is left outside the surface E0763 states.
fn is_place(e: &HirExpr) -> bool {
    match e.as_place() {
        Some(PlaceRef::Local(_) | PlaceRef::Param(_) | PlaceRef::SelfExpr) => true,
        Some(PlaceRef::Field(f)) => is_place(&f.receiver),
        Some(
            PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::SafeField(_)
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. },
        )
        | None => false,
    }
}

/// The stored value, at the word's width: any integer of that width is its
/// bits; a narrower one widens where assignability allows.
fn coerced_value(ctx: &mut LowerCtx, arg: &AstExpression, word_ty: &HirType) -> HirExpr {
    let mut value = convert_expression(ctx, arg);
    let same_width = value
        .ty
        .int_kind()
        .zip(word_ty.int_kind())
        .is_some_and(|(v, w)| v.bits() == w.bits());
    if same_width {
        return value;
    }
    if ctx.is_assignable_in(&value.ty, word_ty, AssignContext::CallArgument) {
        value.widen_into(ctx.node_ids(), word_ty);
    } else {
        ctx.err_argument_mismatch(&value.ty, word_ty, value.span);
    }
    value
}
