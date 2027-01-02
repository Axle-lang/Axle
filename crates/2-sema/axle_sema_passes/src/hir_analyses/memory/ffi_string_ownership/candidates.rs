//! Candidate discovery: which names are given a buffer this scope freshly owns, at their
//! declaration or by the one store that fills them, before any disqualifier runs.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::super::launch_result::AwaitedValues;
use super::facts::OwnedStringFacts;

/// The locals of one body that own the buffer of a producer, before any is disqualified.
pub(super) struct OwningNames {
    /// Declared `let x : String = <owning producer>` ([`produces_owned_string`]).
    pub(super) from_the_start: HashSet<LocalId>,
    /// Declared without a value, which frees nothing, and given one by a single store.
    pub(super) filled_later: HashSet<LocalId>,
}

impl OwningNames {
    pub(super) fn all(&self) -> HashSet<LocalId> {
        self.from_the_start
            .union(&self.filled_later)
            .copied()
            .collect()
    }
}

/// The locals of `f` a producer hands its buffer to.
pub(super) fn collect_candidates(f: &HirFunction, facts: &OwnedStringFacts) -> OwningNames {
    let mut candidates = Candidates {
        sources: StringSources {
            facts,
            awaited: AwaitedValues::of(f, facts.result_proofs()),
        },
        from_the_start: HashSet::new(),
        empty: HashSet::new(),
        stores: HashMap::new(),
    };
    walk_hir_block(&mut candidates, &f.body);
    candidates.into_names()
}

/// Whether `expr` allocates a fresh `String` buffer this scope owns.
///
/// Only a launch written at the `await` is followed here;
/// [`collect_candidates`] follows a handle through the function's locals.
pub(crate) fn produces_owned_string(expr: &HirExpr, facts: &OwnedStringFacts) -> bool {
    let sources = StringSources {
        facts,
        awaited: AwaitedValues::untraced(facts.result_proofs()),
    };
    sources.hand_over(expr)
}

struct Candidates<'a> {
    sources: StringSources<'a>,
    from_the_start: HashSet<LocalId>,
    /// The texts declared without a value.
    empty: HashSet<LocalId>,
    /// What each name is given after its declaration.
    stores: HashMap<LocalId, Stores>,
}

/// What a name is given after its declaration.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stores {
    /// One buffer of its own.
    OneBuffer,
    /// Several values, or one somebody else may hold.
    Others,
}

impl Candidates<'_> {
    fn into_names(self) -> OwningNames {
        let mut filled_later = self.empty;
        filled_later.retain(|name| self.stores.get(name) == Some(&Stores::OneBuffer));
        OwningNames {
            from_the_start: self.from_the_start,
            filled_later,
        }
    }

    /// Note that `expr` writes `name`.
    fn note_store(&mut self, name: LocalId, expr: &HirExpr) {
        let given = match &expr.kind {
            HirExprKind::Assign(store) if self.sources.hand_over(&store.value) => Stores::OneBuffer,
            _ => Stores::Others,
        };
        let stores = self.stores.entry(name);
        stores
            .and_modify(|known| *known = Stores::Others)
            .or_insert(given);
    }
}

impl HirVisit for Candidates<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(decl) = stmt.as_variable_decl() {
            if self.sources.fill(decl) {
                self.from_the_start.insert(decl.local);
            }
            if decl.init.is_none() && decl.ty.is_string() {
                self.empty.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(name) = expr.written_local() {
            self.note_store(name, expr);
        }
        walk_hir_expr(self, expr);
    }
}

/// What hands a scope a `String` buffer of its own.
struct StringSources<'a> {
    facts: &'a OwnedStringFacts,
    awaited: AwaitedValues<'a>,
}

impl StringSources<'_> {
    /// Whether `decl` binds a `String` to a buffer handed over to it.
    fn fill(&self, decl: &HirVariableDecl) -> bool {
        matches!(decl.ty, HirType::String)
            && decl.init.as_ref().is_some_and(|init| self.hand_over(init))
    }

    /// Whether every value `expr` may be is a buffer of its own, one at least made at
    /// run time. Releasing a literal does nothing, so an arm may hold one.
    fn hand_over(&self, expr: &HirExpr) -> bool {
        let is_literal = |value: &HirExpr| matches!(value.kind, HirExprKind::StringLiteral(_));
        let mut made = expr.value_leaves();
        made.retain(|value| !is_literal(value));
        !made.is_empty() && made.into_iter().all(|value| self.mints(value))
    }

    /// Whether `value` is a `+` concatenation, a call to a native `String` shim or
    /// to a user function proven to transfer its result, or an `await` of a
    /// launch proven to hand its `String` over.
    ///
    /// Anything else answers no, a target nothing resolves (a function value) and a
    /// launch that may return a string someone else holds included: a missed buffer
    /// leaks, a wrongly claimed one is freed twice.
    fn mints(&self, value: &HirExpr) -> bool {
        match &value.kind {
            HirExprKind::StringConcat { .. } => true,
            HirExprKind::Call(call) => self
                .facts
                .results
                .strings
                .call_returns_owned(&call.target, &self.facts.ownership),
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
                matches!(value.ty, HirType::String) && self.awaited.awaited_owned(value)
            }
            _ => false,
        }
    }
}
