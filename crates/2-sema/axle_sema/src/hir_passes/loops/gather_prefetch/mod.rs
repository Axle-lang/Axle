//! Anticipating the one load the hardware cannot.
//!
//! `index[i]` walks in step and the hardware prefetcher has it; `table[…]` does
//! not — its next address is a value this iteration has not read, so the core stalls.
//!
//! ```text
//! for (i of 0..n) { total = total + table[index[i]]; }
//! ```
//!
//! Entry: `run`, every user function, in the post-check schedule after `auto_vectorize`,
//! so the loop shape it sees is the final one. Exit: a `HirExprKind::Prefetch` leaf at
//! the loop body's head ahead of each recognised gather, carrying the real access's
//! `HirLenSource` (`recognise` holds the shape, `declared` the locals around it).
//!
//! The outer index must be **scattered** — that is what makes the load
//! unpredictable; the inner one must be **affine** — that is what makes
//! anticipating it possible, since `j + D` is a shift the pass can re-materialise.
//!
//! Affine is not enough: the pass re-emits the index, so a gather is evaluated
//! three times per iteration counting the real access. `recognise::rematerialisable`
//! therefore asks separately, as a closed whitelist — literals, bindings, `self`
//! and pure arithmetic / casts over them; loads and calls are refused by default.
//!
//! What it emits is a **clamped, not guarded** lookahead:
//!
//! ```text
//! prefetch( table[ index[ ((j + D) as u64 < len(index) as u64) ? (j + D) : 0 ] ] );
//! ```
//!
//! `D` is `axle_common::limits::PREFETCH_DISTANCE`, a count of iterations.
//! **One comparison tests both ends, because it is unsigned**: read as `u64`, a
//! negative `j + D` is above `2^63`, so a single `<` against the length rejects a
//! lookahead that ran off either end. The request is made by **type**, not by stamp —
//! `scalar_signedness` re-derives `signedness` from `unified_ty` after every transform:
//! the two `as u64` reinterprets are what make the claim survive, and let the inner read
//! carry `BoundsCheckPolicy::Elided`.
//!
//! The minted `HirLenSource` is copied off the real access the hint shadows, and
//! off nothing else: `Unknown` is a **refusal**, not a cue to recover a length from
//! the declaring statement — a second answer to "how long is this buffer".
//!
//! The hint goes at `body.stmts[0]`, so it may only re-materialise what the body
//! reaches on its **own** path: `recognise::Scan` descends through straight-line
//! statements and operand-evaluating operators, and into nothing else — not an `if`,
//! a nested loop, a `try`, a `defer`, nor a ternary or short-circuit arm.
//!
//! Nothing here decides whether the hint fires: a hint pays above the host's
//! last-level cache and costs below it, and that cliff belongs to the machine
//! *running* the program. Codegen weighs it against `axle_runtime::host::llc`.
//!
//! Every refusal is filed as a `Subject::Prefetch` decision, one verdict per
//! `for … of` loop anchored on its iterable; a gather outside a loop files nothing.

mod declared;
mod recognise;
#[cfg(test)]
mod tests;

use axle_common::limits::PREFETCH_DISTANCE;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    refresh_subtree_ids, visitor, AccessBytes, ArithOp, BoundsCheckPolicy, CastKind, CmpOp,
    HirArithBinary, HirArrayLen, HirBlock, HirCastExpr, HirCmpBinary, HirConditional, HirExpr,
    HirExprKind, HirForPattern, HirIndexExpr, HirLenSource, HirProgram, HirStmt, HirStmtKind,
    HirType, IndexSignedness, LocalId, NodeBuilder, NodeIdAllocator, PassId, Reason,
    ScalarSignedness, Stamped,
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
    /// double the hint traffic for a second, unproven win.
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
        // One comparison, deliberately unsigned: read as `u64`, a negative
        // `j + D` sits above `2^63`, so a single `<` rejects a lookahead off
        // either end — where signed it would hand a negative index to an
        // `Elided` read. `as u64` is a `Reinterpret` `scalar_signedness` re-derives.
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
                // The clamp is the proof: the ternary yields a value the
                // unsigned compare placed below `len`, or `0` — in range
                // whenever `len > 0`. A program reaching `len == 0` next does an
                // out-of-range read that traps, so the hint only precedes the
                // fault. `Checked` would trap on the hint.
                check: Stamped::new(
                    BoundsCheckPolicy::Elided,
                    PassId::Lowering,
                    Reason::SynthesisedInBounds,
                ),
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
                check: Stamped::new(
                    BoundsCheckPolicy::Elided,
                    PassId::Lowering,
                    Reason::SynthesisedInBounds,
                ),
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
        let mut out = src.clone();
        refresh_subtree_ids(&mut out, self.ids);
        out
    }
}
