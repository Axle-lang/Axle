//! Completion of the `HirLenSource` stamp — where an indexed receiver's
//! element count comes from, resolved down to the single answer codegen emits.
//!
//! ## What it folds in, and why it beats the header
//!
//! Lowering stamps what the receiver *type* says ([`HirLenSource`]); this pass
//! folds in the count the **declaring local** carries (`new T[16]`,
//! `T[16](v)`), which beats the header load because a compile-time length lets
//! LLVM's SCEV drop the guard outright where a loaded one cannot. Codegen reads
//! the completed stamp at `mem/index/gep.rs` and `array_len`; the one writing is
//! here.
//!
//! ## The premise that makes a declared count sound
//!
//! A declared count is only the buffer's length while the local still names the
//! *first* buffer. The premise is that the body never re-binds the local: if it
//! does, the count belongs to the first buffer and only the header describes the
//! one being indexed, so the stamp is downgraded back to
//! [`HirLenSource::Header`] — never left as `Const`, and never widened to a
//! third "unknown" spelling. Dropping the count *and* downgrading are the two
//! halves of one soundness step, and the downgrade is the conservative
//! direction: a stale `Const` would let codegen elide a guard the real buffer
//! does not satisfy.
//!
//! Entry: every index node carries its lowering-time stamp. The declaring
//! count is read through the one door onto it,
//! [`axle_sema_facts::place::counts::BufferCounts`] and its
//! [`BufferCounts::len_source_of`], which answers [`BufferCount::Trusted`] for
//! a local the body never re-binds, for a `Param` whose one caller grants a
//! count at entry (`entry_buffer_counts`), and [`BufferCount::Rebound`] for
//! either one the body re-binds. Exit: a receiver that is a `Local` with a
//! declaring count, or a `Param` granted one, reads `Const(n)` when the count
//! is trusted and [`HirLenSource::Header`] when it was re-bound; every other
//! node keeps its lowering stamp.
//!
//! A `Param` receiver reads the same way when the one call into a split-off
//! function passes a buffer of known size
//! (`HirFunction::entry_buffer_counts`): the count is the argument's, true at
//! entry, and the door refuses it for a parameter the body re-binds.
//!
//! A vector `load` / `store` / `storeCompressed` addresses its buffer without an
//! index node, so its call carries the same answer in
//! `CallEffect::buffer_len` — a constant count or `Unknown`, since its lanes
//! are unchecked and a header read would guard nothing.
//!
//! [`Complete`] visits every `HirExprKind::Index` and every `HirLValue::Index`,
//! and completes the two lengths of a checked [`BulkBounds`] on an `ArrayCopy`
//! — a bulk copy stands for the guards of the loop it replaced. A receiver that
//! is neither a bare `Local` nor a `Param` — a field, an index, a call result —
//! has no binding to consult and keeps whatever its type said, so a `Header` or
//! `Unknown` stamp is passed through untouched. The pass runs over every user
//! function, carried and async bodies included, and files a `Decision` per
//! receiver so a surviving check can be traced to the premise that went
//! missing.
//!
//! The decision's `Reason` names which answer won — `DeclaringInitConstCount`
//! for a local's `Const`, `ParamGrantConstCount` for a parameter's,
//! `HeaderedBuffer` for `Header` — and its `Blocker` names the receiver whose
//! count could not be read.
//!
//! ## Frame-resident buffers
//!
//! A `new T[k]` the frame holds
//! ([`axle_hir::expr::HirNewArray::lives_in_frame`]) is never re-bound — the
//! premise `IndexOnlyLocals` carries — so its length is always `k`: its count
//! joins the table whether or not lowering stamped one, and `.length` on it is
//! completed the same way ([`FixedLengths`]). Together they leave no header
//! load for the slot, whose header is written at the allocation site.
//!
//! The door's re-binding answer guards both paths anyway, and `run` asserts in
//! debug builds that no frame-resident buffer reads as re-bound. A premise
//! break therefore reads as a header load in release builds and as a failed
//! assertion in a test build, never as the first buffer's count on the
//! second.
//!
//! ## Array literals
//!
//! A local declared by a literal (`let a = [1, 2, 3, 4]`) holds that many
//! elements for as long as it names the first buffer, under the same premise a
//! declaring count rests on: no builtin changes an array's length in place, so
//! only a re-binding (or an address taken, which may lead to one) can give the
//! local another buffer. Its count joins both tables, and a re-binding
//! downgrades it exactly as it downgrades a `new T[k]`.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{BulkBounds, HirLenSource};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::place::counts::{BufferCount, BufferCounts};

