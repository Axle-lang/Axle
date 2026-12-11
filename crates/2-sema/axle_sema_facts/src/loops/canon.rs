//! The canonical value of an index expression inside a loop nest: an affine
//! recurrence over the nest's iteration counters and the invariant places the
//! expression reads.
//!
//! `pixels[source + 1]` after `source` was stepped by 3, `samples[(y*8 + x)*16 +
//! lane]`, `coefficients[first + lane*64 + position]` all become
//! `invariant + Σ stride · j` ([`Recurrence`]) — the form in which two accesses
//! compare, a precheck reads its span, and a width argument states its limit.
//!
//! # What is read, and how
//!
//! - an induction of level `l`: its first value plus `step · j_l`;
//! - a cursor of level `l`: its value at entry plus `step · j_l`, plus one step
//!   more when the read comes after the increment in the body;
//! - a derived local: its initialiser, read where it was declared;
//! - an invariant `Local` / `Param` / field chain / array length: an opaque key;
//! - `+`, `−`, unary `−`, `· literal`, `<< literal`, a widening cast: the ring
//!   operation.
//!
//! Anything else — an element read, a call, a division, a narrowing cast, a
//! product of two moving values — has no canonical form.
//!
//! # Widths
//!
//! The recurrence is the value in the ring of integers; the machine computes
//! each node modulo `2^width` of its own type. Every node that computes — an
//! arithmetic operation, whether its value moves or not, a cursor or a derived
//! local read back from its slot — reports its integer kind beside the value
//! ([`Canon::widths`]), so the consumer can decide at which width the index
//! wraps, or that several widths mix, which no single width describes: a
//! narrow sum extended into a wider one is no longer its residue. A place, a
//! literal, a widening cast and an induction read bare report nothing: none of
//! them wraps (an induction never leaves `[first, limit)`).
//!
//! Raw facts. Whether a width is acceptable, and what an access is allowed to
//! cover, are the consumer's decisions.

use std::collections::HashSet;

use axle_common::IntKind;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, IncDecOp, UnaryOp};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use axle_sema_kernel::induction::{LevelId, Poly, Recurrence};

use super::counted::CountedShape;
use super::cursor::{BodyLocals, CursorStep};
use crate::int::const_eval::const_int;
use crate::int::transfers::cast_keeps_value;

/// An opaque invariant value an index reads.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AtomKey {
    /// A counter or cursor local's value on loop entry.
    Entry(LocalId),
    Local(LocalId),
    Param(ParamId),
    SelfRecv,
    /// `base.field`, keyed by the field's position.
    Field(Box<AtomKey>, u32),
    /// The length of the array at a place.
    Len(Box<AtomKey>),
}

/// One loop of the nest, as the canonicaliser reads it.
pub struct Level<'a, 'h> {
    pub id: LevelId,
    pub shape: &'a CountedShape<'h>,
    /// The canonical first value of the induction.
    pub start: Poly<AtomKey>,
    pub locals: &'a BodyLocals<'h>,
    /// Top-level position, in this level's body, of the statement the
    /// expression sits in.
    pub position: usize,
}

/// A canonical value and the kinds of the nodes that compute it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Canon {
    pub value: Recurrence<AtomKey>,
    pub widths: Vec<IntKind>,
}

/// Canonicalises expressions against a nest (outermost level first), or —
/// with no level — at the nest's preheader, where every local in `entries`
/// reads its value on entry.
pub struct Canonicalizer<'a, 'h> {
    pub levels: Vec<Level<'a, 'h>>,
    pub entries: HashSet<LocalId>,
    /// Whether a place read (`Local`, `Param`, field chain, array length) holds
    /// one value for the whole nest.
    pub invariant: &'a dyn Fn(&HirExpr) -> bool,
}

impl<'a, 'h> Canonicalizer<'a, 'h> {
    /// The canonical value of `e`, or `None` when it has none.
    pub fn canon(&self, e: &HirExpr) -> Option<Canon> {
        let mut widths = Vec::new();
        let whole = View {
            canon: self,
            levels: &self.levels,
            reread: None,
        };
        let value = whole.walk(e, &mut widths)?;
        Some(Canon { value, widths })
    }
}

/// The nest as one read sees it: the levels down to the read's own, with the
/// innermost one read at `reread` in place of its position — a derived local's
/// initialiser, read where it was declared, which the levels inside it cannot
/// reach.
#[derive(Clone, Copy)]
struct View<'c, 'a, 'h> {
    canon: &'c Canonicalizer<'a, 'h>,
    levels: &'c [Level<'a, 'h>],
    reread: Option<usize>,
}

