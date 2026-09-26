//! Completion of the `HirLenSource` stamp — where an indexed receiver's
//! element count comes from, resolved down to the single answer codegen emits.
//!
//! # Pipeline role
//!
//! Lowering ([`crate::hir_builder::bounds::check_index_access`]) stamps what the
//! receiver *type* says at the one point it still says it: a static `T[N]` is
//! [`HirLenSource::Const`], a dynamic `T[]` is [`HirLenSource::Header`],
//! anything else is [`HirLenSource::Unknown`]. That is not yet the whole
//! answer, because a heap buffer allocated with a constant count
//! (`malloc<T>(16)`, `T[16](v)`) carries its count on the **declaring local**
//! ([`axle_hir::HirLocal::static_buf_count`]), not on its type — and that count
//! beats the header load, because a compile-time length lets LLVM's SCEV drop
//! the guard outright where a loaded one cannot.
//!
//! This pass folds that second source in, so the field carries the *final*
//! decision rather than a partial one — and the completion is **two-way**,
//! because a count is only a length while the binding is single-assignment.
//! `static_buf_count` is stamped from the declaring initialiser and nothing
//! invalidates it, so a local re-bound to a different buffer still carries the
//! first one's count. Trusting that is not conservative in the direction it
//! looks: a re-binding may *shrink*, and the stale count is then larger than
//! the real length — exactly the direction that un-guards an overrun.
//!
//! But dropping the count is not enough either, and that is the trap this pass
//! exists to avoid. Such a buffer types as `HeapOwned<T>`, not `T[]`, so its
//! receiver carries no `Array` marker and the lowering stamp is `Unknown` —
//! with the count gone there would be **no length at all**, and an access that
//! emits no guard is worse than one guarded against a stale bound. So a
//! re-bound one is downgraded to [`HirLenSource::Header`]: the true runtime
//! length, paid for with a load. Codegen then reads one enum instead of
//! re-deriving a four-way choice from `receiver.ty` plus a locals lookup — the
//! shape decision moves to sema, where it belongs (CONV-001).
//!
//! # The premise the downgrade rests on, and where it is kept
//!
//! `Header` is a claim that the buffer *has* one, and this pass cannot check it:
//! it sees a `LocalId` and a count, not an allocation tier. The claim holds
//! because of a rule in another pass. `static_buf_count` is stamped for two
//! initialiser shapes — `malloc<T>(N)`, which always carries the header, and
//! `T[N](v)`, which does not always. An `ArrayRepeat` initialising a **dynamic
//! `T[]` slot** is marked `headered`, and `alloc_routing::decide_array_repeat`
//! routes every `headered` repeat to the libc heap and never to `StackAlloca`.
//! A slot that can be re-bound at all is a dynamic one, so every local this pass
//! downgrades is header-carrying.
//!
//! The dependency is worth stating because of how it would fail. Nothing here
//! would change if the stack tier became reachable for a re-bindable repeat;
//! the stamp would stay `Header` and codegen would read eight bytes below an
//! alloca — a frame slot — as the element count, and compare the index against
//! whatever it held. `test_decide_array_repeat_headered_forces_libc_malloc_not_stack`
//! is the mechanical guard, and
//! `tests/samples/compile_pass/optimize/rebound_repeat_buffer_reads_its_header.axle`
//! runs the shape end to end.
//!
//! # Entry / exit invariants
//!
//! Entry: every index node carries its lowering-time stamp, and
//! [`axle_hir::HirLocal::static_buf_count`] still holds the *raw* declaring
//! count — `buf_count` has not run and must not run first, because it clears
//! exactly the field this pass reads. The two are ordered
//! `len_source` → `buf_count` in [`crate::hir_analyses::schedule`] for that
//! reason: this pass needs the count to tell `Const` from `Header`, and
//! `buf_count` then removes the stale ones for the consumers that read the
//! field directly.
//!
//! Exit: a node whose receiver is a `Local` with a declaring count reads
//! `Const(n)` when the body never re-binds that local, and `Header` when it
//! does — the count then belongs to the *first* buffer, and only the header
//! describes the one being indexed. Every other node keeps its lowering stamp.
//! The decision is two-way but never lossy: a receiver that had no length does
//! not gain one, and a receiver that had one never falls to `Unknown` (which
//! would emit no guard at all), so an access ends either more precise or with
//! the true runtime length — never with a guard it was owed removed.

