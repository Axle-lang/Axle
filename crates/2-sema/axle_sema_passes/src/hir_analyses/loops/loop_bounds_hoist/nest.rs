//! The loop nest one precheck spans: the loop the hoist starts from, and the
//! counted `for-of` loops its body runs on every iteration, recursively.
//!
//! Each level is a [`CountedShape`] read by [`axle_sema_facts::loops::counted`],
//! with the cursors and derived locals its body moves
//! ([`axle_sema_facts::loops::cursor`]) and the accesses that run on every one
//! of its iterations ([`super::unconditional`]). What this module adds is the
//! policy the facts crate leaves to its consumer.
//!
//! # The induction must be exact
//!
//! The precheck counts `T = ⌈(limit − first) / step⌉` iterations and reads the
//! induction as `first + step · j`. That is the program's own count only when
//! the induction never wraps, so a level is admitted only when:
//!
//! - its bounds fit the induction's type — a `for-of`'s low and high bound, a
//!   `while` / `for`'s limit — and a `while` / `for` compares in that type
//!   (`i: i8 < n: i32` wraps `i` to `−128` before it reaches `n`);
//! - the last step cannot pass the type's maximum: `max(limit) − 1 + step ≤
//!   MAX`, read off a literal limit or the limit's type.
//!
//! # Inner levels
//!
//! A `for-of` at the top level of a level's body runs on every iteration of
//! that level when the body cannot be left early — and a body that can has no
//! inner level. It becomes a level of the nest when its bounds are invariant
//! over the whole region — no triangle (a limit or a start that moves with an
//! enclosing induction), nothing the body writes — and its induction is exact.
//!
//! A cursor of an inner level keeps moving across the outer iterations by a
//! count no literal stride describes, so an inner level carries no cursor.

use std::collections::{HashMap, HashSet};

use axle_common::IntKind;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirForLoopStmt, HirForOfStmt, HirLoop, HirStmtKind, HirWhileStmt};

use axle_sema_facts::int::const_eval::const_int;
use axle_sema_facts::loops::canon::{AtomKey, Canonicalizer, Level};
use axle_sema_facts::loops::counted::{self, CountedShape, LoopForm};
use axle_sema_facts::loops::cursor::{self, BodyLocals};
use axle_sema_facts::place::addr_taken::AddressTaken;
use axle_sema_kernel::induction::span::MAX_DEPTH;
use axle_sema_kernel::induction::{LevelId, Poly};

use super::unconditional::{unconditional_accesses, AccessId};

/// The most levels one nest holds, siblings included.
const MAX_LEVELS: usize = 16;

/// A counted loop statement, in any of its three forms.
#[derive(Clone, Copy)]
pub(super) enum LoopRef<'h> {
    ForOf(&'h HirForOfStmt),
    While(&'h HirWhileStmt),
    For(&'h HirForLoopStmt),
}

impl<'h> LoopRef<'h> {
    /// The counted forms of `looped`; a `do-while` tests after its body and is
    /// none of them.
    pub(super) fn of(looped: HirLoop<'h>) -> Option<Self> {
        match looped {
            HirLoop::ForOf(fo) => Some(LoopRef::ForOf(fo)),
            HirLoop::While(w) => Some(LoopRef::While(w)),
            HirLoop::For(fl) => Some(LoopRef::For(fl)),
            HirLoop::DoWhile(_) => None,
        }
    }

    pub(super) fn body(self) -> &'h HirBlock {
        match self {
            LoopRef::ForOf(fo) => &fo.body,
            LoopRef::While(w) => &w.body,
            LoopRef::For(fl) => &fl.body,
        }
    }

    /// The expressions the loop re-evaluates on every iteration besides its
    /// body: a `while`'s condition, a `for`'s condition and update.
    pub(super) fn header(self) -> Vec<&'h HirExpr> {
        match self {
            LoopRef::ForOf(_) => Vec::new(),
            LoopRef::While(w) => vec![&w.condition],
            LoopRef::For(fl) => fl.condition.iter().chain(fl.update.iter()).collect(),
        }
    }

    pub(super) fn shape(self, addr: &AddressTaken) -> Option<CountedShape<'h>> {
        match self {
            LoopRef::ForOf(fo) => counted::of_for_of(fo),
            LoopRef::While(w) => counted::of_while(w, addr),
            LoopRef::For(fl) => counted::of_for(fl, addr),
        }
    }
}

