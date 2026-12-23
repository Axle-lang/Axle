//! Which candidate arrays must keep their bare free — conditions 1, 2 and 3 of
//! [`super`].
//!
//! Entry: the candidate set [`super`] built from condition 0 and the release
//! statements. Exit: the subset that is **not** the sole owner of its payloads.
//!
//! # Deny by default, and why that is the whole design
//!
//! Every appearance of a candidate local disqualifies it **unless** it is one of
//! exactly three things:
//!
//! | Appearance | Verdict |
//! |---|---|
//! | receiver of an `arr[i]` **write in statement position** | fine — the store, whose value condition 1 checks and whose own value is discarded |
//! | receiver of `arr.length` | fine — exposes neither the buffer nor a payload |
//! | `arr[i]` **read** as a direct argument of a parameter proven non-retaining | fine — the callee borrows the payload for the call |
//! | `let k = arr[i]`, then `k` in one of those positions | fine — a second *name*, not a second owner |
//! | anything else | **disqualified** |
//!
//! The statement-position qualifier is load-bearing: an assignment is an expression
//! whose value is the pointer just parked in the slot, so `arr[i] = <producer>` as
//! a block's tail hands that payload to whatever consumes the block while the slot
//! keeps it too. `fn f() : string { let pool = new string[4];
//! pool[0] = I64::toString(n) }` is the shape: the scope-exit walk frees the payload
//! the caller was just handed. Only a store whose value goes nowhere clears it.
//!
//! # The laundering row, and why it is not a fourth special case
//!
//! `let k : string = arr[i]; f(k)` gives the payload a second name, not a second
//! owner: `k`'s initialiser is an element read, not an owned producer, so the
//! scalar half never makes `k` a candidate and no release is emitted for it. `k` is
//! tracked as an **alias** of the payload and every appearance goes through the
//! same three rows — the alias does not widen what is allowed, it only stops the
//! indirection from hiding it. An assignment to `k` disqualifies outright, the name
//! then standing for a payload this walk never examined.
//!
//! The polarity is the correctness argument, not a detail: an allow-list — enumerate
//! the leaking positions (a return, a block tail, an escaping store, an aggregate
//! initialiser, a moved call argument) and let the rest through — fails open at
//! every position nobody thought about. `arr.length` in a loop condition keeps its
//! element walk not because a length read was shown harmless, but because no rule
//! looked, and a new HIR variant holding a local would slip through in silence.
//! Asking it this way round also removes the special cases: `return arr[i]`,
//! `obj.f = arr[i]`, `other[j] = arr[i]`, `Struct { s: arr[i] }`,
//! `let v : string = arr[i]`, `spawn take(arr)`, `arr as ptr` all disqualify by
//! default, none handled by name.
//!
//! # Which way conservative runs
//!
//! Towards **leaking**: a disqualified array keeps the release `drop_insertion`
//! emitted, which frees the pointer buffer and abandons the payloads — memory-safe.
//! The failure protected against is the other one: freeing a payload a `HashMap`
//! owns, or that the caller's pool still points at.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};

