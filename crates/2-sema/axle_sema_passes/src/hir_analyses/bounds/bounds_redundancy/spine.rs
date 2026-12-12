//! The expression spine walk — recording (Build) / stamping (Stamp) each index
//! access along a node's unconditional, fixed-order spine.
//!
//! A sub-expression whose children are evaluated conditionally or out of order
//! (`&&` / `||` / `??` / ternary / `match` / call / block / allocation) is a
//! **barrier**: its inner accesses are left untouched, because the node's own
//! guard ordering is not the one they run under. They are therefore never
//! elided and never a cover for another access.
//!
//! Recorded accesses go onto the payload of the node currently being described;
//! the id they end up carrying is the one the builder mints for that payload, so
//! nothing here chooses a node number.

use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use crate::hir_analyses::bounds_redundancy::access::{affine_of, base_of};
use crate::hir_analyses::bounds_redundancy::scan::{Mode, Pending, Scan};

impl Scan<'_> {
    /// Walk the unconditional spine of `expr`, in codegen-evaluation order,
    /// recording (Build) or stamping (Stamp) each index access it reaches.
    pub(super) fn spine(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                self.spine(&mut i.receiver);
                self.spine(&mut i.idx);
                if let Some(verdict) = self.note_access(&i.receiver, &i.idx, i.check.value) {
                    i.set_check(verdict);
                }
            }
            HirExprKind::ArithBinary(b) => {
                self.spine(&mut b.lhs);
                self.spine(&mut b.rhs);
            }
            HirExprKind::CmpBinary(b) => {
                self.spine(&mut b.lhs);
                self.spine(&mut b.rhs);
            }
            HirExprKind::BitBinary(b) => {
                self.spine(&mut b.lhs);
                self.spine(&mut b.rhs);
            }
            HirExprKind::Unary(u) => self.spine(&mut u.operand),
            HirExprKind::Cast(c) => self.spine(&mut c.expr),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => self.spine(&mut f.receiver),
            HirExprKind::TupleAccess { base, .. } => self.spine(base),
            HirExprKind::Deref(inner) => self.spine(inner),
            // Codegen resolves the target place (its guard) before the value,
            // so the target access is recorded first — it dominates the value.
            HirExprKind::Assign(a) => {
                self.spine_lvalue(&mut a.target);
                self.spine(&mut a.value);
            }
            HirExprKind::Compound(c) => {
                self.spine_lvalue(&mut c.target);
                self.spine(&mut c.value);
            }
            HirExprKind::IncDec(d) => self.spine_lvalue(&mut d.target),
            // A barrier (see the module `//!`).
            _ => {}
        }
    }

    /// Walk the receiver / index of a write lvalue, recording (or stamping)
    /// the write's own guard. Non-index lvalues thread their receiver only.
    fn spine_lvalue(&mut self, lv: &mut HirLValue) {
        match lv {
            HirLValue::Index {
                receiver,
                idx,
                check,
                ..
            } => {
                self.spine(receiver);
                self.spine(idx);
                if let Some(verdict) = self.note_access(receiver, idx, check.value) {
                    lv.set_index_check(verdict);
                }
            }
            HirLValue::Field { receiver, .. } => self.spine(receiver),
            HirLValue::Deref(inner) => self.spine(inner),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }

    /// Record one index access onto the node being described (Build) or answer
    /// the elision of its guard when the elide set names its sequence number
    /// (Stamp), the verdict the caller writes through the access's door. Every
    /// index access advances the sequence counter in both phases, so the
    /// numbering stays aligned even for a non-trackable access.
    ///
    /// The verdict is not filed here: which access is elided, and why one is
    /// not, is decided in `super::compute_elide`, so hooking the walk would
    /// report nothing on the pass's common outcome — a function with no
    /// covering dominator, where the Stamp walk never runs.
    #[must_use]
    fn note_access(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: BoundsCheckPolicy,
    ) -> Option<Stamped<BoundsCheckPolicy>> {
        let verdict = match self.mode {
            Mode::Build => {
                let seq = self.access_ix;
                let checked = matches!(check, BoundsCheckPolicy::Checked);
                let recognised = base_of(receiver, self.written_locals, self.written_params)
                    .zip(affine_of(idx, self.written_locals));
                if let Some((base, (var, off))) = recognised {
                    self.cur.push(Pending {
                        seq,
                        base,
                        var,
                        off,
                        checked,
                        node_id: receiver.id,
                    });
                }
                None
            }
            Mode::Stamp => self.elide.contains(&self.access_ix).then_some(Stamped::new(
                BoundsCheckPolicy::Elided,
                PassId::BoundsRedundancy,
                Reason::DominatingGuard,
            )),
        };
        self.access_ix += 1;
        verdict
    }
}
