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
//! | a field read or the length of an array held in a field ([`HirExpr::is_relocatable_operand`]) | also stores into no field, stores through no pointer, takes no address and runs no code it does not show: no call, constructor, release, task-runtime entry or base constructor |
//! | one that reads an element | also stores into no element |
//!
//! A store into an array element cannot change a field, so a field end over a
//! body that fills an array stays in place; a store through a pointer can land
//! on either.
//!
//! When the end is bound, the start is bound first unless it is a literal:
//! evaluating the end may change what the start reads (a call that writes a
//! global, a store through a pointer), and the two keep the order they were
//! written in.

use std::mem;

use axle_diagnostics::Span;
use axle_hir::{naming, HirBlock, HirExpr, HirExprKind, HirStmt};

use super::synthetic::LoopLocal;
use crate::hir_builder::ctx::LowerCtx;

/// `true` when `end` answers the same on every evaluation of the loop header:
/// `body` writes none of the names it reads, and, for an end that reads memory,
/// nothing in `body` can change what it reads.
fn end_is_fixed_during(end: &HirExpr, body: &HirBlock) -> bool {
    if !end.binding_reads().is_disjoint_from(&body.binding_writes()) {
        return false;
    }
    if end.is_function_of_bindings() {
        return true;
    }
    if !end.is_relocatable_operand() {
        return false;
    }
    let effects = body.memory_effects();
    let what_it_reads_may_change = match end.reads_an_element() {
        true => effects.may_rewrite_a_field() || effects.may_rewrite_an_element(),
        false => effects.may_rewrite_a_field(),
    };
    !what_it_reads_may_change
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
    let start_reads_nothing = range.lo.as_int_literal().is_some();
    if !start_reads_nothing {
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
        HirRangeBinary, HirStmtKind, HirType, LocalId, RangeSignedness, TypeId,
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

    /// A local the fixtures store through or into.
    const STORED: u32 = 9;

    /// A body whose only statement stores `0` into `target`.
    fn body_storing_into(ctx: &mut LowerCtx, target: HirLValue) -> HirBlock {
        let value = expr(ctx, HirExprKind::IntLiteral(0));
        let store = expr(
            ctx,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), sp())],
            sp(),
        )
    }

    /// Reddens when only the end is bound ahead of a named start: the end is
    /// then evaluated first, and a call in it can change what the start reads.
    #[test]
    fn test_bind_range_end_once_binds_a_named_start_ahead_of_a_call_end() {
        let mut ctx = LowerCtx::new();
        let start = expr(&mut ctx, HirExprKind::Local(LocalId::new(BOUND)));
        let end = call(&mut ctx);
        let mut iterable = range(&mut ctx, start, end);
        let body = HirBlock::new(Vec::new(), sp());
        let declarations = bind_range_end_once(&mut ctx, &mut iterable, &body, sp());
        assert_eq!(
            declarations.len(),
            2,
            "the start is bound first, then the end"
        );
    }

    /// Reddens when a field end stays in place over a body that stores through
    /// a pointer: the pointer may land on the field.
    #[test]
    fn test_bind_range_end_once_binds_a_field_end_when_the_body_stores_through_a_pointer() {
        let mut ctx = LowerCtx::new();
        let field = field_end(&mut ctx);
        let zero = expr(&mut ctx, HirExprKind::IntLiteral(0));
        let mut iterable = range(&mut ctx, zero, field);
        let pointer = expr(&mut ctx, HirExprKind::Local(LocalId::new(STORED)));
        let body = body_storing_into(&mut ctx, HirLValue::Deref(Box::new(pointer)));
        let declarations = bind_range_end_once(&mut ctx, &mut iterable, &body, sp());
        assert_eq!(declarations.len(), 1);
        assert!(matches!(end_of(&iterable), HirExprKind::Local(_)));
    }

    /// An array store cannot change a field: the growth copy's
    /// `for (i of 0..self.len) next[i] = data[i]` keeps its end in place, which
    /// the realloc recogniser reads.
    #[test]
    fn test_bind_range_end_once_leaves_a_field_end_over_an_array_fill() {
        let mut ctx = LowerCtx::new();
        let field = field_end(&mut ctx);
        let zero = expr(&mut ctx, HirExprKind::IntLiteral(0));
        let mut iterable = range(&mut ctx, zero, field);
        let buffer = expr(&mut ctx, HirExprKind::Local(LocalId::new(STORED)));
        let index = expr(&mut ctx, HirExprKind::IntLiteral(0));
        let element = HirLValue::Index {
            receiver: Box::new(buffer),
            idx: Box::new(index),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        };
        let body = body_storing_into(&mut ctx, element);
        assert!(bind_range_end_once(&mut ctx, &mut iterable, &body, sp()).is_empty());
    }

    /// A constructor that shrinks the field the loop is bounded by: no `Call`
    /// node names it, yet it runs on every iteration.
    const CONSTRUCTOR_SHRINKS_THE_END: &str = "class Counter {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
}
class Shrinker {
    pub seen : i32;
    constructor(c : Counter) { c.n = 1; self.seen = c.n; }
}
fn main() : i32 {
    let c = new Counter(5);
    let mut turns = 0;
    for (i of 0..c.n) {
        let s = new Shrinker(c);
        turns = turns + s.seen;
    }
    return turns;
}";

    /// Reddens when a field end stays in place over a body whose constructor
    /// can rewrite the field: the end would be read again after it shrank.
    #[test]
    fn test_bind_range_end_once_binds_a_field_end_when_the_body_constructs() {
        let program =
            crate::tests::analyze_code(CONSTRUCTOR_SHRINKS_THE_END).expect("the fixture analyses");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares `main`");
        assert!(main
            .locals
            .iter()
            .any(|local| local.name == naming::FOR_RANGE_END_LOCAL));
    }
}