/// What the nest is read against: the function's address-taken set and local
/// types, and which place reads hold one value for the whole region.
pub(super) struct NestEnv<'a> {
    pub(super) addr: &'a AddressTaken,
    pub(super) local_types: &'a HashMap<LocalId, &'a HirType>,
    pub(super) invariant: &'a dyn Fn(&HirExpr) -> bool,
}

/// One loop of the nest.
pub(super) struct NestLevel<'h> {
    pub(super) shape: CountedShape<'h>,
    pub(super) locals: BodyLocals<'h>,
    pub(super) body: &'h HirBlock,
    /// The canonical first value of the induction.
    pub(super) start: Poly<AtomKey>,
    pub(super) unconditional: HashSet<AccessId>,
    /// Whether the body cannot be left early — the premise under which each
    /// of its top-level statements, an inner loop included, runs on every
    /// iteration.
    pub(super) exit_free: bool,
    /// Where this level's loop statement sits in the enclosing level; `None`
    /// for the outermost.
    pub(super) parent: Option<Parent>,
}

/// The enclosing level of a nest level, and the top-level position of the
/// inner loop's statement in that level's body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Parent {
    pub(super) level: LevelId,
    pub(super) position: usize,
}

/// Where a read sits in each level of a nest: the top-level position, in that
/// level's body, of the statement holding it. A level the read is not inside
/// reads 0.
#[derive(Clone, Debug)]
pub(super) struct Positions {
    statement_at: Vec<usize>,
}

impl Positions {
    /// Every level of `nest` at its first statement.
    pub(super) fn of(nest: &Nest<'_>) -> Self {
        Positions {
            statement_at: vec![0; nest.levels.len()],
        }
    }

    pub(super) fn at(&self, level: LevelId) -> usize {
        self.statement_at.get(slot(level)).copied().unwrap_or(0)
    }

    pub(super) fn set(&mut self, level: LevelId, position: usize) {
        if let Some(p) = self.statement_at.get_mut(slot(level)) {
            *p = position;
        }
    }
}

/// The levels of a nest, the outermost first; a level's [`LevelId`] is its
/// position in `levels`, minted by the nest as it grows.
pub(super) struct Nest<'h> {
    pub(super) levels: Vec<NestLevel<'h>>,
}

/// The outermost level of every nest.
pub(super) const OUTERMOST: LevelId = LevelId(0);

fn slot(level: LevelId) -> usize {
    level.0 as usize
}

impl<'h> Nest<'h> {
    /// The nest rooted at `outer`, counted as `shape`, or `None` when its
    /// induction is not exact.
    pub(super) fn of(
        outer: LoopRef<'h>,
        shape: CountedShape<'h>,
        env: &NestEnv<'_>,
    ) -> Option<Self> {
        if !induction_exact(&shape) {
            return None;
        }
        let header = outer.header();
        let locals = cursor::scan(outer.body(), &header, shape.induction, env.addr, &|id| {
            env.local_types.get(&id).map(|&ty| ty.clone())
        });
        let entries: HashSet<LocalId> = locals
            .cursors
            .iter()
            .map(|c| c.local)
            .chain(matches!(shape.form, LoopForm::While | LoopForm::For).then_some(shape.induction))
            .collect();
        let preheader = Canonicalizer {
            levels: Vec::new(),
            entries,
            invariant: env.invariant,
        };
        let start = preheader
            .canon(&shape.first)?
            .value
            .invariant_part()
            .clone();
        let unconditional = unconditional_accesses(outer.body());
        let mut nest = Nest {
            levels: vec![NestLevel {
                shape,
                locals,
                body: outer.body(),
                start,
                exit_free: unconditional.is_some(),
                unconditional: unconditional.unwrap_or_default(),
                parent: None,
            }],
        };
        nest.grow(OUTERMOST, env);
        Some(nest)
    }

