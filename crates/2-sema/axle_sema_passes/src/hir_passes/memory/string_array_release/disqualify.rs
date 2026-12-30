//! Which candidate arrays must keep their bare free: conditions 1, 2 and 3 of
//! [`super`].
//!
//! ```text
//!  an appearance of `arr`, or of a payload (`arr[i]`, a name bound to one)
//!       │
//!       ├── used where it lies and dropped ──► look_at     cleared
//!       ├── given a second name             ──► followed   judged at each use of the name
//!       └── anywhere else                   ──► visit_expr disqualified
//! ```
//!
//! | Appearance | Verdict |
//! |---|---|
//! | `arr[i] = v;` as a statement, `let arr = [v]` | the store: `v` must be a fresh owner |
//! | `arr.length` | cleared, it exposes neither the buffer nor a payload |
//! | `f(arr[i])`, the parameter proven not to keep it | cleared, lent for the call |
//! | `"x" + arr[i]`, `"${arr[i]}"` | cleared, the bytes are copied into a new string |
//! | `arr[i] == s`, `match arr[i] { "a" => … }` | cleared, compared and dropped |
//! | `let k = arr[i]`, or a pattern that binds the payload | a second name, never a second owner |
//! | anything else | disqualified |
//!
//! The store must be a statement: an assignment is an expression whose value is the
//! pointer just put in the slot. As a block's tail, `pool[0] = I64::toString(n)` hands
//! the caller the payload the scope-exit walk then frees.
//!
//! # Deny by default
//!
//! A list of the positions that leak (a return, an escaping store, a moved argument)
//! fails open at each one nobody thought about. Here they are all refused without being
//! named: `return arr[i]`, `obj.f = arr[i]`, `Struct { s: arr[i] }`, `spawn take(arr)`.
//!
//! It errs towards leaking: a disqualified array frees its buffer and abandons the
//! payloads. The failure it guards against is freeing one a `HashMap` owns.
//!
//! Entry: the candidates [`super`] built from condition 0 and the release statements.
//! Exit: the ones that are not the sole owner of their payloads.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirAssignExpr, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_match_arm, walk_hir_stmt, HirVisit,
};

use crate::hir_analyses::ffi_string_ownership::{produces_owned_string, OwnedStringFacts};

/// Every candidate that fails condition 1, 2 or 3.
pub(super) fn disqualified_arrays(
    f: &HirFunction,
    candidates: &HashSet<LocalId>,
    facts: &OwnedStringFacts,
) -> HashSet<LocalId> {
    let mut walk = Disqualifier {
        candidates,
        facts,
        disqualified: HashSet::new(),
        payload_names: HashMap::new(),
    };
    walk_hir_function(&mut walk, f);
    walk.disqualified
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<LocalId>,
    facts: &'a OwnedStringFacts,
    disqualified: HashSet<LocalId>,
    /// The locals bound to a payload (`let k = arr[i]`), with the array it lies in.
    /// Each use of `k` is judged as the same use of `arr[i]` is.
    payload_names: HashMap<LocalId, LocalId>,
}

