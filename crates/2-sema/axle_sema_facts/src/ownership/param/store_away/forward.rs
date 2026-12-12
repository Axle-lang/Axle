//! Where a call site sends the parameters it is handed: one forwarding edge
//! per argument position, or a retention on the spot when no body can be named.
//!
//! Entry: a resolved [`CallEdge`] and the site's arguments. Exit: `forwards`
//! gains an edge per parameter an argument carries, which the saturation in
//! [`super::build`] closes over; a parameter handed to an unnameable callee is
//! raised to [`Keep::Retained`] in `stored`.

use std::collections::BTreeSet;

use axle_hir::expr::HirExpr;

use crate::call::edge::CallEdge;

use super::{Forward, Keep, Scan};

impl Scan<'_> {
    /// Record a call site: its arguments reach `edge`'s callee, or every body
    /// a trait slot can run.
    ///
    /// The slot's bodies are a closed set, the arms of the `switch` the call
    /// lowers to, so the parameter inherits the join of what each implementer
    /// does with it. A slot whose set is not known whole is filed as it
    /// stands, which [`Self::note_forward`] reads as retained.
    pub(super) fn note_call(&mut self, edge: CallEdge, args: &[HirExpr]) {
        let bodies = if let CallEdge::TraitSlot {
            trait_id,
            method_index,
        } = edge
        {
            self.trait_rows.bodies(trait_id, method_index)
        } else {
            None
        };
        match bodies {
            Some(bodies) => {
                for body in bodies {
                    self.note_forward(CallEdge::Body(body), args, 0);
                }
            }
            None => self.note_forward(edge, args, 0),
        }
    }

    /// Record that this body hands its parameters to `edge`'s callee at the
    /// argument positions they reach.
    ///
    /// `self_offset` is 1 for a constructor reached through an allocation node
    /// (`args` are the value arguments; parameter 0 is the receiver), so argument
    /// `i` lands on parameter `i + 1`.
    ///
    /// **A site whose callee cannot be named marks its arguments retained on the
    /// spot** (a vtable slot, a function value, a cross-module import, a missed
    /// resolution): dropping the edge would leave the row `Nothing` and the caller
    /// would free a block the callee parked. Only [`CallEdge::Intrinsic`] is
    /// dropped, lowered inline. The rung is `Retained`, not `Sole`: a retention the
    /// caller must honour, not a transfer it may act on.
    pub(super) fn note_forward(&mut self, edge: CallEdge, args: &[HirExpr], self_offset: usize) {
        if matches!(edge, CallEdge::Intrinsic) {
            return;
        }
        let callee = edge.callee();
        for (i, a) in args.iter().enumerate() {
            let mut carried = BTreeSet::new();
            self.params_carried_by(a, &mut carried);
            for p in carried {
                match callee {
                    Some(callee) => self.forwards.push(Forward {
                        callee,
                        callee_param: i + self_offset,
                        ours: p,
                    }),
                    None => self.mark_stored(p, Keep::Retained),
                }
            }
        }
    }
}