    /// The level `id` names. Every [`LevelId`] a caller holds was minted by this
    /// nest from its own length, so it is always in range.
    pub(super) fn level(&self, id: LevelId) -> &NestLevel<'h> {
        self.levels
            .get(slot(id))
            .expect("a LevelId is minted by the nest it indexes")
    }

    /// The levels from the outermost down to `level`.
    pub(super) fn path(&self, level: LevelId) -> Vec<LevelId> {
        let mut path = vec![level];
        let mut at = level;
        while let Some(parent) = self.level(at).parent {
            path.push(parent.level);
            at = parent.level;
        }
        path.reverse();
        path
    }

    /// The level whose loop statement sits at `position` of `parent`'s body.
    pub(super) fn child_at(&self, parent: LevelId, position: usize) -> Option<LevelId> {
        let at = Some(Parent {
            level: parent,
            position,
        });
        self.ids().find(|&id| self.level(id).parent == at)
    }

    fn ids(&self) -> impl Iterator<Item = LevelId> + '_ {
        (0..self.levels.len()).filter_map(|i| u32::try_from(i).ok().map(LevelId))
    }

    /// A canonicaliser over the levels of `path`, each read at its position.
    pub(super) fn canonicalizer<'a>(
        &'a self,
        path: &[LevelId],
        positions: &Positions,
        invariant: &'a dyn Fn(&HirExpr) -> bool,
    ) -> Canonicalizer<'a, 'h> {
        Canonicalizer {
            levels: path
                .iter()
                .map(|&id| {
                    let level = self.level(id);
                    Level {
                        id,
                        shape: &level.shape,
                        start: level.start.clone(),
                        locals: &level.locals,
                        position: positions.at(id),
                    }
                })
                .collect(),
            entries: HashSet::new(),
            invariant,
        }
    }

    /// Admit the `for-of` loops at the top level of `parent`'s body as inner
    /// levels, then theirs.
    fn grow(&mut self, parent: LevelId, env: &NestEnv<'_>) {
        let depth = self.path(parent).len();
        if depth >= MAX_DEPTH || !self.level(parent).exit_free {
            return;
        }
        let body = self.level(parent).body;
        for (position, stmt) in body.stmts.iter().enumerate() {
            if self.levels.len() >= MAX_LEVELS {
                return;
            }
            let Ok(child) = u32::try_from(self.levels.len()).map(LevelId) else {
                return;
            };
            let HirStmtKind::ForOf(fo) = &stmt.kind else {
                continue;
            };
            let Some(level) = self.inner_level(parent, position, fo, env) else {
                continue;
            };
            self.levels.push(level);
            self.grow(child, env);
        }
    }

    fn inner_level(
        &self,
        parent: LevelId,
        position: usize,
        fo: &'h HirForOfStmt,
        env: &NestEnv<'_>,
    ) -> Option<NestLevel<'h>> {
        let shape = counted::of_for_of(fo)?;
        if !induction_exact(&shape)
            || !(env.invariant)(shape.limit)
            || !(env.invariant)(&shape.first)
        {
            return None;
        }
        let path = self.path(parent);
        let mut positions = Positions::of(self);
        for pair in path.windows(2) {
            if let [outer, inner] = *pair {
                positions.set(outer, self.level(inner).parent.map_or(0, |p| p.position));
            }
        }
        positions.set(parent, position);
        let canonicalizer = self.canonicalizer(&path, &positions, env.invariant);
        let first = canonicalizer.canon(&shape.first)?.value;
        // The limit too: an enclosing induction is neither written nor
        // declared in the region, so the invariance test alone reads
        // `for (j of 0..i)` as invariant — a triangle, whose limit the
        // preheader cannot evaluate.
        let limit = canonicalizer.canon(shape.limit)?.value;
        if first.moves() || limit.moves() {
            return None;
        }
        let mut locals = cursor::scan(&fo.body, &[], shape.induction, env.addr, &|id| {
            env.local_types.get(&id).map(|&ty| ty.clone())
        });
        locals.cursors.clear();
        let unconditional = unconditional_accesses(&fo.body);
        Some(NestLevel {
            shape,
            locals,
            body: &fo.body,
            start: first.invariant_part().clone(),
            exit_free: unconditional.is_some(),
            unconditional: unconditional.unwrap_or_default(),
            parent: Some(Parent {
                level: parent,
                position,
            }),
        })
    }
}

