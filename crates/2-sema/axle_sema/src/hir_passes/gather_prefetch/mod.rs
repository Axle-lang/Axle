//! Anticipating the one load the hardware cannot.
//!
//! # Why it exists
//!
//! ```text
//! for (i of 0..n) {
//!     total = total + table[index[i]];
//! }
//! ```
//!
//! `index[i]` walks in step and the hardware prefetcher has it. `table[…]`
//! does not: the address of the next iteration's load is a value this
//! iteration has not read yet, so the core stalls on it. Past the last-level
//! cache that stall *is* the loop.
//!
//! A hint is not free, and **the sign of its effect flips at the last-level
//! cache**: below it the line was already on its way and the instruction is
//! pure cost, above it the stall is the loop. Measured both ways, the
//! magnitudes are comparable — a hint on a table that fits costs about what a
//! hint on a table that does not saves.
//!
//! # Where the threshold is not
//!
//! That cliff is the last-level cache of the machine **running** the program,
//! not the one that compiled it, and the two differ by more than an order of
//! magnitude across the parts this language targets. A constant here would bake
//! one development machine into the language. So this pass decides only *which
//! gathers qualify by shape*; the size test is emitted by codegen against a
//! figure the runtime reads off the host, the way `target-cpu` is.
//!
//! # What it emits
//!
//! At the head of the loop body, before the gather it anticipates:
//!
//! ```text
//! prefetch( table[ index[ (j + D) <u len(index) ? (j + D) : 0 ] ] );
//! ```
//!
//! The lookahead is clamped rather than guarded: the comparison is **unsigned**,
//! so one instruction rejects a negative `j + D` and an overlarge one alike, and
//! the select that follows is branch-free. That clamp is what lets the inner
//! read carry [`BoundsCheckPolicy::Elided`] — the index is provably in
//! `[0, len)` by construction, so a guard would trap on nothing and cost a
//! block. The *outer* index is not clamped and does not need to be: its address
//! is only hinted at, and codegen addresses it without an `inbounds` claim.
//!
//! # Sema decides, codegen transcribes
//!
//! Everything above is ordinary HIR — an `if`, a ternary, two indexed reads —
//! plus the one leaf `HirExprKind::Prefetch`, which means "address this place,
//! read nothing". Codegen learns no arithmetic.
//!
//! The one fact the size test needs is a **length**, and it arrives the same
//! way: the minted access carries the [`HirLenSource`] copied off the real
//! access it shadows. Codegen reads that stamp rather than asking the receiver
//! what kind of array it is.

mod recognise;
#[cfg(test)]
mod tests;

use axle_common::limits::PREFETCH_DISTANCE;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::Reason;
use axle_hir::{
    ArithOp, BoundsCheckPolicy, CmpOp, HirArithBinary, HirArrayLen, HirBlock, HirCmpBinary,
    HirConditional, HirExpr, HirExprKind, HirIndexExpr, HirLenSource, HirProgram, HirStmt,
    HirStmtKind, HirType, IndexSignedness, LocalId, NodeBuilder, NodeIdAllocator, ScalarSignedness,
};
use recognise::{Buffers, Gather};

/// Insert a lookahead prefetch ahead of every recognised gather.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        // Collected once per function, before the walk: the declarations the
        // lengths are recovered from are the body's own, and the walk is about
        // to rewrite that body.
        let bufs = Buffers::of(&f.body);
        let mut pass = Prefetcher {
            ids: &mut ids,
            bufs,
        };
        pass.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

struct Prefetcher<'a> {
    ids: &'a mut NodeIdAllocator,
    bufs: Buffers,
}

impl NodeBuilder for Prefetcher<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Prefetcher<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // A `for … of` is the one loop shape that names its induction variable,
        // and the premise this rests on is stated against exactly that.
        if let HirStmtKind::ForOf(fo) = &mut stmt.kind {
            let anchor = fo.iterable.id;
            match fo.pattern {
                axle_hir::HirForPattern::Identifier(induction) => {
                    self.hint_loop(&mut fo.body, induction, anchor);
                }
                // Every question below is asked *of* an induction variable, so
                // a destructuring loop is refused before any of them.
                axle_hir::HirForPattern::Destructure(_) => {
                    verdict(anchor, Outcome::Declined(Blocker::LoopNamesNoInduction));
                }
            }
        }
        axle_hir::visitor::walk_hir_stmt_mut(self, stmt);
    }
}

/// File this loop's hint verdict.
///
/// Only a `for … of` is filed. Every other expression in the program would
/// otherwise report a refusal, and the answer to "why did my gather get no
/// hint" would arrive buried under every node that never asked the question.
/// The loop's iterable anchors it — the node a reader points at when they mean
/// "this loop".
fn verdict(anchor: axle_hir::HirNodeId, outcome: Outcome) {
    record(move || Decision {
        pass: "gather_prefetch",
        function: None,
        node: Some(anchor),
        subject: Subject::Prefetch,
        outcome,
        detail: "lookahead prefetch of a gather".to_string(),
    });
}