use super::declarations;

/// Entry point — complete the length-source stamp across every user function.
///
/// Skips nothing: the stamp is read by codegen for every body it emits, and a
/// carried / async body reaches codegen like any other.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let declared = DeclaredCounts::of(&f.body);
        let fixed = declared.fixed();

        // A frame-resident buffer's count is its initialiser's literal even when
        // lowering stamped none (a count that only became a literal after it),
        // and an array literal's is its element count.
        let counts = BufferCounts::with_declarations(
            &f.body,
            &f.locals,
            fixed.iter().map(|(local, count)| (*local, *count)),
        );
        // A frame-resident buffer is never re-bound: one that reads as re-bound
        // is a premise break, not a decision to make here.
        debug_assert!(
            declared
                .frame
                .keys()
                .all(|local| counts.count(*local) != Some(BufferCount::Rebound)),
            "a frame-resident buffer's count is its fixed length, yet the body re-binds it"
        );

        if counts.is_empty() {
            // Skipping is correct — no buffer here whose count this pass could
            // complete — but silence is the wrong report: "it never had a site" and
            // "it could not read a length" send a reader to different places.
            let fid = f.id;
            record(move || Decision {
                pass: "len_source",
                function: Some(fid),
                node: None,
                subject: Subject::BoundsCheck,
                outcome: Outcome::Declined(Blocker::ObligationNeverPosed),
                detail: "no local in this function carries a known element count".to_string(),
            });
            continue;
        }

        let mut pass = Complete { counts };
        pass.visit_block(&mut f.body);

        FixedLengths {
            fixed: &fixed,
            counts: &pass.counts,
        }
        .visit_block(&mut f.body);
    }
}

/// The element counts a body's declarations fix: a `new T[k]` the frame holds,
/// with its `k`, and an array literal, with its element count.
#[derive(Default)]
struct DeclaredCounts {
    /// The frame-resident buffers, which the body never re-binds.
    frame: HashMap<LocalId, u64>,
    /// The array literals, which a re-binding takes away from their count.
    literal: HashMap<LocalId, u64>,
}

impl DeclaredCounts {
    fn of(body: &HirBlock) -> Self {
        let mut found = Self::default();
        declarations::for_each_declaration(body, |decl| found.note(decl));
        found
    }

    /// Records the counts `decl` fixes for the local it binds.
    fn note(&mut self, decl: &HirVariableDecl) {
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        if let HirExprKind::NewArray(buffer) = &init.kind {
            if let Some(count) = buffer.frame_slots() {
                self.frame.insert(decl.local, count);
            }
        }
        if let Some(count) = init.array_literal_len() {
            self.literal.insert(decl.local, count);
        }
    }

    /// Every count a declaration fixes, whichever kind declared it.
    fn fixed(&self) -> HashMap<LocalId, u64> {
        self.frame
            .iter()
            .chain(&self.literal)
            .map(|(local, count)| (*local, *count))
            .collect()
    }
}

/// States the length of `.length` on a buffer whose declaration fixes it as
/// that constant.
///
/// [`Complete`] reaches only the receivers of an element access, and a
/// `.length` is typed `Header` at lowering. A header read of a frame slot is not
/// safe to leave: the slot is shared by every iteration of an enclosing loop and
/// its header is rewritten at the allocation site on every
/// iteration, so a header load is ordered against a store that runs again. A
/// constant length leaves no header load to order, for a literal as well.
///
/// A re-bound local keeps the header: the count belongs to the buffer it
/// declared. The same premise [`Complete::buffer_len`] reads.
struct FixedLengths<'a> {
    /// The locals whose declaration itself fixes the count.
    fixed: &'a HashMap<LocalId, u64>,
    counts: &'a BufferCounts,
}