/// Whether the induction of `shape` takes exactly `first, first + step, …`
/// below `limit`, never wrapping (see the module doc).
pub(super) fn induction_exact(shape: &CountedShape<'_>) -> bool {
    let Some(kind) = shape.induction_ty.int_kind() else {
        return false;
    };
    let fits = |ty: &HirType| ty.int_kind().is_some_and(|t| holds_all_of(t, kind));
    match shape.form {
        LoopForm::ForOf => fits(&shape.first.ty) && fits(&shape.limit.ty),
        LoopForm::While | LoopForm::For => {
            let Some(limit_max) = limit_max(shape.limit) else {
                return false;
            };
            shape.compare_ty.int_kind() == Some(kind)
                && (fits(&shape.limit.ty) || literal_fits(shape.limit, kind))
                && limit_max
                    .checked_sub(1)
                    .and_then(|last| last.checked_add(i128::from(shape.step)))
                    .is_some_and(|past| past <= kind.max())
        }
    }
}

/// The largest value `limit` can hold: itself when it is a literal, the
/// source's maximum through a widening cast (`(n as i32)` over an `i16` holds
/// no more than an `i16` does), else its type's maximum.
fn limit_max(limit: &HirExpr) -> Option<i128> {
    if let Some(value) = const_int(&[], limit) {
        return Some(value);
    }
    match &limit.kind {
        HirExprKind::Cast(c)
            if matches!(c.kind, CastKind::IntWidening)
                && preserves_value(&c.expr.ty, &limit.ty) =>
        {
            limit_max(&c.expr)
        }
        _ => limit.ty.int_kind().map(IntKind::max),
    }
}

/// Whether every value of `from` is a value of `to` — a widening that keeps
/// the integer, not one that reads a negative source as a large unsigned one.
pub(super) fn preserves_value(from: &HirType, to: &HirType) -> bool {
    from.int_kind()
        .zip(to.int_kind())
        .is_some_and(|(f, t)| holds_all_of(f, t))
}

/// Whether every value of `from` is a value of `to`.
fn holds_all_of(from: IntKind, to: IntKind) -> bool {
    Interval::of_kind(from).le(Interval::of_kind(to))
}

