//! The end of a range `for-of` is evaluated once, when the loop is entered.
//!
//! # Pipeline role
//!
//! Entry: the lowered `lo..hi` iterable and the lowered body. Exit: the same
//! iterable, its end replaced by a read of an immutable `$for_range_end` local
//! when evaluating it again could answer differently, and the declarations the
//! caller emits ahead of the loop.
//!
//! Codegen tests the induction against `hi` on every iteration, so an end read
//! straight from the source would be re-evaluated each time: a call run per
//! iteration, a field the body shrinks seen shrinking. Binding it here keeps the
//! range a loop `lo` and the array form already are (evaluated once), and lets
//! every analysis and the emitter see one meaning.
//!
//! An end the body cannot change stays in place, since reading it again answers
//! the same; binding it would hide the very shape the bounds proofs, the
//! trip-count analyses and the idiom recognisers read:
//!
//! | End | Stays in place when the body |
//! |---|---|
//! | a function of bindings ([`HirExpr::is_function_of_bindings`]): literals, constants, names, arithmetic, the length of an array held in a name | writes none of the names it reads |
//! | a field read or the length of an array held in a field ([`HirExpr::is_relocatable_operand`]) | also stores into no field, calls nothing, awaits nothing and takes no address |
//! | one that reads an element | also stores into no element |
//!
//! When the end is bound and the start is not such a value, the start is bound
//! first, so the two keep the order they were written in.

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    collect_binding_writes, naming, ExprWrite, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt,
    LocalId, ParamId,
};

use super::synthetic::LoopLocal;
use crate::hir_builder::ctx::LowerCtx;

/// Every local and parameter an expression reads.
#[derive(Default)]
struct BindingReads {
    locals: HashSet<LocalId>,
    params: HashSet<ParamId>,
}

impl HirVisit for BindingReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.locals.insert(id);
        }
        if let HirExprKind::Param(id) = expr.kind {
            self.params.insert(id);
        }
        walk_hir_expr(self, expr);
    }
}

/// What a loop body does that could change a value read from memory.
#[derive(Default)]
struct MemoryEffects {
    /// A call, a `spawn`, an `await` or an address taken: anything may change
    /// after it.
    opaque: bool,
    /// A store into a field.
    field_stores: bool,
    /// A store into an element, or through a pointer.
    element_stores: bool,
}

