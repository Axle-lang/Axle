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
//! prefetch( table[ index[ ((j+D) as u64 < len(index) as u64) ? (j + D) : 0 ] ] );
//! ```
//!
//! The lookahead is clamped rather than guarded, and the clamp is what lets the
//! inner read carry [`BoundsCheckPolicy::Elided`]: the index is in `[0, len)`
//! by construction, so a guard would trap on nothing and cost a block.
//!
//! **One comparison settles both ends, because it is unsigned.** Read as `u64`,
//! a negative `j + D` is a value above `2^63`, so a single `<` against the
//! length rejects a lookahead that ran off either end. Asking for it is a matter
//! of *type*, not of stamp: `signedness` has a single declared producer,
//! `hir_analyses::scalar_signedness`, which re-derives it from `unified_ty`
//! after every transform — so an `Unsigned` minted on an `i64` node comes back
//! `Signed`, and a signed `<` accepts a negative lookahead and hands it to an
//! elided load. The `as u64` reinterpret is what makes the request survive. See
//! `clamped_lookahead`.
//!
//! The *outer* index is not clamped and does not need to be: its address is only
//! hinted at, and codegen addresses it without an `inbounds` claim.
//!
//! # Only what the body runs anyway
//!
//! The hint sits at the head of the body, so it may only re-materialise what the
//! body reaches on its own path. `recognise::Scan` descends through straight-line
//! statements and through operators that evaluate every operand — never into an
//! `if`, a nested loop, a `try`, a `defer`, or the arms of a ternary. A gather
//! under a branch is refused, because hoisting its index to the head of the body
//! is not a wasted instruction but a different program: `if (d != 0) { … j / d … }`
//! would divide by zero from a position the guard does not cover.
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

mod declared;
mod recognise;
#[cfg(test)]
mod tests;

use axle_common::limits::PREFETCH_DISTANCE;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    visitor, AccessBytes, ArithOp, BoundsCheckPolicy, CastKind, CmpOp, HirArithBinary, HirArrayLen,
    HirBlock, HirCastExpr, HirCmpBinary, HirConditional, HirExpr, HirExprKind, HirForPattern,
    HirIndexExpr, HirLenSource, HirProgram, HirStmt, HirStmtKind, HirType, IndexSignedness,
    LocalId, NodeBuilder, NodeIdAllocator, Reason, ScalarSignedness,
};

use recognise::Gather;

/// Insert a lookahead prefetch ahead of every recognised gather.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        // Collected once per function, before the walk: the declarations the
        // lengths are recovered from are the body's own, and the walk is about
        // to rewrite that body.
        let mut pass = Prefetcher { ids: &mut ids };
        pass.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