fn literal_fits(e: &HirExpr, kind: IntKind) -> bool {
    matches!(e.kind, HirExprKind::IntLiteral(_))
        && const_int(&[], e).is_some_and(|v| v >= kind.min() && v <= kind.max())
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;

    use axle_hir::expr::HirCastExpr;

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn while_shape<'h>(i_ty: HirType, limit: &'h HirExpr, step: u32) -> CountedShape<'h> {
        CountedShape {
            form: LoopForm::While,
            induction: LocalId::new(1),
            induction_ty: i_ty.clone(),
            first: expr(i_ty.clone(), HirExprKind::Local(LocalId::new(1))),
            limit,
            compare_ty: i_ty,
            step,
        }
    }

    /// `i: i8 < n: i32` — `i` wraps to `−128` before it can reach a large `n`.
    #[test]
    fn test_induction_exact_narrow_induction_under_a_wider_bound_is_refused() {
        let n = expr(HirType::I32, HirExprKind::Local(LocalId::new(2)));
        assert!(!induction_exact(&while_shape(HirType::I8, &n, 1)));
        let n8 = expr(HirType::I8, HirExprKind::Local(LocalId::new(2)));
        assert!(induction_exact(&while_shape(HirType::I8, &n8, 1)));
    }

    /// A step of two past a limit of the induction's own width can jump the
    /// maximum; a literal limit that leaves room cannot.
    #[test]
    fn test_induction_exact_wide_step_needs_room_under_the_maximum() {
        let n = expr(HirType::I32, HirExprKind::Local(LocalId::new(2)));
        assert!(!induction_exact(&while_shape(HirType::I32, &n, 2)));
        let literal = expr(HirType::I32, HirExprKind::IntLiteral(1000));
        assert!(induction_exact(&while_shape(HirType::I32, &literal, 2)));
        let at_max = expr(HirType::I32, HirExprKind::IntLiteral(i128::from(i32::MAX)));
        assert!(!induction_exact(&while_shape(HirType::I32, &at_max, 2)));
    }

    /// The header must compare in the induction's type.
    #[test]
    fn test_induction_exact_comparison_in_another_width_is_refused() {
        let n = expr(HirType::I64, HirExprKind::Local(LocalId::new(2)));
        let mut shape = while_shape(HirType::I32, &n, 1);
        shape.compare_ty = HirType::I64;
        assert!(!induction_exact(&shape));
    }

    /// A counted loop of the given form over `limit`, its first value the
    /// induction read at the preheader.
    fn counted_shape<'h>(
        form: LoopForm,
        induction_ty: HirType,
        limit: &'h HirExpr,
        step: u32,
    ) -> CountedShape<'h> {
        CountedShape {
            form,
            induction: LocalId::new(1),
            induction_ty: induction_ty.clone(),
            first: expr(induction_ty.clone(), HirExprKind::Local(LocalId::new(1))),
            limit,
            compare_ty: induction_ty,
            step,
        }
    }

    /// A `for-of` takes its first value in the induction's width: a wider first
    /// bound is a value the induction cannot hold.
    #[test]
    fn test_induction_exact_for_of_wider_first_bound_is_refused() {
        let limit = expr(HirType::I8, HirExprKind::Local(LocalId::new(2)));
        let wide_first = CountedShape {
            first: expr(HirType::I16, HirExprKind::IntLiteral(0)),
            ..counted_shape(LoopForm::ForOf, HirType::I8, &limit, 1)
        };
        assert!(!induction_exact(&wide_first));
        let fitting_first = CountedShape {
            first: expr(HirType::I8, HirExprKind::IntLiteral(0)),
            ..counted_shape(LoopForm::ForOf, HirType::I8, &limit, 1)
        };
        assert!(induction_exact(&fitting_first));
    }

    /// The `for` form takes the same maximum test a `while` does: a step past a
    /// literal at the maximum wraps, one with room does not.
    #[test]
    fn test_induction_exact_for_form_is_judged_like_a_while_at_the_maximum() {
        let at_max = expr(HirType::I32, HirExprKind::IntLiteral(i128::from(i32::MAX)));
        let room = expr(HirType::I32, HirExprKind::IntLiteral(1000));
        assert!(!induction_exact(&counted_shape(
            LoopForm::For,
            HirType::I32,
            &at_max,
            2
        )));
        assert!(induction_exact(&counted_shape(
            LoopForm::For,
            HirType::I32,
            &room,
            2
        )));
    }

    /// An unsigned induction at the top of its width: one step fits exactly, a
    /// step of two runs past `u8::MAX` and wraps.
    #[test]
    fn test_induction_exact_unsigned_induction_at_its_maximum_refuses_a_step_past_it() {
        let n = expr(HirType::U8, HirExprKind::Local(LocalId::new(2)));
        assert!(induction_exact(&while_shape(HirType::U8, &n, 1)));
        assert!(!induction_exact(&while_shape(HirType::U8, &n, 2)));
    }

    #[test]
    fn test_preserves_value_widening_keeps_every_value_and_a_sign_flip_does_not() {
        assert!(preserves_value(&HirType::I8, &HirType::I16));
        assert!(preserves_value(&HirType::U8, &HirType::I16));
        assert!(!preserves_value(&HirType::U8, &HirType::I8));
        assert!(!preserves_value(&HirType::I8, &HirType::U8));
    }

    /// A limit read through a widening takes the source's maximum, not the wider
    /// type's: an `i8` bound held in an `i32` cannot exceed `i8::MAX`.
    #[test]
    fn test_induction_exact_bound_read_through_a_widening_takes_the_source_maximum() {
        let source = expr(HirType::I8, HirExprKind::Local(LocalId::new(2)));
        let limit = expr(
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(source),
                to: HirType::I32,
                kind: CastKind::IntWidening,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        );
        assert!(induction_exact(&while_shape(HirType::I32, &limit, 2)));
    }

    /// A level the nest does not hold reads the first statement and takes no
    /// write, so a stray id can neither index past the table nor move a real level.
    #[test]
    fn test_positions_level_outside_the_table_reads_zero_and_takes_no_write() {
        let mut positions = Positions {
            statement_at: vec![0, 0],
        };
        positions.set(LevelId(5), 3);
        assert_eq!(positions.at(LevelId(5)), 0);
        positions.set(LevelId(1), 4);
        assert_eq!(positions.at(LevelId(1)), 4);
    }
}
