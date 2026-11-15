//! The place a copy reads from, named as many times as the body needs it.
//!
//! Entry: the parameter of a copy function. Exit: a read of that parameter, of
//! a field under it, of one element of it, or of the payload behind a null
//! test. Every read is a new node, so no two share a node id.

use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, BoundsCheckPolicy, CastKind, HirCastExpr, HirExpr, HirExprKind, HirFieldExpr,
    HirIndexExpr, HirLenSource, HirType, HirTypeDef, IndexSignedness, LocalId, ParamId,
    ScalarSignedness, TypeId,
};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::pretty;

/// A place the copy reads.
pub(super) enum CopySource {
    /// The copy function's parameter.
    Param { id: ParamId, ty: HirType },
    /// A field of a struct the copy is walking.
    Field {
        of: Box<CopySource>,
        origin: TypeId,
        index: u32,
        name: String,
        ty: HirType,
    },
    /// One element of an array the copy walks, at the position `at` holds.
    Element {
        of: Box<CopySource>,
        at: LocalId,
        ty: HirType,
    },
    /// The payload of a `T | null` place, read where a test ruled null out.
    Present { of: Box<CopySource>, ty: HirType },
}

impl CopySource {
    pub(super) fn ty(&self) -> &HirType {
        match self {
            CopySource::Param { ty, .. }
            | CopySource::Field { ty, .. }
            | CopySource::Element { ty, .. }
            | CopySource::Present { ty, .. } => ty,
        }
    }

    /// A read of this place.
    pub(super) fn read(&self, ctx: &mut LowerCtx, span: Span) -> HirExpr {
        match self {
            CopySource::Param { id, ty } => {
                ctx.make_expr(span, ty.clone(), HirExprKind::Param(*id))
            }
            CopySource::Field {
                of,
                origin,
                index,
                ty,
                ..
            } => {
                let receiver = of.read(ctx, span);
                ctx.make_expr(
                    span,
                    ty.clone(),
                    HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), *index, *origin)),
                )
            }
            CopySource::Element { of, at, ty } => {
                let receiver = of.read(ctx, span);
                let position = ctx.make_expr(span, HirType::I64, HirExprKind::Local(*at));
                ctx.make_expr(
                    span,
                    ty.clone(),
                    HirExprKind::Index(HirIndexExpr {
                        receiver: Box::new(receiver),
                        idx: Box::new(position),
                        idx_signedness: IndexSignedness::default(),
                        check: BoundsCheckPolicy::default(),
                        len_source: HirLenSource::Header,
                        bytes: AccessBytes::default(),
                    }),
                )
            }
            CopySource::Present { of, ty } => {
                let nullable = of.read(ctx, span);
                ctx.make_expr(
                    span,
                    ty.clone(),
                    HirExprKind::Cast(HirCastExpr {
                        signedness: ScalarSignedness::default(),
                        expr: Box::new(nullable),
                        to: ty.clone(),
                        kind: CastKind::NullableUnwrap,
                        narrowing_fit: Default::default(),
                    }),
                )
            }
        }
    }

    /// The path from the copied value down to this place, as the author would
    /// write it: `inner.cells`, `[].name`.
    pub(super) fn path(&self) -> String {
        match self {
            CopySource::Param { .. } => String::new(),
            CopySource::Field { of, name, .. } => match of.path() {
                parent if parent.is_empty() => name.clone(),
                parent => format!("{parent}.{name}"),
            },
            CopySource::Element { of, .. } => format!("{}[]", of.path()),
            CopySource::Present { of, .. } => of.path(),
        }
    }

    /// The fields of the struct this place holds, each as a place of its own.
    pub(super) fn fields(&self, ctx: &LowerCtx, struct_id: TypeId) -> Vec<CopySource> {
        let Some(HirTypeDef::Struct { fields, .. }) = ctx.program.resolved_def(struct_id) else {
            return Vec::new();
        };
        fields
            .iter()
            .zip(0u32..)
            .map(|(field, index)| CopySource::Field {
                of: Box::new(self.again()),
                origin: struct_id,
                index,
                name: field.name.clone(),
                ty: field.ty.clone(),
            })
            .collect()
    }

    /// Reports that this place has no duplicate, and answers a read of it so
    /// the body still types.
    pub(super) fn refused(&self, ctx: &mut LowerCtx, requested_at: Span) -> HirExpr {
        let held = pretty::pretty_type(&ctx.program.types, self.ty());
        ctx.err(SemanticError::value_has_no_copy(
            &self.path(),
            &held,
            requested_at,
        ));
        self.read(ctx, requested_at)
    }

    /// The same place, named a second time.
    pub(super) fn again(&self) -> CopySource {
        match self {
            CopySource::Param { id, ty } => CopySource::Param {
                id: *id,
                ty: ty.clone(),
            },
            CopySource::Field {
                of,
                origin,
                index,
                name,
                ty,
            } => CopySource::Field {
                of: Box::new(of.again()),
                origin: *origin,
                index: *index,
                name: name.clone(),
                ty: ty.clone(),
            },
            CopySource::Element { of, at, ty } => CopySource::Element {
                of: Box::new(of.again()),
                at: *at,
                ty: ty.clone(),
            },
            CopySource::Present { of, ty } => CopySource::Present {
                of: Box::new(of.again()),
                ty: ty.clone(),
            },
        }
    }
}
