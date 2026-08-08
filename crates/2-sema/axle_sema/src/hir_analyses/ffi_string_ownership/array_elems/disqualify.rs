//! Which candidate arrays must keep their bare free — conditions 1, 2 and 3
//! of [`super`].
//!
//! Entry: the candidate set [`super`] built from condition 0 and the release
//! statements. Exit: the subset that is **not** the sole owner of its
//! payloads.
//!
//! # Deny by default, and why that is the whole design
//!
//! Every appearance of a candidate local disqualifies it **unless** it is one
//! of exactly three things:
//!
//! | Appearance | Verdict |
//! |---|---|
//! | receiver of an `arr[i]` **write in statement position** | fine — that is the store, whose value condition 1 checks and whose own value is discarded |
//! | receiver of `arr.length` | fine — a length read exposes neither the buffer nor a payload |
//! | `arr[i]` **read** as a direct argument of a parameter proven non-retaining | fine — the callee borrows the payload for the call |
//! | anything else | **disqualified** |
//!
//! The statement-position qualifier on the store is load-bearing. An
//! assignment is an expression, and its value is the pointer it just parked
//! in the slot — so `arr[i] = <producer>` written as a block's tail hands
//! that same payload to whatever consumes the block, while the slot is left
//! holding it too. `fn f() : string { let pool = malloc<string>(4);
//! pool[0] = I64::toString(n) }` is the whole shape: the scope-exit walk
//! frees the payload the caller was just handed. Only the store whose value
//! goes nowhere clears condition 1.
//!
//! That polarity is not a detail, it is the correctness argument. The first
//! version of this file asked the opposite question — it *enumerated the
//! positions that leak* (a return, a block tail, an escaping store, an
//! aggregate initialiser, a moved call argument) and let everything else
//! through. It failed open, and the proof was `arr.length` inside a loop
//! condition: the array kept its element walk not because a length read was
//! shown to be harmless, but because no rule ever looked at that position.
//! It happened to be harmless. Nothing in the design made it so, and a
//! future HIR variant holding a local would have slipped through in silence.
//!
//! Asking it this way round also *removes* the five special cases rather
//! than adding a sixth. `return arr[i]`, `obj.f = arr[i]`,
//! `other[j] = arr[i]`, `Struct { s: arr[i] }`, `let v : string = arr[i]`,
//! `spawn take(arr)`, `arr as ptr` — none of them are handled here by name.
//! They are all just element reads or bare appearances that are not in the
//! three-row table, so they disqualify by default.
//!
//! # Which way conservative runs
//!
//! Towards **leaking**. A disqualified array keeps the release
//! `drop_insertion` emitted, which frees the pointer buffer and abandons the
//! payloads — memory-safe. The failure this polarity is protecting against
//! is the other one: freeing a payload a `HashMap` has taken ownership of,
//! or that the caller's pool still points at.

use super::super::facts::OwnedStringFacts;
use super::super::produces_owned_string;
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirAssignExpr, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind, LocalId,
};
use std::collections::HashSet;

/// Every candidate that fails condition 1, 2 or 3.
pub(super) fn disqualified_arrays(
    f: &HirFunction,
    candidates: &HashSet<u32>,
    facts: &OwnedStringFacts,
) -> HashSet<u32> {
    let mut d = Disqualifier {
        candidates,
        facts,
        out: HashSet::new(),
    };
    walk_hir_function(&mut d, f);
    d.out
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<u32>,
    facts: &'a OwnedStringFacts,
    out: HashSet<u32>,
}

impl Disqualifier<'_> {
    fn is_candidate(&self, id: LocalId) -> bool {
        self.candidates.contains(&id.0)
    }

    /// `Some(index expression)` when `e` reads one element of a candidate.
    fn element_read<'e>(&self, e: &'e HirExpr) -> Option<&'e HirExpr> {
        let HirExprKind::Index(i) = &e.kind else {
            return None;
        };
        match i.receiver.kind {
            HirExprKind::Local(id) if self.is_candidate(id) => Some(&i.idx),
            _ => None,
        }
    }

    /// The candidate a bare `Local` names, if any.
    fn bare_candidate(&self, e: &HirExpr) -> Option<u32> {
        match e.kind {
            HirExprKind::Local(id) if self.is_candidate(id) => Some(id.0),
            _ => None,
        }
    }

    /// Walk an element-read argument the callee only borrows: the payload
    /// stays this array's, so only the index expression is examined (it may
    /// itself read another candidate — `a[b[0]]`).
    fn accept_borrowed_element(&mut self, idx: &HirExpr) {
        self.visit_expr(idx);
    }

    /// `Some((candidate, assign))` when `e` is a store into one of this
    /// array's slots.
    fn element_store<'e>(&self, e: &'e HirExpr) -> Option<(u32, &'e HirAssignExpr)> {
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &a.target else {
            return None;
        };
        self.bare_candidate(receiver).map(|id| (id, a))
    }

    /// Condition 1, on a store whose value goes nowhere else: the payload
    /// moved into the slot must be a fresh owner. The index and the value are
    /// still walked, so a candidate read inside either is still seen.
    fn note_discarded_store(&mut self, id: u32, a: &HirAssignExpr) {
        if !stores_fresh_owner(&a.value, self.facts) {
            self.out.insert(id);
        }
        if let HirLValue::Index { idx, .. } = &a.target {
            self.visit_expr(idx);
        }
        self.visit_expr(&a.value);
    }
}

