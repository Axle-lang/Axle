//! The duplicate of one place, by the shape its type is copied in.
//!
//! Entry: a [`CopySource`] and the program, in which every struct the place
//! reaches has its fields. Exit: an expression yielding a value independent of
//! the source, built from ordinary nodes — a read, a call, a literal, a
//! conditional — or, for a type nothing duplicates, the refusal reported once
//! and a read of the place so the body still types.
//!
//! [`CopySource::duplicate`] only routes: each [`CopyShape`] has one method
//! below that builds it.

use axle_common::abi::fn_name;
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{
    HirArraySegment, HirCallTarget, HirCmpBinary, HirConditional, HirExpr, HirExprKind,
    HirFieldInit, HirStructInit,
};

use super::array_copy;
use super::copy_shape::{CopyShape, CLONE_METHOD};
use super::copy_source::CopySource;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::into_slot;
use crate::hir_builder::expr::dispatch::calls::declared_call;
use crate::hir_builder::expr::leaves::literals;
use crate::hir_builder::expr::mem::array_concat;

impl CopySource {
    /// An independent duplicate of the value at this place.
    pub(super) fn duplicate(&self, ctx: &mut LowerCtx, at: Span) -> HirExpr {
        match CopyShape::of(&ctx.program, self.ty()) {
            CopyShape::Bitwise => self.read(ctx, at),
            CopyShape::DetachedString => self.detached_string(ctx, at),
            CopyShape::FlatArray => self.fresh_buffer(ctx, at),
            CopyShape::FieldByField(struct_id) => self.field_by_field(ctx, struct_id, at),
            CopyShape::ClonedObject(class) => self.cloned_object(ctx, class, at),
            CopyShape::ElementwiseArray => self.each_element(ctx, at),
            CopyShape::UnderNullTest => self.unless_null(ctx, at),
            CopyShape::Refused => self.refused(ctx, at),
        }
    }

    /// `__string_clone(<place>)`: a buffer the copy owns. A build that carries
    /// no such builtin reads the source's string, which the copy then only
    /// names.
    fn detached_string(&self, ctx: &mut LowerCtx, at: Span) -> HirExpr {
        let shared = self.read(ctx, at);
        let Some(clone) = builtins::id_for(fn_name::STRING_CLONE) else {
            return shared;
        };
        ctx.make_call(
            at,
            self.ty().clone(),
            HirCallTarget::Builtin(clone),
            vec![shared],
            at,
        )
    }

    /// `[...<place>]`: a buffer of the same length holding the same slots.
    fn fresh_buffer(&self, ctx: &mut LowerCtx, at: Span) -> HirExpr {
        let buffer = self.read(ctx, at);
        array_concat::build_array_concat(ctx, vec![HirArraySegment::Spread(buffer)], at)
    }

    /// `S { f0: <duplicate of place.f0>, … }`.
    fn field_by_field(&self, ctx: &mut LowerCtx, struct_id: TypeId, at: Span) -> HirExpr {
        let fields = FieldIndex::numbered(self.fields(ctx, struct_id))
            .map(|(index, field)| HirFieldInit {
                index,
                value: field.duplicate(ctx, at),
                span: at,
            })
            .collect();
        ctx.make_expr(
            at,
            HirType::User(struct_id),
            HirExprKind::StructInit(HirStructInit {
                ty: struct_id,
                fields,
                name_span: at,
            }),
        )
    }

    /// `<place>.clone()`, through the tail every written method call takes.
    fn cloned_object(&self, ctx: &mut LowerCtx, class: TypeId, at: Span) -> HirExpr {
        let object = self.read(ctx, at);
        declared_call::call_with_no_argument(ctx, object, class, CLONE_METHOD, at)
            .unwrap_or_else(|| self.refused(ctx, at))
    }

    /// A call to the function that walks the array and duplicates each element.
    fn each_element(&self, ctx: &mut LowerCtx, at: Span) -> HirExpr {
        let Some(elem) = into_slot::declared_array_elem(self.ty()).cloned() else {
            return self.refused(ctx, at);
        };
        let Some(walk) = array_copy::array_copy_fn(ctx, &elem, at) else {
            return self.refused(ctx, at);
        };
        let array = self.read(ctx, at);
        ctx.make_call(
            at,
            self.ty().clone(),
            HirCallTarget::Function(walk),
            vec![array],
            at,
        )
    }

    /// `(<place> == null) ? null : <duplicate of the payload>`, typed as the
    /// place.
    ///
    /// The place is a read with no effect, so it is named twice rather than
    /// bound: once for the test, once — through the unwrap the test justifies
    /// — for the duplicate.
    fn unless_null(&self, ctx: &mut LowerCtx, at: Span) -> HirExpr {
        let HirType::Nullable(payload_ty) = self.ty() else {
            return self.refused(ctx, at);
        };
        let payload = CopySource::Present {
            of: Box::new(self.clone()),
            ty: (**payload_ty).clone(),
        };
        let mut duplicate = payload.duplicate(ctx, at);
        into_slot::wrap_for_nullable_slot(ctx, &mut duplicate, self.ty());
        let is_null = self.is_null(ctx, at);
        let absent = literals::null_literal(ctx, at);
        ctx.make_expr(
            at,
            self.ty().clone(),
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(is_null),
                then_expr: Box::new(absent),
                else_expr: Box::new(duplicate),
            }),
        )
    }

    /// `<place> == null`.
    fn is_null(&self, ctx: &mut LowerCtx, at: Span) -> HirExpr {
        let tested = self.read(ctx, at);
        let null = literals::null_literal(ctx, at);
        ctx.make_expr(
            at,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Eq,
                lhs: Box::new(tested),
                rhs: Box::new(null),
                // Inert for the pointer/null compare codegen takes here.
                unified_ty: HirType::Bool,
                signedness: ScalarSignedness::default(),
            }),
        )
    }
}