use crate::hir_analyses::ffi_string_ownership::{produces_owned_string, OwnedStringFacts};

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
        elem_alias: HashMap::new(),
    };
    walk_hir_function(&mut d, f);
    d.out
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<u32>,
    facts: &'a OwnedStringFacts,
    out: HashSet<u32>,
    /// Locals bound to a candidate's element read (`let k = arr[i]`) → the
    /// array they name a payload of. A second name, never a second owner: see
    /// the laundering section of the module doc for why every appearance of the
    /// alias is then judged by the same rows as `arr[i]` itself.
    elem_alias: HashMap<u32, u32>,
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
        let HirExprKind::Local(id) = i.receiver.kind else {
            return None;
        };
        self.is_candidate(id).then_some(&i.idx)
    }

    /// The candidate a bare `Local` names, if any.
    fn bare_candidate(&self, e: &HirExpr) -> Option<u32> {
        let HirExprKind::Local(id) = e.kind else {
            return None;
        };
        self.is_candidate(id).then_some(id.0)
    }

    /// The candidate whose element `e` reads, if any — the receiver of an
    /// `arr[i]` read rather than its index.
    fn element_read_array(&self, e: &HirExpr) -> Option<u32> {
        let HirExprKind::Index(i) = &e.kind else {
            return None;
        };
        self.bare_candidate(&i.receiver)
    }

    /// The candidate a bare `Local` names a *payload* of, through a laundering
    /// binding registered by [`HirVisit::visit_stmt`].
    fn alias_array(&self, e: &HirExpr) -> Option<u32> {
        let HirExprKind::Local(id) = e.kind else {
            return None;
        };
        self.elem_alias.get(&id.0).copied()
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
    /// it is the statement this pass exists to rewrite, so deny-by-default
    /// needs an explicit clearing here. The cost of forgetting it is the whole
    /// pass: every array disqualifies itself at once, which is how the polarity
    /// makes an omission loud rather than leaving a hole for the right program.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::DropArray { ptr, .. } | HirStmtKind::FreeArray { ptr, .. }
                if self.bare_candidate(ptr).is_some() => {}
            // A statement-position store discards its own value, so the payload
            // reaches nothing but the slot — the one shape condition 1 clears.
            HirStmtKind::Expression(e) => match self.element_store(e) {
                Some((id, a)) => self.note_discarded_store(id, a),
                None => self.visit_expr(e),
            },
            // `let k = arr[i]` — register the payload's second name and examine
            // only the index. The binding itself is not an exposure; what `k`
            // is then *used for* is, and every such use goes through the same
            // rows as `arr[i]` would (module doc, laundering section).
            HirStmtKind::VariableDecl(d) => match d.init.as_ref() {
                Some(init) => match self.element_read_array(init) {
                    Some(arr) => {
                        self.elem_alias.insert(d.local.0, arr);
                        if let HirExprKind::Index(i) = &init.kind {
                            self.visit_expr(&i.idx);
                        }
                    }
                    None => walk_hir_stmt(self, stmt),
                },
                None => walk_hir_stmt(self, stmt),
            },
            HirStmtKind::DropArray { .. }
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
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
        // Re-binding a laundering alias makes the name stand for a payload this walk
        // never examined, so the array it aliased loses its element walk. Checked on the
        // **lvalue**, not per assignment form, so `Assign`, `Compound` and any later form
        // are covered by construction — positions, not spellings.
        if let HirLValue::Local(id) = lvalue {
            if let Some(arr) = self.elem_alias.get(&id.0).copied() {
                self.out.insert(arr);
            }
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // The buffer itself leaving the scope, by whichever form of bare
        // appearance — argument, cast operand, field, returned value. Only the
        // arms below, which look *inside* the array, can clear it.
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
        // Same verdict for the payload's second name: a laundering alias in an
        // unexamined position is the element read it stands for.
        if let Some(arr) = self.alias_array(expr) {
            self.out.insert(arr);
            return;
        }
        match &expr.kind {
            // `arr.length` reads the header, never a payload and never the
            // buffer — the receiver is not descended into.
            HirExprKind::ArrayLen(l) if self.bare_candidate(&l.receiver).is_some() => {}
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    match self.element_read(arg) {
                        // The one cleared position: the callee's parameter is proven
                        // non-retaining, so it borrows the payload for the call — keeping
                        // `arr[i].length`, a comparison and `println(arr[i])` from
                        // disqualifying. Same `moves_string_into_callee` policy as the scalar side.
                        Some(idx) if !self.facts.moves_string_into_callee(&call.target, i) => {
                            self.accept_borrowed_element(idx)
                        }
                        // The payload's second name in the same cleared
                        // position: `let k = arr[i]; f(k)` borrows exactly what
                        // `f(arr[i])` borrows. Nothing to descend into — an
                        // alias carries no index expression of its own.
                        None if self.alias_array(arg).is_some()
                            && !self.facts.moves_string_into_callee(&call.target, i) => {}
                        _ => self.visit_expr(arg),
                    }
                }
            }
            // A store whose value someone else consumes — the module doc's
            // block-tail shape. The statement-position store, whose value goes
            // nowhere, was cleared in `visit_stmt`; this arm is what is left
            // over, and it disqualifies.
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
            HirExprKind::ArrayLen(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => walk_hir_expr(self, expr),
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