impl Prefetcher<'_> {
    /// Prepend one hint per gather this body holds, in source order.
    ///
    /// The first gather only. A second one over the same table would prefetch a
    /// line the first already asked for, and one over a different table would
    /// double the hint traffic for a second win nothing has measured.
    fn hint_loop(&mut self, body: &mut HirBlock, induction: LocalId, anchor: axle_hir::HirNodeId) {
        match self.first_gather_hint(body, induction) {
            Ok(hint) => {
                verdict(
                    anchor,
                    Outcome::Applied(Reason::ScatteredReadWithAffineIndex),
                );
                body.stmts.insert(0, hint);
            }
            Err(blocker) => verdict(anchor, Outcome::Declined(blocker)),
        }
    }

    /// Build the guarded hint for the body's first recognised gather.
    fn first_gather_hint(
        &mut self,
        body: &HirBlock,
        induction: LocalId,
    ) -> Result<HirStmt, Blocker> {
        let found = recognise::find(body, induction, &self.bufs)?;
        let span = found.base.span;

        let ahead = self.clamped_lookahead(&found, span);
        let read = self.index_read(&found, ahead, span);
        let addr = self.element_of(&found, read, span);
        let prefetch = self.build_expr(span, HirType::Unit, HirExprKind::Prefetch(Box::new(addr)));
        Ok(HirStmt::new(HirStmtKind::Expression(prefetch), span))
    }

    /// `(j + D) <u len(index) ? (j + D) : 0` — provably in `[0, len)`.
    ///
    /// Unsigned, so the one comparison rejects a negative `j + D` and an
    /// overlarge one alike; a signed pair would need two.
    fn clamped_lookahead(&mut self, g: &Gather, span: axle_diagnostics::Span) -> HirExpr {
        let shifted = {
            let j = self.copy(&g.affine);
            let d = self.int(i64::from(PREFETCH_DISTANCE), span);
            self.build_expr(
                span,
                HirType::I64,
                HirExprKind::ArithBinary(HirArithBinary {
                    op: ArithOp::Add,
                    lhs: Box::new(j),
                    rhs: Box::new(d),
                    unified_ty: HirType::I64,
                    signedness: ScalarSignedness::Signed,
                    div: None,
                }),
            )
        };
        let in_range = {
            let lhs = self.copy(&shifted);
            let len = self.array_len(&g.inner, g.inner_len, span);
            self.build_expr(
                span,
                HirType::Bool,
                HirExprKind::CmpBinary(HirCmpBinary {
                    op: CmpOp::Less,
                    lhs: Box::new(lhs),
                    rhs: Box::new(len),
                    unified_ty: HirType::I64,
                    signedness: ScalarSignedness::Unsigned,
                }),
            )
        };
        let zero = self.int(0, span);
        self.build_expr(
            span,
            HirType::I64,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(in_range),
                then_expr: Box::new(shifted),
                else_expr: Box::new(zero),
            }),
        )
    }

    /// `index[<ahead>]` — a real read, whose index the clamp already bounded.
    fn index_read(&mut self, g: &Gather, ahead: HirExpr, span: axle_diagnostics::Span) -> HirExpr {
        let elem = g.inner.ty.peel_indexable().cloned().unwrap_or(HirType::I64);
        let recv = self.copy(&g.inner);
        self.build_expr(
            span,
            elem,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(ahead),
                idx_signedness: IndexSignedness::KnownNonNeg,
                // The clamp is the proof: the ternary yields either a value the
                // unsigned compare placed below `len`, or `0`, which the guard's
                // `len > 0` makes legal.
                check: BoundsCheckPolicy::Elided,
                len_source: g.inner_len,
            }),
        )
    }

    /// `table[<idx>]` as a place — never loaded, only addressed.
    ///
    /// This is the node codegen's size test reads: it scales the stamped length
    /// by the element width and weighs the result against the host's last-level
    /// cache. The stamp is the real access's, so the two describe one buffer.
    fn element_of(&mut self, g: &Gather, idx: HirExpr, span: axle_diagnostics::Span) -> HirExpr {
        let elem = g.base.ty.peel_indexable().cloned().unwrap_or(HirType::I64);
        let recv = self.copy(&g.base);
        self.build_expr(
            span,
            elem,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                // Addressed without a guard: an out-of-range prefetch is a
                // hardware no-op, and codegen forms the address without an
                // `inbounds` claim so no fold rests on it.
                check: BoundsCheckPolicy::Elided,
                len_source: g.base_len,
            }),
        )
    }

    fn array_len(
        &mut self,
        recv: &HirExpr,
        len_source: HirLenSource,
        span: axle_diagnostics::Span,
    ) -> HirExpr {
        let receiver = self.copy(recv);
        self.build_expr(
            span,
            HirType::I64,
            HirExprKind::ArrayLen(HirArrayLen {
                receiver: Box::new(receiver),
                len_source,
            }),
        )
    }

    fn int(&mut self, v: i64, span: axle_diagnostics::Span) -> HirExpr {
        self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(v))
    }

    /// A copy of a source subtree with every node id replaced by a fresh one.
    ///
    /// Node ids are unique program-wide and this emits the table, the index
    /// array and the affine index each a second time. A bare `clone()` would
    /// hand those copies the original's ids — the duplicate the well-formedness
    /// oracle rejects, and the aliasing that makes a node-keyed table answer for
    /// the wrong node.
    fn copy(&mut self, src: &HirExpr) -> HirExpr {
        struct Renumber<'a>(&'a mut NodeIdAllocator);
        impl HirVisitMut for Renumber<'_> {
            fn visit_expr(&mut self, e: &mut HirExpr) {
                e.id = self.0.fresh();
                walk_hir_expr_mut(self, e);
            }
        }
        let mut out = src.clone();
        Renumber(self.ids).visit_expr(&mut out);
        out
    }
}