impl HirVisit for MemoryEffects {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.kind.write() {
            Some(ExprWrite::Place(HirLValue::Field { .. })) => self.field_stores = true,
            Some(ExprWrite::Place(HirLValue::Index { .. } | HirLValue::Deref(_))) => {
                self.element_stores = true
            }
            Some(ExprWrite::AddrOf(_)) => self.opaque = true,
            Some(ExprWrite::Place(
                HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error,
            ))
            | None => {}
        }
        if let HirExprKind::Call(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::Await(_)
        | HirExprKind::AwaitTimeout(_) = expr.kind
        {
            self.opaque = true;
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether an expression reads an array element.
#[derive(Default)]
struct ElementReads {
    found: bool,
}

impl HirVisit for ElementReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Index(_) | HirExprKind::Deref(_) = expr.kind {
            self.found = true;
        }
        walk_hir_expr(self, expr);
    }
}

/// `true` when `end` answers the same on every evaluation of the loop header:
/// `body` writes none of the names it reads, and, for an end that reads memory,
/// nothing in `body` can change what it reads.
fn end_is_fixed_during(end: &HirExpr, body: &HirBlock) -> bool {
    let mut reads = BindingReads::default();
    reads.visit_expr(end);
    let writes = collect_binding_writes(body);
    let names_kept =
        reads.locals.is_disjoint(&writes.locals) && reads.params.is_disjoint(&writes.params);
    if !names_kept {
        return false;
    }
    if end.is_function_of_bindings() {
        return true;
    }
    if !end.is_relocatable_operand() {
        return false;
    }
    let mut effects = MemoryEffects::default();
    effects.visit_block(body);
    let mut elements = ElementReads::default();
    elements.visit_expr(end);
    let memory_kept = !effects.opaque && !effects.field_stores;
    memory_kept && !(elements.found && effects.element_stores)
}

/// Move `slot`'s expression into a fresh immutable local named `name`, leave a
/// read of that local in its place, and return the declaration.
fn bind_once(ctx: &mut LowerCtx, name: &str, slot: &mut HirExpr, span: Span) -> HirStmt {
    let ty = slot.ty.clone();
    let local = LoopLocal::immutable(name, ty.clone(), span);
    let id = local.register(ctx);
    let read = ctx.make_expr(span, ty, HirExprKind::Local(id));
    let value = mem::replace(slot, read);
    local.declaration(id, Some(value))
}

/// The declarations to run ahead of the loop over `iterable`, which is
/// rewritten to read the locals they bind. Empty when the end is fixed already,
/// or when `iterable` is not a range written in place.
pub(super) fn bind_range_end_once(
    ctx: &mut LowerCtx,
    iterable: &mut HirExpr,
    body: &HirBlock,
    span: Span,
) -> Vec<HirStmt> {
    let HirExprKind::RangeBinary(range) = &mut iterable.kind else {
        return Vec::new();
    };
    if end_is_fixed_during(&range.hi, body) {
        return Vec::new();
    }
    let mut declarations = Vec::new();
    if !range.lo.is_function_of_bindings() {
        declarations.push(bind_once(
            ctx,
            naming::FOR_RANGE_START_LOCAL,
            &mut range.lo,
            span,
        ));
    }
    declarations.push(bind_once(
        ctx,
        naming::FOR_RANGE_END_LOCAL,
        &mut range.hi,
        span,
    ));
    declarations
}

#[cfg(test)]
mod tests {
    use axle_hir::{
        FunctionId, HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr, HirLValue,
        HirRangeBinary, HirStmtKind, HirType, RangeSignedness, TypeId,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// The local every fixture bounds its loop by.
    const BOUND: u32 = 7;

    fn expr(ctx: &mut LowerCtx, kind: HirExprKind) -> HirExpr {
        ctx.make_expr(sp(), HirType::I32, kind)
    }

    fn call(ctx: &mut LowerCtx) -> HirExpr {
        expr(
            ctx,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn range(ctx: &mut LowerCtx, lo: HirExpr, hi: HirExpr) -> HirExpr {
        ctx.make_expr(
            sp(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: RangeSignedness::default(),
            }),
        )
    }

    /// `bound = 0;` as the body's only statement.
    fn body_writing_the_bound(ctx: &mut LowerCtx) -> HirBlock {
        let value = expr(ctx, HirExprKind::IntLiteral(0));
        let write = expr(
            ctx,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(BOUND)),
                value: Box::new(value),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(write), sp())],
            sp(),
        )
    }

    /// The field index and owner a field-end fixture reads.
    const FIELD_INDEX: u32 = 1;
    const FIELD_OWNER: u32 = 1;