impl Disqualifier<'_> {
    /// The candidate `e` names whole, if any.
    fn bare_candidate(&self, e: &HirExpr) -> Option<LocalId> {
        let named = e.reads_local()?;
        self.candidates.contains(&named).then_some(named)
    }

    /// The candidate one of whose payloads `e` names: `arr[i]`, or a local bound to it.
    fn array_of_payload(&self, e: &HirExpr) -> Option<LocalId> {
        if let HirExprKind::Index(read) = &e.kind {
            return self.bare_candidate(&read.receiver);
        }
        self.payload_names.get(&e.reads_local()?).copied()
    }

    /// Visit `value` where it is used and dropped. A payload stays its array's, so only
    /// the index that reaches it is examined: it may read another one (`a[at[b[0]]]`).
    fn look_at(&mut self, value: &HirExpr) {
        if self.array_of_payload(value).is_none() {
            self.visit_expr(value);
            return;
        }
        if let HirExprKind::Index(read) = &value.kind {
            self.visit_expr(&read.idx);
        }
    }

    /// `let name = init`: a payload gets a second name, and what it is used for decides.
    /// The elements of a literal are stores into the array it is given to.
    fn visit_binding(&mut self, name: LocalId, init: &HirExpr) {
        if self.candidates.contains(&name) {
            let elements = init.elements_of_a_new_buffer().unwrap_or_default();
            if !elements
                .iter()
                .all(|stored| stores_fresh_owner(stored, self.facts))
            {
                self.disqualified.insert(name);
            }
        }
        match self.array_of_payload(init) {
            Some(array) => {
                self.payload_names.insert(name, array);
                self.look_at(init);
            }
            None => self.visit_expr(init),
        }
    }

    /// The parameter proven not to keep its argument borrows it for the call. The policy
    /// is the one a lone `string` local is judged by.
    fn visit_call(&mut self, call: &HirCallExpr) {
        for (position, arg) in call.args.iter().enumerate() {
            match self.facts.moves_string_into_callee(&call.target, position) {
                true => self.visit_expr(arg),
                false => self.look_at(arg),
            }
        }
    }

    /// `match arr[i] { "a" => …, other => … }` compares the payload; `other` names it.
    fn visit_match(&mut self, asked: &HirMatch) {
        if let Some(array) = self.array_of_payload(&asked.scrutinee) {
            let binders = asked.arms.iter().flat_map(|arm| arm.pattern.bound_locals());
            self.payload_names.extend(binders.map(|name| (name, array)));
        }
        self.look_at(&asked.scrutinee);
        for arm in &asked.arms {
            walk_hir_match_arm(self, arm);
        }
    }

    /// The array a store into one of its slots writes, when `target` is one.
    fn array_written(&self, target: &HirLValue) -> Option<LocalId> {
        match target {
            HirLValue::Index { receiver, .. } => self.bare_candidate(receiver),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => None,
        }
    }

    /// The store `e` is into a slot of a candidate, with that candidate.
    fn slot_store<'e>(&self, e: &'e HirExpr) -> Option<(LocalId, &'e HirAssignExpr)> {
        let HirExprKind::Assign(store) = &e.kind else {
            return None;
        };
        let array = self.array_written(&store.target)?;
        Some((array, store))
    }

    /// Condition 1, on a store whose own value goes nowhere: the payload moved into the
    /// slot must be a fresh owner.
    fn visit_store_statement(&mut self, array: LocalId, store: &HirAssignExpr) {
        if !stores_fresh_owner(&store.value, self.facts) {
            self.disqualified.insert(array);
        }
        self.visit_lvalue(&store.target);
        self.visit_expr(&store.value);
    }
}

impl HirVisit for Disqualifier<'_> {
    /// The release statement names its array and exposes nothing: it is the one this
    /// pass rewrites.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::DropArray { ptr, .. } | HirStmtKind::FreeArray { ptr, .. }
                if self.bare_candidate(ptr).is_some() => {}
            HirStmtKind::Expression(e) => match self.slot_store(e) {
                Some((array, store)) => self.visit_store_statement(array, store),
                None => self.visit_expr(e),
            },
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.visit_binding(decl.local, init);
                }
            }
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

    /// The target of a store names its array without exposing it. A payload's name given
    /// another value stands for one this walk never examined.
    fn visit_lvalue(&mut self, target: &HirLValue) {
        match target {
            HirLValue::Index { idx, .. } if self.array_written(target).is_some() => {
                self.visit_expr(idx);
            }
            HirLValue::Local(name) => {
                self.disqualified.extend(self.payload_names.get(name));
            }
            HirLValue::Index { .. }
            | HirLValue::Field { .. }
            | HirLValue::Param(_)
            | HirLValue::Deref(_)
            | HirLValue::Error => walk_hir_lvalue(self, target),
        }
    }

    /// Visit `expr` where nothing says what becomes of it.
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(array) = self.bare_candidate(expr) {
            self.disqualified.insert(array);
            return;
        }
        if let Some(array) = self.array_of_payload(expr) {
            self.disqualified.insert(array);
            self.look_at(expr);
            return;
        }
        match &expr.kind {
            HirExprKind::ArrayLen(read) if self.bare_candidate(&read.receiver).is_some() => {}
            HirExprKind::Call(call) => self.visit_call(call),
            HirExprKind::CmpBinary(compared) => {
                self.look_at(&compared.lhs);
                self.look_at(&compared.rhs);
            }
            HirExprKind::StringConcat { parts } => {
                for part in parts {
                    self.look_at(part);
                }
            }
            HirExprKind::Match(asked) => self.visit_match(asked),
            // Somebody consumes the value of this store: the pointer it put in the slot.
            HirExprKind::Assign(store) => {
                self.disqualified.extend(self.array_written(&store.target));
                walk_hir_expr(self, expr);
            }
            // `arr[i] += s` reads the payload it replaces.
            HirExprKind::Compound(update) => {
                self.disqualified.extend(self.array_written(&update.target));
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
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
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

/// `true` when the slot becomes the only owner of `value`: a fresh producer, or a literal,
/// whose free does nothing.
fn stores_fresh_owner(value: &HirExpr, facts: &OwnedStringFacts) -> bool {
    matches!(value.kind, HirExprKind::StringLiteral(_)) || produces_owned_string(value, facts)
}
