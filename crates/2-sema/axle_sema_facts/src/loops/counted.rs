//! The counted-loop shape: which local counts, where it starts, what bounds it,
//! and by how much it steps — read off a `for-of` range, a `while` or a C-style
//! `for`, raw.
//!
//! One recogniser for the three forms, so the consumers that ask "is this a
//! counted loop" read one answer. A C-style `for` may also count down
//! ([`of_for_either_way`]); that answer is a [`CountedFor`], never a bare
//! [`CountedShape`], so a consumer that reasons about a rising induction cannot
//! be handed a falling one. The answer is the **shape**, never a verdict:
//! whether the limit moves, whether the loop may leave early — those are the
//! consumer's to judge, and this module hands them what they need to. The one
//! question every consumer asks of the shape alone, whether the induction
//! reaches its limit before it can wrap, is answered once, by
//! [`CountedShape::reaches_limit_before_wrapping`].
//!
//! # Which way it errs
//!
//! `None` is "not this shape", and a consumer keeps whatever it would do for an
//! unrecognised loop. A shape is returned only when the induction is written by
//! nothing but its own step: a second write anywhere in the body, the condition
//! or the update, or its address taken anywhere in the function, and the loop is
//! not counted.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CmpOp, CompoundOp, IncDecOp};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, RootBinding, WriteReach};
use axle_hir::stmt::{
    HirBlock, HirForLoopStmt, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind, HirWhileStmt,
};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::int::const_eval::const_int;
use crate::place::addr_taken::AddressTaken;

/// Which source form a counted loop was written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopForm {
    /// `for (i of first..limit)`.
    ForOf,
    /// `while (i < limit) { …; i = i + step }`, `i` set before the loop.
    While,
    /// `for (init; i < limit; i = i + step) { … }`.
    For,
}

/// A counted loop read as an upward count: `i` takes `first, first + step, …`
/// while `i < limit`. A falling C-style `for` is carried mirrored, by [`CountedFor`].
#[derive(Clone, Debug)]
pub struct CountedShape<'h> {
    pub form: LoopForm,
    pub induction: LocalId,
    /// The induction's own type — the width its step is computed in.
    pub induction_ty: HirType,
    /// The value on the first iteration, as the preheader can read it: the range's
    /// low bound for a `for-of`, the induction itself (already assigned) for the
    /// other two forms.
    pub first: HirExpr,
    /// The exclusive bound the header tests the induction against.
    pub limit: &'h HirExpr,
    /// The width the header compares in (the comparison's unified type, or the
    /// range's element type).
    pub compare_ty: HirType,
    /// Iteration-to-iteration distance toward the limit, a positive literal:
    /// the count is mirrored for [`CountDirection::Down`], never negated.
    pub step: u32,
}

impl CountedShape<'_> {
    /// Whether the induction reaches its limit before it can wrap: a unit step,
    /// and a header compared in the induction's own type.
    ///
    /// With the strict test the shape guarantees, the value one step past the
    /// last iteration is the limit itself, which that type holds. A larger step
    /// can jump past the type's maximum, and a comparison in a wider type can
    /// name a limit the induction never reaches.
    pub fn reaches_limit_before_wrapping(&self) -> bool {
        self.step == 1 && self.compare_ty == self.induction_ty
    }
}

/// Which way a counted loop's induction moves toward its limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountDirection {
    /// `i < limit`, the induction stepped up.
    Up,
    /// `i > limit`, the induction stepped down.
    Down,
}

/// A C-style `for` counted in either direction.
///
/// For [`CountDirection::Down`] the shape reads as its mirror: `i` takes
/// `first, first - step, …` while `i > limit`.
#[derive(Clone, Debug)]
pub struct CountedFor<'h> {
    /// Which way the induction variable moves.
    pub direction: CountDirection,
    /// The loop read as an upward count, mirrored when `direction` is down.
    pub shape: CountedShape<'h>,
}

/// The counted shape of `for (i of lo..hi)`: an identifier pattern over an
/// **exclusive** range.
pub fn of_for_of(fo: &HirForOfStmt) -> Option<CountedShape<'_>> {
    let HirForPattern::Identifier(induction) = &fo.pattern else {
        return None;
    };
    let HirExprKind::RangeBinary(rb) = &fo.iterable.kind else {
        return None;
    };
    if rb.inclusive {
        return None;
    }
    // The range is typed `Range(elem)`; the low bound's type is the same element
    // type when the iterable was left untyped by an earlier error.
    let elem = match &fo.iterable.ty {
        HirType::Range(elem) => (**elem).clone(),
        _ => rb.lo.ty.clone(),
    };
    Some(CountedShape {
        form: LoopForm::ForOf,
        induction: *induction,
        induction_ty: elem.clone(),
        first: (*rb.lo).clone(),
        limit: &rb.hi,
        compare_ty: elem,
        step: 1,
    })
}

