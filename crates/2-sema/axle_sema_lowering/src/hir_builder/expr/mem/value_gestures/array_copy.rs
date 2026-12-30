//! The function that duplicates an array whose elements each need a copy of
//! their own: an array of structs holding storage, an array of objects.
//!
//! Entry: the element type, once every struct it reaches has its fields. Exit:
//! a [`FunctionId`] for
//!
//! ```text
//! fn (source : T[]) : T[] {
//!     let copy = new T[source.length];
//!     let at = 0;
//!     while (at < source.length) { copy[at] = <duplicate of source[at]>; at = at + 1; }
//!     return copy;
//! }
//! ```
//!
//! written in ordinary HIR. A per-element copy hidden inside one node would be
//! a call no effect, escape or reachability analysis sees; a loop of stores is
//! read by each of them as the loop it is, and the element proof finds a
//! buffer allocated here and filled by statement-position stores of fresh
//! values — the shape it already clears.
//!
//! One function exists per element type. It is registered before its body is
//! built, so a struct that holds an array of itself names the function being
//! written rather than asking for it again.

use axle_common::{DataInit, Mutability};
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::naming;
use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    AccessBytes, ArithFit, ArithOverflow, HirAllocStrategy, HirLenSource, IndexSignedness,
    OverflowSafety,
};

use axle_ast::declaration::OwnershipKind;
use axle_hir::expr::{
    HirArithBinary, HirArrayLen, HirAssignExpr, HirCmpBinary, HirExpr, HirExprKind, HirLValue,
    HirNewArray,
};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirBlock, HirLoopMeta, HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt};

use super::copy_source::CopySource;
use super::functions::{declare_unwritten, UnwrittenSignature};
use crate::hir_builder::ctx::LowerCtx;

/// The parameter the array arrives in.
const SOURCE_PARAM: &str = "source";
/// The buffer being filled, and the position being copied.
const COPY_LOCAL: &str = "copy";
const POSITION_LOCAL: &str = "at";

/// The function that duplicates a `T[]` of element type `elem`, or `None` when
/// `elem` names no user type to key it by.
pub(super) fn array_copy_fn(
    ctx: &mut LowerCtx,
    elem: &HirType,
    requested_at: Span,
) -> Option<FunctionId> {
    let element_id = elem.peel_class_id()?;
    if let Some(function) = ctx.value_gestures.array_copy(element_id) {
        return Some(function);
    }
    let array_ty = HirType::Array {
        elem: Box::new(elem.clone()),
        size: ArraySize::Dynamic,
    };
    let unwritten = declare_unwritten(
        ctx,
        UnwrittenSignature {
            keyed_by: element_id,
            name_of: naming::value_array_copy_fn,
            param_name: SOURCE_PARAM,
            param_ty: array_ty.clone(),
            ownership: OwnershipKind::Borrowed,
            span: requested_at,
        },
    );
    let function = unwritten.function;
    ctx.value_gestures.note_array_copy(element_id, function);

    let walk = ArrayWalk {
        param: unwritten.param,
        array_ty,
        elem: elem.clone(),
        span: requested_at,
    };
    let mut written = ctx.program.function(function).clone();
    written.locals = walk.locals();
    written.body = walk.body(ctx);
    ctx.program.set_function(function, written);
    Some(function)
}

/// One array copy being written: the parameter it reads, the two types it
/// moves between and where its nodes are reported.
struct ArrayWalk {
    param: ParamId,
    array_ty: HirType,
    elem: HirType,
    span: Span,
}

impl ArrayWalk {
    /// The buffer being filled.
    const COPY: LocalId = LocalId::new(0);
    /// The position being copied.
    const POSITION: LocalId = LocalId::new(1);

    fn locals(&self) -> Vec<HirLocal> {
        let local = |id: LocalId, name: &str, ty: HirType| HirLocal {
            id,
            name: name.to_string(),
            ty,
            span: self.span,
            ..Default::default()
        };
        vec![
            local(Self::COPY, COPY_LOCAL, self.array_ty.clone()),
            local(Self::POSITION, POSITION_LOCAL, HirType::I64),
        ]
    }

    fn source(&self) -> CopySource {
        CopySource::Param {
            id: self.param,
            ty: self.array_ty.clone(),
        }
    }