use std::collections::{HashMap, HashSet};

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    BulkBounds, HirExpr, HirExprKind, HirLValue, HirLenSource, HirProgram, HirStmt, HirStmtKind,
    LocalId, Reason,
};

use axle_hir_facts::place::writes::written_locals;

/// Entry point — complete the length-source stamp across every user function.
///
/// Skips nothing: the stamp is read by codegen for every body it emits, and a
/// carried / async body reaches codegen like any other.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        let buf_counts: HashMap<LocalId, u64> = f
            .locals
            .iter()
            .filter_map(|l| l.static_buf_count.map(|n| (l.id, n)))
            .collect();
        if buf_counts.is_empty() {
            // Skipping the function outright is correct — there is no buffer
            // here whose count this pass could complete — but silence is the
            // wrong report. "It never had a site" and "it looked at your access
            // and could not read a length" send a reader to different places,
            // and only the first is answered by writing the array as a local
            // with a known count.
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
        let mut pass = Complete {
            buf_counts,
            rebound: written_locals(&f.body),
        };
        pass.visit_block(&mut f.body);
    }
}

/// Per-function state: the const element count sema stamped on each declaring
/// local, and whether the body ever re-binds that local — the two facts that
/// together decide whether the count is a length or merely a buffer's first
/// size.
struct Complete {
    buf_counts: HashMap<LocalId, u64>,
    rebound: HashSet<u32>,
}

impl Complete {
    /// What a bare `Local` buffer receiver's length is, or `None` when the
    /// receiver is not one — a field / index / call receiver has no declaring
    /// local to consult and keeps whatever its type said.
    fn buffer_len(&self, receiver: &HirExpr) -> Option<HirLenSource> {
        let HirExprKind::Local(id) = &receiver.kind else {
            return None;
        };
        let n = self.buf_counts.get(id).copied()?;
        // Re-bound: the count belongs to the *first* buffer, so only the header
        // still tells the truth about this one.
        Some(if self.rebound.contains(&id.0) {
            HirLenSource::Header
        } else {
            HirLenSource::Const(n)
        })
    }

    /// Overwrite the stamp with what the declaring local proves. A constant
    /// wins over [`HirLenSource::Header`] deliberately — the two describe the
    /// same buffer and the constant is the more precise description — but only
    /// where the binding is single-assignment.
    fn complete(&self, receiver: &HirExpr, len_source: &mut HirLenSource) {
        // Every bounds proof downstream rests on this answer, so a reader
        // chasing a surviving check needs to know whether the length was the
        // premise that went missing — a runtime header proves nothing about a
        // constant index, and the refusal says which of the two it is.
        let found = self.buffer_len(receiver);
        let node = receiver.id;
        let detail = match &found {
            Some(f) => format!("{f:?}"),
            None => "no declaring initialiser gives this receiver a count".to_string(),
        };
        let outcome = match &found {
            Some(HirLenSource::Const(_)) => Outcome::Applied(Reason::DeclaringInitConstCount),
            Some(_) => Outcome::Applied(Reason::HeaderedBuffer),
            None => Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
        };
        record(move || Decision {
            pass: "len_source",
            function: None,
            node: Some(node),
            subject: Subject::BoundsCheck,
            outcome,
            detail,
        });
        if let Some(found) = found {
            *len_source = found;
        }
    }
}

impl HirVisitMut for Complete {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(i) = &mut expr.kind {
            self.complete(&i.receiver, &mut i.len_source);
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index {
            receiver,
            idx: _,
            check: _,
            idx_signedness: _,
            len_source,
            ..
        } = lvalue
        {
            self.complete(receiver, len_source);
        }
        walk_hir_lvalue_mut(self, lvalue);
    }

    /// A checked bulk copy stands for the guards of the loop it replaced, so
    /// its two lengths are completed by the rule those guards' were.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::ArrayCopy(copy) = &mut stmt.kind {
            if let BulkBounds::Checked { dst_len, src_len } = &mut copy.bounds {
                self.complete(&copy.dst, dst_len);
                self.complete(&copy.src, src_len);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

#[cfg(test)]
mod tests;