/// The counted shape of `while (i < n) { …; i = i + s }`: the step is the body's
/// last statement (or its tail), and nothing else writes `i`.
pub fn of_while<'h>(w: &'h HirWhileStmt, addr: &AddressTaken) -> Option<CountedShape<'h>> {
    let header = Header::of(&w.condition, CountDirection::Up)?;
    let (step_expr, prefix) = trailing_step(&w.body)?;
    let others = writes_to(header.induction, prefix, &[&w.condition]);
    header.counted(LoopForm::While, &w.condition, step_expr, others, addr)
}

/// The counted shape of `for (i = e; i < n; i = i + s) { … }`: the update is the
/// step and the body never writes `i`.
pub fn of_for<'h>(fl: &'h HirForLoopStmt, addr: &AddressTaken) -> Option<CountedShape<'h>> {
    for_shape(fl, addr, CountDirection::Up)
}

/// The counted shape of a C-style `for` in either direction: [`of_for`]'s rising
/// count, else its mirror `for (i = e; i > n; i = i - s)`.
///
/// The rising reading is asked first, so a header both readings could parse
/// (`a < b` over two locals) keeps the answer [`of_for`] gives it.
pub fn of_for_either_way<'h>(
    fl: &'h HirForLoopStmt,
    addr: &AddressTaken,
) -> Option<CountedFor<'h>> {
    [CountDirection::Up, CountDirection::Down]
        .into_iter()
        .find_map(|direction| {
            for_shape(fl, addr, direction).map(|shape| CountedFor { direction, shape })
        })
}

/// The one reading of a C-style `for` both doors above share, for one direction.
fn for_shape<'h>(
    fl: &'h HirForLoopStmt,
    addr: &AddressTaken,
    direction: CountDirection,
) -> Option<CountedShape<'h>> {
    let condition = fl.condition.as_ref()?;
    let header = Header::of(condition, direction)?;
    let init_names_induction = match fl.init.as_deref().map(|s| &s.kind) {
        Some(HirStmtKind::VariableDecl(d)) => d.local == header.induction && d.init.is_some(),
        Some(HirStmtKind::Expression(e)) => {
            matches!(&e.kind, HirExprKind::Assign(a) if a.target.as_local() == Some(header.induction))
        }
        _ => false,
    };
    if !init_names_induction {
        return None;
    }
    let update = fl.update.as_ref()?;
    let others = writes_in_block(header.induction, &fl.body, &[condition]);
    header.counted(LoopForm::For, condition, update, others, addr)
}

/// The header test of a counted loop: `i < n` (or `n > i`) for a rising count,
/// `i > n` (or `n < i`) for a falling one.
struct Header<'h> {
    induction: LocalId,
    induction_ty: HirType,
    limit: &'h HirExpr,
    compare_ty: HirType,
    direction: CountDirection,
}

impl<'h> Header<'h> {
    fn of(cond: &'h HirExpr, direction: CountDirection) -> Option<Self> {
        let HirExprKind::CmpBinary(cb) = &cond.kind else {
            return None;
        };
        // Strict tests only: a `<=` against the type's maximum holds for every
        // value, so the count it guards never ends.
        let (below, above) = match cb.op {
            CmpOp::Less => (&cb.lhs, &cb.rhs),
            CmpOp::Greater => (&cb.rhs, &cb.lhs),
            CmpOp::Eq | CmpOp::NotEq | CmpOp::LessEq | CmpOp::GreaterEq => return None,
        };
        let (i_side, n_side) = match direction {
            CountDirection::Up => (below, above),
            CountDirection::Down => (above, below),
        };
        let HirExprKind::Local(induction) = i_side.kind else {
            return None;
        };
        Some(Header {
            induction,
            induction_ty: i_side.ty.clone(),
            limit: n_side,
            compare_ty: cb.unified_ty.clone(),
            direction,
        })
    }

    /// The shape, when `step_expr` is the induction's one write — `others`
    /// counts the writes everywhere else in the loop — and its address is
    /// never taken.
    fn counted(
        self,
        form: LoopForm,
        cond: &HirExpr,
        step_expr: &HirExpr,
        others: u32,
        addr: &AddressTaken,
    ) -> Option<CountedShape<'h>> {
        let step = step_toward_limit(step_expr, self.induction, self.direction)?;
        if addr.locals.contains(&self.induction)
            || others != 0
            || writes_in_expr(self.induction, step_expr) != 1
        {
            return None;
        }
        Some(CountedShape {
            form,
            induction: self.induction,
            first: local_read(self.induction, cond)?,
            induction_ty: self.induction_ty,
            limit: self.limit,
            compare_ty: self.compare_ty,
            step,
        })
    }
}

/// The body's step expression — its tail, or its last expression statement —
/// and the statements that run before it.
///
/// Public because it is the *other half* of [`of_while`]'s answer: a consumer
/// that judges the body (rather than the header) needs the same split the
/// recogniser used, and re-deriving it is one rule written twice — the two
/// free to disagree, silently, on a body whose first
/// half then looks larger or smaller than the one the step was found in.
pub fn trailing_step(body: &HirBlock) -> Option<(&HirExpr, &[HirStmt])> {
    match &body.result {
        Some(result) => Some((result, &body.stmts[..])),
        None => match body.stmts.split_last()? {
            (
                HirStmt {
                    kind: HirStmtKind::Expression(e),
                    ..
                },
                prefix,
            ) => Some((e, prefix)),
            _ => None,
        },
    }
}