impl View<'_, '_, '_> {
    /// Where, in level `depth`'s body, this read sits.
    fn position(&self, depth: usize) -> Option<usize> {
        let level = self.levels.get(depth)?;
        let innermost = depth + 1 == self.levels.len();
        Some(match self.reread {
            Some(position) if innermost => position,
            _ => level.position,
        })
    }

    fn walk(&self, e: &HirExpr, widths: &mut Vec<IntKind>) -> Option<Recurrence<AtomKey>> {
        let value = match &e.kind {
            HirExprKind::IntLiteral(n) => Recurrence::invariant(Poly::constant(*n)?),
            HirExprKind::Local(id) => return self.local(*id, e, widths),
            HirExprKind::IncDec(d) => return self.embedded_step(d.op, &d.target, widths),
            HirExprKind::Param(_) | HirExprKind::Field(_) | HirExprKind::ArrayLen(_) => {
                return self.place(e).map(|k| Recurrence::invariant(Poly::key(k)));
            }
            HirExprKind::ArithBinary(ab) => {
                let lhs = self.walk(&ab.lhs, widths)?;
                let rhs = self.walk(&ab.rhs, widths)?;
                let out = match ab.op {
                    ArithOp::Add => lhs.add(&rhs)?,
                    ArithOp::Sub => lhs.sub(&rhs)?,
                    ArithOp::Mul => lhs.mul(&rhs)?,
                    _ => return None,
                };
                widths.push(ab.unified_ty.int_kind()?);
                out
            }
            HirExprKind::BitBinary(bb) if matches!(bb.op, BitOp::Shl) => {
                let shift = u32::try_from(const_int(&[], &bb.rhs)?).ok()?;
                let kind = e.ty.int_kind()?;
                if shift >= kind.bits() {
                    return None;
                }
                widths.push(kind);
                self.walk(&bb.lhs, widths)?.shl(shift)?
            }
            HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
                widths.push(e.ty.int_kind()?);
                self.walk(&u.operand, widths)?.scale(-1)?
            }
            // Seen through only while the integer stays the same number: a signed
            // source widened to an unsigned type moves its negatives.
            HirExprKind::Cast(c) if cast_keeps_value(c) => self.walk(&c.expr, widths)?,
            _ => return None,
        };
        Some(value)
    }

    /// A local read: a counter, a cursor, a derived local, an entry value, or
    /// an invariant place.
    fn local(
        &self,
        id: LocalId,
        e: &HirExpr,
        widths: &mut Vec<IntKind>,
    ) -> Option<Recurrence<AtomKey>> {
        for (depth, level) in self.levels.iter().enumerate() {
            if level.shape.induction == id {
                return Some(Recurrence::counter(
                    level.start.clone(),
                    level.id,
                    i128::from(level.shape.step),
                ));
            }
            let position = self.position(depth)?;
            if let Some(cursor) = level.locals.cursor(id) {
                // A read in the increment's own statement has no single phase.
                if position == cursor.at {
                    return None;
                }
                let phase = i128::from(position > cursor.at);
                widths.push(cursor.ty.int_kind()?);
                let entry =
                    Poly::key(AtomKey::Entry(id)).add(&Poly::constant(phase * cursor.step)?)?;
                return Some(Recurrence::counter(entry, level.id, cursor.step));
            }
            if let Some(derived) = level.locals.derived(id) {
                if derived.at >= position {
                    return None;
                }
                widths.push(derived.ty.int_kind()?);
                let declared = View {
                    canon: self.canon,
                    levels: self.levels.get(..=depth)?,
                    reread: Some(derived.at),
                };
                return declared.walk(derived.init, widths);
            }
        }
        if self.canon.entries.contains(&id) {
            return Some(Recurrence::invariant(Poly::key(AtomKey::Entry(id))));
        }
        self.place(e).map(|k| Recurrence::invariant(Poly::key(k)))
    }

    /// `c++` / `++c` inside the increment's own statement: the read before or
    /// after the step.
    fn embedded_step(
        &self,
        op: IncDecOp,
        target: &HirLValue,
        widths: &mut Vec<IntKind>,
    ) -> Option<Recurrence<AtomKey>> {
        let id = target.as_local()?;
        let (level, cursor) = self.levels.iter().enumerate().find_map(|(depth, level)| {
            let cursor = level.locals.cursor(id)?;
            (Some(cursor.at) == self.position(depth)).then_some((level, cursor))
        })?;
        let phase = match (cursor.spelled, op) {
            (CursorStep::PostInExpr, IncDecOp::PostInc | IncDecOp::PostDec) => 0,
            (CursorStep::PreInExpr, IncDecOp::PreInc | IncDecOp::PreDec) => 1,
            _ => return None,
        };
        widths.push(cursor.ty.int_kind()?);
        let entry = Poly::key(AtomKey::Entry(id)).add(&Poly::constant(phase * cursor.step)?)?;
        Some(Recurrence::counter(entry, level.id, cursor.step))
    }

    /// The key of an invariant place read, or `None` when it moves or is not a
    /// place.
    fn place(&self, e: &HirExpr) -> Option<AtomKey> {
        if !(self.canon.invariant)(e) {
            return None;
        }
        place_key(e)
    }
}

/// The structural key of a place read — `Local`, `Param`, `self`, a field chain
/// over them, or an array length at one.
fn place_key(e: &HirExpr) -> Option<AtomKey> {
    Some(match &e.kind {
        HirExprKind::Local(id) => AtomKey::Local(*id),
        HirExprKind::Param(id) => AtomKey::Param(*id),
        HirExprKind::SelfExpr => AtomKey::SelfRecv,
        HirExprKind::Field(f) => AtomKey::Field(Box::new(place_key(&f.receiver)?), f.index),
        HirExprKind::ArrayLen(l) => AtomKey::Len(Box::new(place_key(&l.receiver)?)),
        _ => return None,
    })
}
