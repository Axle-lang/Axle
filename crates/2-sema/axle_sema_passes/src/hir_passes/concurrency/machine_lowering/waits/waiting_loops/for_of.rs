//! `for (i of lo..hi)` that waits: the counter codegen keeps to itself becomes a
//! local, so the machine's frame can hold it across a turn.
//!
//! ```text
//! for (i of lo..hi) { b }  let i = lo;
//!                          let __lp = false;
//!                          while (true) {
//!                            if (__lp) { i = i + 1; }
//!                            __lp = true;
//!                            if (!(i < hi)) { break; }
//!                            b
//!                          }
//! ```
//!
//! `lo..=hi` tests `i <= hi`, and leaves on `i == hi` ahead of the step: `hi` may
//! be the last value of its type, which the step would wrap past.
//!
//! Entry: a loop over a range written in place, the one form an array or a held
//! range has by now. `hi` is read again on each turn, as codegen reads it:
//! `for_of_range_end` has bound it to a local wherever that could change it.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;
use axle_hir_core::ops::{ArithOp, CmpOp};
use axle_hir_core::ty::HirType;

use axle_hir::build::id_refresh::refresh_subtree_ids;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirCmpBinary, HirExpr, HirExprKind, HirLValue,
};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirForOfStmt, HirForPattern, HirStmt, HirStmtKind, HirVariableDecl};

use super::{only_if, WaitingLoops};

/// The counter of one loop and the bound it runs to.
struct Counter {
    local: LocalId,
    ty: HirType,
    end: HirExpr,
    span: Span,
}

impl WaitingLoops<'_> {
    pub(super) fn rewrite_for_of(&mut self, l: HirForOfStmt, span: Span, out: &mut Vec<HirStmt>) {
        let (HirForPattern::Identifier(local), HirType::Range(ty), HirExprKind::RangeBinary(range)) =
            (&l.pattern, &l.iterable.ty, &l.iterable.kind)
        else {
            out.push(HirStmt::new(HirStmtKind::ForOf(l), span));
            return;
        };
        let counter = Counter {
            local: *local,
            ty: (**ty).clone(),
            end: (*range.hi).clone(),
            span,
        };
        out.push(self.start(&counter, (*range.lo).clone()));

        let (step, in_range) = match range.inclusive {
            true => (self.step_unless_at_the_end(&counter), CmpOp::LessEq),
            false => (vec![self.step(&counter)], CmpOp::Less),
        };
        let mut head = self.after_the_first_turn(step, span, out);
        let test = self.compare_to_end(&counter, in_range);
        head.extend(self.exit_unless(test));
        self.endless(head, l.body, span, out);
    }

    /// `let i = lo;`
    fn start(&mut self, counter: &Counter, lo: HirExpr) -> HirStmt {
        let name = naming::FOR_INDEX_LOCAL.to_string();
        self.counters.push(HirLocal::new(
            counter.local,
            name.clone(),
            counter.ty.clone(),
            counter.span,
        ));
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: counter.local,
                name,
                ty: counter.ty.clone(),
                init: Some(lo),
                mutability: Mutability::Mutable,
            }),
            counter.span,
        )
    }

    /// `if (i == hi) { break; } i = i + 1;`
    fn step_unless_at_the_end(&mut self, counter: &Counter) -> Vec<HirStmt> {
        let at_the_end = self.compare_to_end(counter, CmpOp::Eq);
        let leave = HirStmt::new(HirStmtKind::Break, counter.span);
        vec![
            only_if(at_the_end, vec![leave], counter.span),
            self.step(counter),
        ]
    }

    /// `i = i + 1;`
    fn step(&mut self, counter: &Counter) -> HirStmt {
        let one = self.build_expr(counter.span, counter.ty.clone(), HirExprKind::IntLiteral(1));
        let next = HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(self.read(counter)),
            rhs: Box::new(one),
            unified_ty: counter.ty.clone(),
            signedness: counter.ty.scalar_signedness(),
            div: None,
            exactness: Default::default(),
        });
        let store = HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(counter.local),
            value: Box::new(self.build_expr(counter.span, counter.ty.clone(), next)),
        });
        HirStmt::new(
            HirStmtKind::Expression(self.build_expr(counter.span, HirType::Unit, store)),
            counter.span,
        )
    }

    /// `i <op> hi`, over a read of `hi` of its own.
    fn compare_to_end(&mut self, counter: &Counter, op: CmpOp) -> HirExpr {
        let mut end = counter.end.clone();
        refresh_subtree_ids(&mut end, self.ids);
        let compare = HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(self.read(counter)),
            rhs: Box::new(end),
            unified_ty: counter.ty.clone(),
            signedness: counter.ty.scalar_signedness(),
        });
        self.build_expr(counter.span, HirType::Bool, compare)
    }

    fn read(&mut self, counter: &Counter) -> HirExpr {
        self.build_expr(
            counter.span,
            counter.ty.clone(),
            HirExprKind::Local(counter.local),
        )
    }
}