    /// `bound.f`: a field read off the bound local.
    fn field_end(ctx: &mut LowerCtx) -> HirExpr {
        let receiver = expr(ctx, HirExprKind::Local(LocalId::new(BOUND)));
        expr(
            ctx,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver),
                FIELD_INDEX,
                TypeId::new(FIELD_OWNER),
            )),
        )
    }

    fn end_of(iterable: &HirExpr) -> &HirExprKind {
        let HirExprKind::RangeBinary(range) = &iterable.kind else {
            panic!("the fixture builds a range");
        };
        &range.hi.kind
    }

    #[test]
    fn test_bind_range_end_once_binds_a_call_end() {
        let mut ctx = LowerCtx::new();
        let (lo, hi) = (expr(&mut ctx, HirExprKind::IntLiteral(0)), call(&mut ctx));
        let mut iterable = range(&mut ctx, lo, hi);
        let declarations = bind_range_end_once(
            &mut ctx,
            &mut iterable,
            &HirBlock::new(Vec::new(), sp()),
            sp(),
        );
        assert_eq!(declarations.len(), 1);
        assert!(matches!(end_of(&iterable), HirExprKind::Local(_)));
    }

    #[test]
    fn test_bind_range_end_once_binds_the_start_ahead_of_a_call_end() {
        let mut ctx = LowerCtx::new();
        let (lo, hi) = (call(&mut ctx), call(&mut ctx));
        let mut iterable = range(&mut ctx, lo, hi);
        let declarations = bind_range_end_once(
            &mut ctx,
            &mut iterable,
            &HirBlock::new(Vec::new(), sp()),
            sp(),
        );
        assert_eq!(declarations.len(), 2);
    }

    #[test]
    fn test_bind_range_end_once_leaves_a_literal_end() {
        let mut ctx = LowerCtx::new();
        let (lo, hi) = (
            expr(&mut ctx, HirExprKind::IntLiteral(0)),
            expr(&mut ctx, HirExprKind::IntLiteral(10)),
        );
        let mut iterable = range(&mut ctx, lo, hi);
        let declarations = bind_range_end_once(
            &mut ctx,
            &mut iterable,
            &HirBlock::new(Vec::new(), sp()),
            sp(),
        );
        assert!(declarations.is_empty());
        assert!(matches!(end_of(&iterable), HirExprKind::IntLiteral(10)));
    }

    #[test]
    fn test_bind_range_end_once_leaves_a_local_end_the_body_never_writes() {
        let mut ctx = LowerCtx::new();
        let (lo, hi) = (
            expr(&mut ctx, HirExprKind::IntLiteral(0)),
            expr(&mut ctx, HirExprKind::Local(LocalId::new(BOUND))),
        );
        let mut iterable = range(&mut ctx, lo, hi);
        let declarations = bind_range_end_once(
            &mut ctx,
            &mut iterable,
            &HirBlock::new(Vec::new(), sp()),
            sp(),
        );
        assert!(declarations.is_empty());
    }

    #[test]
    fn test_bind_range_end_once_binds_a_local_end_the_body_writes() {
        let mut ctx = LowerCtx::new();
        let (lo, hi) = (
            expr(&mut ctx, HirExprKind::IntLiteral(0)),
            expr(&mut ctx, HirExprKind::Local(LocalId::new(BOUND))),
        );
        let mut iterable = range(&mut ctx, lo, hi);
        let body = body_writing_the_bound(&mut ctx);
        let declarations = bind_range_end_once(&mut ctx, &mut iterable, &body, sp());
        assert_eq!(declarations.len(), 1);
        assert!(!matches!(end_of(&iterable), HirExprKind::Local(id) if *id == LocalId::new(BOUND)));
    }

    /// A field read the body cannot change stays in place, so the shape the
    /// growth-copy recogniser and the bounds proofs read survives.
    #[test]
    fn test_bind_range_end_once_leaves_a_field_end_a_quiet_body_cannot_change() {
        let mut ctx = LowerCtx::new();
        let field = field_end(&mut ctx);
        let zero = expr(&mut ctx, HirExprKind::IntLiteral(0));
        let mut iterable = range(&mut ctx, zero, field);
        let body = HirBlock::new(Vec::new(), sp());
        assert!(bind_range_end_once(&mut ctx, &mut iterable, &body, sp()).is_empty());
    }

    /// Reddens when a field end stays in place over a body that calls: the call
    /// may change the field, and the end would then be read again.
    #[test]
    fn test_bind_range_end_once_binds_a_field_end_when_the_body_calls() {
        let mut ctx = LowerCtx::new();
        let field = field_end(&mut ctx);
        let zero = expr(&mut ctx, HirExprKind::IntLiteral(0));
        let mut iterable = range(&mut ctx, zero, field);
        let in_body = call(&mut ctx);
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(in_body), sp())],
            sp(),
        );
        let declarations = bind_range_end_once(&mut ctx, &mut iterable, &body, sp());
        assert_eq!(declarations.len(), 1);
        assert!(matches!(end_of(&iterable), HirExprKind::Local(_)));
    }
}