    fn body(&self, ctx: &mut LowerCtx) -> HirBlock {
        let span = self.span;
        let copy = ctx.make_expr(span, self.array_ty.clone(), HirExprKind::Local(Self::COPY));
        let stmts = vec![
            self.declare_copy(ctx),
            self.declare_position(ctx),
            self.fill(ctx),
            HirStmt::new(HirStmtKind::Return(Some(copy)), span),
        ];
        HirBlock::new(stmts, span)
    }

    /// `source.length`, read from the buffer's header.
    fn length(&self, ctx: &mut LowerCtx) -> HirExpr {
        let receiver = self.source().read(ctx, self.span);
        ctx.make_expr(
            self.span,
            HirType::I64,
            HirExprKind::ArrayLen(HirArrayLen {
                receiver: Box::new(receiver),
                len_source: HirLenSource::Header,
            }),
        )
    }

    fn position(&self, ctx: &mut LowerCtx) -> HirExpr {
        ctx.make_expr(self.span, HirType::I64, HirExprKind::Local(Self::POSITION))
    }

    /// `let copy = new T[source.length];` — zeroed, so a slot the loop has not
    /// reached holds nothing a teardown would release.
    fn declare_copy(&self, ctx: &mut LowerCtx) -> HirStmt {
        let count = self.length(ctx);
        let buffer = ctx.make_expr(
            self.span,
            self.array_ty.clone(),
            HirExprKind::NewArray(HirNewArray {
                elem: self.elem.clone(),
                count: Box::new(count),
                strategy: HirAllocStrategy::default(),
                count_proof: Box::default(),
                data_init: DataInit::default(),
                supersedes: None,
                confinement: Default::default(),
            }),
        );
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: Self::COPY,
                name: COPY_LOCAL.to_string(),
                ty: self.array_ty.clone(),
                init: Some(buffer),
                mutability: Mutability::Mutable,
            }),
            self.span,
        )
    }

    /// `let at = 0;`
    fn declare_position(&self, ctx: &mut LowerCtx) -> HirStmt {
        let start = ctx.make_expr(self.span, HirType::I64, HirExprKind::IntLiteral(0));
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: Self::POSITION,
                name: POSITION_LOCAL.to_string(),
                ty: HirType::I64,
                init: Some(start),
                mutability: Mutability::Mutable,
            }),
            self.span,
        )
    }

    /// `while (at < source.length) { copy[at] = …; at = at + 1; }`
    fn fill(&self, ctx: &mut LowerCtx) -> HirStmt {
        let span = self.span;
        let position = self.position(ctx);
        let length = self.length(ctx);
        let more = ctx.make_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(position),
                rhs: Box::new(length),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::default(),
            }),
        );
        let body = HirBlock::new(vec![self.store_duplicate(ctx), self.step(ctx)], span);
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: more,
                body,
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::from_source_hint(None),
            }),
            span,
        )
    }

    /// `copy[at] = <duplicate of source[at]>;`
    fn store_duplicate(&self, ctx: &mut LowerCtx) -> HirStmt {
        let span = self.span;
        let element = CopySource::Element {
            of: Box::new(self.source()),
            at: Self::POSITION,
            ty: self.elem.clone(),
        };
        let duplicate = element.duplicate(ctx, span);
        let receiver = ctx.make_expr(span, self.array_ty.clone(), HirExprKind::Local(Self::COPY));
        let position = self.position(ctx);
        let store = ctx.make_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(receiver),
                    idx: Box::new(position),
                    idx_signedness: IndexSignedness::default(),
                    check: Default::default(),
                    len_source: HirLenSource::Header,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(duplicate),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(store), span)
    }

    /// `at = at + 1;`
    fn step(&self, ctx: &mut LowerCtx) -> HirStmt {
        let span = self.span;
        let position = self.position(ctx);
        let one = ctx.make_expr(span, HirType::I64, HirExprKind::IntLiteral(1));
        // The position walks the copied array's elements one at a time, so it
        // never passes the `i64` length of a buffer in memory.
        let mut exactness = OverflowSafety::of(ArithOverflow::Exact);
        exactness.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::Lowering,
            Reason::SynthesisedInRange,
        ));
        let next = ctx.make_expr(
            span,
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(position),
                rhs: Box::new(one),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::default(),
                div: Default::default(),
                exactness,
            }),
        );
        let advance = ctx.make_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(Self::POSITION),
                value: Box::new(next),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(advance), span)
    }
}
