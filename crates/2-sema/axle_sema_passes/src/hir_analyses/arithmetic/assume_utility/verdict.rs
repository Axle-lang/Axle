//! What a callee can do with a bound on one of its parameters — a three-valued
//! verdict, because "no evidence either way" is a different answer from "shown
//! to do nothing".
//!
//! Entry: one function. Exit: one [`ParamUse`] per parameter position
//! ([`direct_uses`]) — `Consumes` when the body itself reads the value in a
//! position a range fact folds against, `Unknown` when there is no body to read,
//! `Inert` otherwise. The `Inert` is provisional: [`super::tested`] can still lift
//! a parameter to `Consumes` (a callee uses it) or `Unknown` (a callee cannot be
//! read). [`ParamUse::withholds_assume`] is the only question the filter asks, and
//! it is `true` for [`ParamUse::Inert`] alone.
//!
//! A bound on the argument is a bound on every copy of it ([`ParamAliases`]), so
//! `let m = n; if (m < 5)` consumes `n` exactly as `if (n < 5)` does.
//!
//! Every `_ =>` arm here is a shape recogniser answering "not this form"; none
//! dispatches over all expression kinds, so none can hide a new one.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, UnaryOp};

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::walk_hir_function;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// The callee's use of one parameter's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParamUse {
    /// The body compares it against a constant, indexes or divides with it, sizes a
    /// loop or an allocation by it — directly, or by handing it to a callee that does.
    Consumes,
    /// Every use found only stores it, returns it or computes over it with wrapping
    /// arithmetic, and every call it reaches is resolved and inert in turn.
    Inert,
    /// A use the pass cannot see through: a callee with no statically known body, a
    /// forwarding edge it could not record, a body it cannot read.
    Unknown,
}

impl ParamUse {
    /// `true` only when the parameter was positively shown inert — a withheld assume
    /// that LLVM could have used costs a bounds elision no later check reports.
    pub(super) fn withholds_assume(self) -> bool {
        self == ParamUse::Inert
    }
}

/// Per function, one [`ParamUse`] per parameter position.
pub(super) struct ParamUses {
    rows: HashMap<FunctionId, Vec<ParamUse>>,
}

impl ParamUses {
    pub(super) fn new(rows: HashMap<FunctionId, Vec<ParamUse>>) -> Self {
        Self { rows }
    }

    /// The verdict for `param` of `function`; a function or position the table does
    /// not hold is [`ParamUse::Unknown`].
    pub(super) fn of(&self, function: FunctionId, param: ParamId) -> ParamUse {
        self.rows
            .get(&function)
            .and_then(|row| row.get(param.0 as usize))
            .copied()
            .unwrap_or(ParamUse::Unknown)
    }
}

/// A copy's source: a parameter or another local.
#[derive(Clone, Copy)]
enum CopySource {
    Param(ParamId),
    Local(LocalId),
}

/// Which parameters each local of one function holds a copy of.
///
/// A local is a copy only while nothing writes it after its declaration: once it
/// is reassigned, updated in place or has its address taken it holds other values,
/// and a bound on the parameter says nothing about them. The relation is
/// otherwise flow-insensitive — a local initialised from one parameter and copied
/// into by a local of another aliases both.
pub(super) struct ParamAliases {
    of_local: HashMap<LocalId, HashSet<ParamId>>,
}

impl ParamAliases {
    /// Collect the declarations that copy in `f` and close them over
    /// local-to-local chains.
    pub(super) fn of(f: &HirFunction) -> Self {
        let mut scan = CopyScan::default();
        scan.visit_block(&f.body);
        let CopyScan { copies, rewritten } = scan;
        let mut of_local: HashMap<LocalId, HashSet<ParamId>> = HashMap::new();
        loop {
            let mut grew = false;
            for &(dst, src) in copies.iter().filter(|(dst, _)| !rewritten.contains(dst)) {
                let sources: Vec<ParamId> = match src {
                    CopySource::Param(p) => vec![p],
                    CopySource::Local(l) => of_local
                        .get(&l)
                        .map(|s| s.iter().copied().collect())
                        .unwrap_or_default(),
                };
                let slot = of_local.entry(dst).or_default();
                for p in sources {
                    grew |= slot.insert(p);
                }
            }
            if !grew {
                return Self { of_local };
            }
        }
    }

    /// The parameters `e` is a plain copy of; empty for anything computed.
    pub(super) fn params_of(&self, e: &HirExpr) -> Vec<ParamId> {
        match &e.peel_casts().kind {
            HirExprKind::Param(p) => vec![*p],
            HirExprKind::Local(l) => self
                .of_local
                .get(l)
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }
}

/// Every `let local = <param or local>` in a body, and every local written later.
#[derive(Default)]
struct CopyScan {
    copies: Vec<(LocalId, CopySource)>,
    rewritten: HashSet<LocalId>,
}

impl CopyScan {
    fn note_copy(&mut self, dst: LocalId, value: &HirExpr) {
        match &value.peel_casts().kind {
            HirExprKind::Param(p) => self.copies.push((dst, CopySource::Param(*p))),
            HirExprKind::Local(l) => self.copies.push((dst, CopySource::Local(*l))),
            _ => {}
        }
    }