impl HirVisit for Disqualifier<'_> {
    /// The release statement names the array, and that is not an exposure —
    /// it is the statement this pass exists to rewrite.
    ///
    /// Deny-by-default found this on its first run, which is the argument
    /// for the polarity: the previous allow-list never examined the drop
    /// statement, so it never had to have an opinion about it. Here the
    /// omission was immediate and total (every array disqualified itself),
    /// rather than a hole waiting for the right program.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::DropArray { ptr, .. } | HirStmtKind::FreeArray { ptr, .. }
                if self.bare_candidate(ptr).is_some() => {}
            // A store in **statement** position discards its own value, so the
            // payload it moves into the slot reaches nothing but the slot.
            // That is the only shape condition 1 clears; a store reaching the
            // expression walk below is in value position and hands the same
            // pointer to a second consumer.
            HirStmtKind::Expression(e) => match self.element_store(e) {
                Some((id, a)) => self.note_discarded_store(id, a),
                None => self.visit_expr(e),
            },
            _ => walk_hir_stmt(self, stmt),
        }
    }

    /// A write target `arr[i] = …` is the store, not an exposure: the
    /// receiver is skipped and the index still walked. Condition 1 (the
    /// stored value is a fresh owner) is checked on the `Assign` /
    /// `Compound` expression below.
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index { receiver, idx, .. } = lvalue {
            if self.bare_candidate(receiver).is_some() {
                self.visit_expr(idx);
                return;
            }
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A bare appearance of the array: an argument, a cast operand, an
        // aggregate field, a returned value, an alias — every route by which
        // the buffer itself leaves this scope, and every route a future HIR
        // variant might add.
        if let Some(id) = self.bare_candidate(expr) {
            self.out.insert(id);
            return;
        }
        // An element read in an unexamined position hands the payload
        // somewhere this walk cannot follow. The `Call` arm below is the one
        // place that can clear it.
        if let Some(idx) = self.element_read(expr) {
            if let HirExprKind::Index(i) = &expr.kind {
                if let HirExprKind::Local(id) = i.receiver.kind {
                    self.out.insert(id.0);
                }
            }
            self.visit_expr(idx);
            return;
        }
        match &expr.kind {
            // `arr.length` reads the header, never a payload and never the
            // buffer — the receiver is not descended into.
            HirExprKind::ArrayLen(l) if self.bare_candidate(&l.receiver).is_some() => {}
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    match self.element_read(arg) {
                        // The one cleared position: the callee's parameter is
                        // proven non-retaining, so it borrows the payload for
                        // the duration of the call. This is what keeps
                        // `arr[i].length`, a comparison, and `println(arr[i])`
                        // from disqualifying every real program — and it is
                        // the same `arg_is_moved` policy the scalar side
                        // applies, so a builtin never retains, a native
                        // shim's signature is its contract, and a method with
                        // a body is assumed to retain.
                        Some(idx) if !self.facts.arg_is_moved(&call.target, i) => {
                            self.accept_borrowed_element(idx)
                        }
                        _ => self.visit_expr(arg),
                    }
                }
            }
            // A store reached *here* sits in value position — a block tail, a
            // `return`, an operand — and an assignment's value is the very
            // pointer it just parked in the slot. Whatever consumes it is a
            // second owner of that payload, so the per-slot free would release
            // memory the consumer still holds: `fn f() : string { let pool =
            // malloc<string>(4); pool[0] = I64::toString(n) }` returns the
            // handle the scope-exit walk is about to free. The statement-position
            // store, the one whose value goes nowhere, is cleared in
            // `visit_stmt` — this arm is what is left over, and it disqualifies.
            //
            // A `Compound` (`arr[i] += s`) disqualifies for a nearer reason: it
            // *reads* the old payload before storing a new one, which is an
            // element read in an unexamined position however the result is used.
            HirExprKind::Assign(_) => {
                if let Some((id, _)) = self.element_store(expr) {
                    self.out.insert(id);
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Index { receiver, .. } = &c.target {
                    if let Some(id) = self.bare_candidate(receiver) {
                        self.out.insert(id);
                    }
                }
                walk_hir_expr(self, expr);
            }
            _ => walk_hir_expr(self, expr),
        }
    }
}

/// `true` when the stored value hands the slot a payload this array becomes
/// the sole owner of: a fresh producer, or a literal — whose `free` is a
/// documented no-op on the static length tag, so it costs nothing and
/// aliases nothing.
fn stores_fresh_owner(value: &HirExpr, facts: &OwnedStringFacts) -> bool {
    matches!(value.kind, HirExprKind::StringLiteral(_)) || produces_owned_string(value, facts)
}