impl HirVisitMut for FixedLengths<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::ArrayLen(len) = &mut expr.kind {
            if let HirExprKind::Local(id) = &len.receiver.kind {
                if self.fixed.contains_key(id) {
                    if let Some(BufferCount::Trusted(count)) = self.counts.count(*id) {
                        len.set_len_source(HirLenSource::Const(count));
                    }
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Per-function state: what the body may conclude about each declaring local's
/// element count — a length, or merely its first buffer's size.
struct Complete {
    counts: BufferCounts,
}

impl Complete {
    /// What a bare `Local` buffer receiver's length is, or `None` when the
    /// receiver is not one — a field / index / call receiver has no declaring
    /// local to consult and keeps whatever its type said.
    fn buffer_len(&self, receiver: &HirExpr) -> Option<HirLenSource> {
        let HirExprKind::Local(id) = &receiver.kind else {
            return None;
        };
        // Re-bound: the count belongs to the *first* buffer, so only the header
        // still tells the truth about this one.
        Some(match self.counts.count(*id)? {
            BufferCount::Trusted(n) => HirLenSource::Const(n),
            BufferCount::Rebound => HirLenSource::Header,
        })
    }

    /// Overwrite the stamp with what the declaring local proves. A constant
    /// wins over [`HirLenSource::Header`] deliberately — the two describe the
    /// same buffer and the constant is the more precise description — but only
    /// where the binding is single-assignment.
    ///
    /// The `detail` a reader sees and the `Reason` / `Blocker` a query matches
    /// are read off one match, so the two cannot name different answers.
    fn complete(&self, receiver: &HirExpr) -> Option<HirLenSource> {
        // Every bounds proof downstream rests on this answer, so a reader
        // chasing a surviving check needs to know whether the length was the
        // premise that went missing — a runtime header proves nothing about a
        // constant index, and the refusal says which of the two it is.
        let found = self.buffer_len(receiver);
        let node = receiver.id;
        let (detail, outcome) = match &found {
            Some(HirLenSource::Const(n)) => match receiver.reads_param() {
                Some(_) => (
                    format!("the one call into this function passes {n} elements"),
                    Outcome::Applied(Reason::ParamGrantConstCount),
                ),
                None => (
                    format!("the declaring initialiser fixes the count at {n}"),
                    Outcome::Applied(Reason::DeclaringInitConstCount),
                ),
            },
            Some(HirLenSource::Header) => (
                "the count comes from the buffer header".to_string(),
                Outcome::Applied(Reason::HeaderedBuffer),
            ),
            Some(HirLenSource::Unknown) => (
                "no length source is known for this receiver".to_string(),
                Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
            ),
            None => (
                "no declaring initialiser gives this receiver a count".to_string(),
                Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
            ),
        };
        record(move || Decision {
            pass: "len_source",
            function: None,
            node: Some(node),
            subject: Subject::BoundsCheck,
            outcome,
            detail,
        });
        found
    }
}

impl HirVisitMut for Complete {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(i) = &mut expr.kind {
            if let Some(found) = self.complete(&i.receiver) {
                i.set_len_source(found);
            }
        }

        if let HirExprKind::Call(call) = &mut expr.kind {
            if let HirCallTarget::VectorBuiltin { op, .. } = &call.target {
                if op.addresses_buffer() {
                    // The door keeps a constant alone: the lanes are unchecked,
                    // so a header answer would guard nothing.
                    let stamped = call.args.first().map(|buffer| self.buffer_len(buffer));

                    if let Some(len) = stamped {
                        call.effect
                            .set_buffer_len(len.unwrap_or(HirLenSource::Unknown));
                    }
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        let found = match lvalue {
            HirLValue::Index { receiver, .. } => self.complete(receiver),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        };

        if let Some(found) = found {
            lvalue.set_index_len_source(found);
        }

        walk_hir_lvalue_mut(self, lvalue);
    }

    /// A checked bulk copy stands for the guards of the loop it replaced, so
    /// its two lengths are completed by the rule those guards' were.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::ArrayCopy(copy) = &mut stmt.kind {
            if let BulkBounds::Checked { .. } = copy.bounds {
                if let Some(found) = self.complete(&copy.dst) {
                    copy.bounds.set_dst_len(found);
                }

                if let Some(found) = self.complete(&copy.src) {
                    copy.bounds.set_src_len(found);
                }
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

#[cfg(test)]
mod tests;