    /// Record the local `expr` stores into, or hands the address of.
    fn note_write(&mut self, expr: &HirExpr) {
        let written = match expr.kind.write() {
            Some(ExprWrite::Place(target)) => target.as_local(),
            Some(ExprWrite::AddrOf(operand)) => match &operand.kind {
                HirExprKind::Local(l) => Some(*l),
                _ => None,
            },
            None => None,
        };
        self.rewritten.extend(written);
    }
}

impl HirVisit for CopyScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                self.note_copy(d.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.note_write(expr);
        walk_hir_expr(self, expr);
    }
}

/// The per-position verdict the body settles alone.
pub(super) fn direct_uses(f: &HirFunction) -> Vec<ParamUse> {
    if f.is_native || (f.body.stmts.is_empty() && f.body.result.is_none()) {
        return vec![ParamUse::Unknown; f.params.len()];
    }
    let aliases = ParamAliases::of(f);
    let mut walker = DirectWalker {
        aliases: &aliases,
        consumed: HashSet::new(),
    };
    walk_hir_function(&mut walker, f);
    (0..f.params.len())
        .map(|pos| {
            if walker.consumed.contains(&ParamId::new(pos as u32)) {
                ParamUse::Consumes
            } else {
                ParamUse::Inert
            }
        })
        .collect()
}

/// Collects the parameters read in a position that can consume a range fact.
struct DirectWalker<'a> {
    aliases: &'a ParamAliases,
    consumed: HashSet<ParamId>,
}

impl DirectWalker<'_> {
    fn note(&mut self, e: &HirExpr) {
        self.consumed.extend(self.aliases.params_of(e));
    }

    fn note_lvalue(&mut self, lv: &HirLValue) {
        if let HirLValue::Index { idx, .. } = lv {
            self.note(idx);
        }
    }

    /// Note the parameter on one side of a comparison, but only when the other
    /// side is a **compile-time constant**.
    ///
    /// What the assume buys at a comparison is a branch LLVM can decide without
    /// executing it, and it can only do that against a constant: knowing
    /// `key ∈ [0, 399998]` decides `key < 0` and decides nothing at all about
    /// `key == self.keys[slot]`. A length or a field read on the other side is
    /// deliberately not a consumer: `i < self.len` folds only if `self.len` is also
    /// known, which is a relational fact and not something an interval assume
    /// carries.
    fn note_compared(&mut self, lhs: &HirExpr, rhs: &HirExpr) {
        if is_int_constant(rhs) {
            self.note(lhs);
        }
        if is_int_constant(lhs) {
            self.note(rhs);
        }
    }
}

/// A compile-time integer, through the casts and the unary negation a literal
/// wears in the HIR (`-1` is `Unary(Neg, IntLiteral(1))`).
fn is_int_constant(e: &HirExpr) -> bool {
    match &e.peel_casts().kind {
        HirExprKind::IntLiteral(_) | HirExprKind::CharLiteral(_) => true,
        HirExprKind::Unary(u) => matches!(u.op, UnaryOp::Neg) && is_int_constant(&u.operand),
        _ => false,
    }
}

impl HirVisit for DirectWalker<'_> {
    /// Enumerated, not `_`: an unclassified consuming position would leave the
    /// parameter inert and delete the caller's assume, so a new `HirExprKind` must
    /// be classified rather than default to "cannot use a bound".
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Prefetch(_) => {}
            // A comparison against a constant is the direct consumer of a range
            // fact — precisely what an assume lets LLVM fold.
            HirExprKind::CmpBinary(b) => self.note_compared(&b.lhs, &b.rhs),
            // An index carries the bounds guard: a comparison the compiler wrote
            // rather than the author.
            HirExprKind::Index(i) => self.note(&i.idx),
            HirExprKind::Assign(a) => self.note_lvalue(&a.target),
            HirExprKind::Compound(c) => self.note_lvalue(&c.target),
            HirExprKind::IncDec(d) => self.note_lvalue(&d.target),
            // A signed division carries a divisor guard (zero, `INT_MIN / -1`)
            // that a proven range can discharge; the other arithmetic ops wrap, so
            // they carry no guard a bound could fold.
            HirExprKind::ArithBinary(b) => {
                if matches!(b.op, ArithOp::Div | ArithOp::Mod) {
                    self.note(&b.rhs);
                }
            }
            // A range bound is the trip count of the loop built from it: a proven
            // `n` bounds the induction variable, which is what folds the bodies'
            // own guards.
            HirExprKind::RangeBinary(r) => {
                self.note(&r.lo);
                self.note(&r.hi);
            }
            // A typed-array count carries the `RequireNonNegative` runtime check,
            // which a proven non-negative range discharges outright.
            HirExprKind::NewArray(m) => self.note(&m.count),
            HirExprKind::ArrayRepeat { count, .. } => self.note(count),
            // Positions that store, forward, or compute over the value without a
            // guard to fold against. A call is judged by the callee it reaches
            // ([`super::tested`]), not here.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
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
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}