struct Prefetcher<'a> {
    ids: &'a mut NodeIdAllocator,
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
                HirForPattern::Identifier(induction) => {
                    self.hint_loop(&mut fo.body, induction, anchor);
                }
                // Every question below is asked *of* an induction variable, so
                // a destructuring loop is refused before any of them.
                HirForPattern::Destructure(_) => {
                    verdict(anchor, Outcome::Declined(Blocker::LoopNamesNoInduction));
                }
            }
        }
        visitor::walk_hir_stmt_mut(self, stmt);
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
        let found = recognise::find(body, induction)?;
        let span = found.base.span;

        let ahead = self.clamped_lookahead(&found, span);
        let read = self.index_read(&found, ahead, span);
        let addr = self.element_of(&found, read, span);
        let prefetch = self.build_expr(span, HirType::Unit, HirExprKind::Prefetch(Box::new(addr)));
        Ok(HirStmt::new(HirStmtKind::Expression(prefetch), span))
    }

    /// `((j+D) as u64 < len as u64) ? (j + D) : 0` — provably in `[0, len)`.
    fn clamped_lookahead(&mut self, g: &Gather, span: axle_diagnostics::Span) -> HirExpr {
        let shifted = {
            let j = self.copy(&g.affine);
            let d = self.int(i128::from(PREFETCH_DISTANCE), span);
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
                    exactness: Default::default(),
                }),
            )
        };
        let zero = self.int(0, span);
        // **One** comparison, and it is unsigned.
        //
        // Read as `u64`, a negative `j + D` is a value above `2^63`, so a
        // single `<` against the length rejects a lookahead that ran off
        // either end — below the buffer and past it — with one instruction.
        // Signed, `shifted < len` accepts a negative index and hands it to a
        // read carrying `Elided`: an unguarded load below the buffer. That is
        // why the lower bound had to be asked for explicitly, and why it no
        // longer does.
        //
        // The `as u64` is a `Reinterpret`: `i64` and `u64` are the same 64
        // bits and only the reading changes, which is exactly the claim being
        // made. `scalar_signedness` re-derives the witness from `unified_ty`
        // after every transform, so `U64` is what makes the stamp survive —
        // a minted `Unsigned` on an `i64` node would be overwritten.
        let in_range = {
            let lhs = {
                let s = self.copy(&shifted);
                self.as_u64(s, span)
            };
            let rhs = {
                let len = self.array_len(&g.inner, g.inner_len, span);
                self.as_u64(len, span)
            };
            self.build_expr(
                span,
                HirType::Bool,
                HirExprKind::CmpBinary(HirCmpBinary {
                    op: CmpOp::Less,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                    unified_ty: HirType::U64,
                    signedness: ScalarSignedness::Unsigned,
                }),
            )
        };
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
        let recv = self.copy(&g.inner);
        self.build_expr(
            span,
            g.index_elem.clone(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(ahead),
                idx_signedness: IndexSignedness::KnownNonNeg,
                // The clamp is the proof: the ternary yields either a value the
                // unsigned compare placed below `len`, or `0`.
                //
                // `0` is in range whenever `len > 0`, and there is no guard here
                // that establishes it — so state what actually does. The loop
                // runs this body, and the gather it shadows reads `index[j]` for
                // the same `j`. A program in which `len == 0` is one whose own
                // next statement is an out-of-range read, and that read carries
                // its guard and traps. So the only programs that reach this
                // unguarded `index[0]` are programs already about to abort — the
                // hint does not create the fault, it precedes it by one
                // statement. Widening this to `Checked` would trap on the *hint*
                // instead, reporting a bounds failure at an index the source
                // never wrote.
                check: BoundsCheckPolicy::Elided,
                len_source: g.inner_len,
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `table[<idx>]` as a place — never loaded, only addressed.
    ///
    /// This is the node codegen's size test reads: it scales the stamped length
    /// by the element width and weighs the result against the host's last-level
    /// cache. The stamp is the real access's, so the two describe one buffer.
    fn element_of(&mut self, g: &Gather, idx: HirExpr, span: axle_diagnostics::Span) -> HirExpr {
        let recv = self.copy(&g.base);
        self.build_expr(
            span,
            g.elem.clone(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                // Addressed without a guard: an out-of-range prefetch is a
                // hardware no-op, and codegen forms the address without an
                // `inbounds` claim so no fold rests on it.
                check: BoundsCheckPolicy::Elided,
                len_source: g.base_len,
                bytes: AccessBytes::default(),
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

    fn int(&mut self, v: i128, span: axle_diagnostics::Span) -> HirExpr {
        self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(v))
    }

    /// `e as u64` — a `Reinterpret`, since `i64` and `u64` are the same width
    /// and the cast changes only how the bits are read.
    ///
    /// It is the type, not the stamp, that carries the request: see
    /// [`Self::clamped_lookahead`] for why a minted `signedness` does not
    /// survive to codegen and `unified_ty` does.
    fn as_u64(&mut self, e: HirExpr, span: axle_diagnostics::Span) -> HirExpr {
        self.build_expr(
            span,
            HirType::U64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(e),
                to: HirType::U64,
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
                signedness: ScalarSignedness::Unsigned,
            }),
        )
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