/// The literal `s ≥ 1` a write moves `i` by toward its limit: `i = i + s` /
/// `i = s + i` / `i += s` / `i++` / `++i` for a rising count, their mirrors for
/// a falling one.
fn step_toward_limit(e: &HirExpr, i: LocalId, direction: CountDirection) -> Option<u32> {
    let delta = step_delta(e, i)?;
    let toward = match direction {
        CountDirection::Up => delta,
        CountDirection::Down => delta.checked_neg()?,
    };
    u32::try_from(toward).ok().filter(|s| *s >= 1)
}

/// The literal a write `e` adds to `local` — `c = c + k`, `c = k + c`,
/// `c = c - k`, `c += k`, `c -= k`, `c++`, `c--` and their prefix forms — or
/// `None` when `e` is not such a write.
pub fn step_delta(e: &HirExpr, local: LocalId) -> Option<i128> {
    let literal = |e: &HirExpr| const_int(&[], e);
    match &e.kind {
        HirExprKind::Assign(a) if a.target.as_local() == Some(local) => {
            let HirExprKind::ArithBinary(ab) = &a.value.kind else {
                return None;
            };
            // A wrapping step goes back to the bottom of the type, which no
            // consumer of a literal step may read as a count that only grows.
            if !ab.exactness.meaning.is_the_operator() {
                return None;
            }
            match ab.op {
                ArithOp::Add if ab.lhs.is_local(local) => literal(&ab.rhs),
                ArithOp::Add if ab.rhs.is_local(local) => literal(&ab.lhs),
                ArithOp::Sub if ab.lhs.is_local(local) => literal(&ab.rhs)?.checked_neg(),
                _ => None,
            }
        }
        HirExprKind::Compound(c) if c.target.as_local() == Some(local) => match c.op {
            CompoundOp::Arith(_) if !c.exactness.meaning.is_the_operator() => None,
            CompoundOp::Arith(ArithOp::Add) => literal(&c.value),
            CompoundOp::Arith(ArithOp::Sub) => literal(&c.value)?.checked_neg(),
            _ => None,
        },
        HirExprKind::IncDec(d) if d.target.as_local() == Some(local) => Some(match d.op {
            IncDecOp::PreInc | IncDecOp::PostInc => 1,
            IncDecOp::PreDec | IncDecOp::PostDec => -1,
        }),
        _ => None,
    }
}

/// A read of `local` typed as the comparison saw it, or `None` when the
/// comparison does not read it bare — no stand-in of another type.
fn local_read(local: LocalId, cond: &HirExpr) -> Option<HirExpr> {
    let HirExprKind::CmpBinary(cb) = &cond.kind else {
        return None;
    };
    [&cb.lhs, &cb.rhs]
        .into_iter()
        .find(|side| matches!(side.kind, HirExprKind::Local(id) if id == local))
        .map(|side| (**side).clone())
}

/// How many times `local` is written (assigned, stepped, declared, or has its
/// address taken) in `stmts` plus `exprs`, nested scopes included.
pub fn writes_to(local: LocalId, stmts: &[HirStmt], exprs: &[&HirExpr]) -> u32 {
    let mut w = WriteCount { local, count: 0 };
    for s in stmts {
        w.visit_stmt(s);
    }
    for e in exprs {
        w.visit_expr(e);
    }
    w.count
}

/// [`writes_to`] over one expression.
pub fn writes_in_expr(local: LocalId, e: &HirExpr) -> u32 {
    writes_to(local, &[], &[e])
}

/// [`writes_to`] over a loop body — its statements and its tail — plus the
/// `header` expressions evaluated with it every iteration.
pub fn writes_in_block(local: LocalId, block: &HirBlock, header: &[&HirExpr]) -> u32 {
    writes_to(local, &block.stmts, header)
        + block
            .result
            .as_deref()
            .map_or(0, |tail| writes_in_expr(local, tail))
}

/// Counts what rebinds `local`: its declaration, its `for … of` binding, and
/// every write [`HirExprKind::write`] attributes to the bare name.
struct WriteCount {
    local: LocalId,
    count: u32,
}

impl HirVisit for WriteCount {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(d) if d.local == self.local => self.count += 1,
            HirStmtKind::ForOf(fo) if matches!(fo.pattern, HirForPattern::Identifier(id) if id == self.local) => {
                self.count += 1
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        let rebound = expr
            .kind
            .write()
            .and_then(|write| write.binding(WriteReach::Rebinding));
        if rebound == Some(RootBinding::Local(self.local)) {
            self.count += 1;
        }
        walk_hir_expr(self, expr);
    }
}
