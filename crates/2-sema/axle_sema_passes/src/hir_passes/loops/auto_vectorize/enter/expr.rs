//! Expressions: each HIR expression of the body becomes one node of the
//! engine's arena.
//!
//! Entry: any expression. Exit: the [`ExprId`] of the node that stands for it —
//! always, so a form with no lane meaning is an `Opaque` node the engine refuses
//! with a name, not a silent gap. The dispatcher names every `HirExprKind`
//! variant, so a new kind must be classified here before the workspace builds.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, CastKind, CmpOp, UnaryOp};

use axle_hir::expr::{
    HirArithBinary, HirBitBinary, HirCastExpr, HirConditional, HirExpr, HirExprKind, HirIndexExpr,
    HirUnaryExpr,
};

use axle_sema_kernel::vectorize::{
    BinaryOp, CompareOp, Expr, ExprId, Lane, TrapRisk, UnaryOp as LaneUnary, Unsupported,
};

use super::describer::Describer;
use crate::hir_passes::loops::auto_vectorize::lane;

impl Describer<'_> {
    /// The node standing for `e`.
    pub(super) fn expr(&mut self, e: &HirExpr) -> ExprId {
        match &e.kind {
            HirExprKind::Index(index) => self.load(e, index),
            HirExprKind::Local(id) => self.local(e, *id),
            HirExprKind::Param(id) => self.param(e, *id),
            HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) | HirExprKind::Global(_) => {
                self.invariant(e)
            }
            HirExprKind::ArithBinary(binary) => self.arithmetic(e, binary),
            HirExprKind::BitBinary(binary) => self.bitwise(e, binary),
            HirExprKind::Unary(unary) => self.unary(e, unary),
            HirExprKind::Ternary(conditional) => self.ternary(e, conditional),
            HirExprKind::Cast(cast) => self.cast(e, cast),
            HirExprKind::Match(m) => self.matched(e, m),
            HirExprKind::Call(_) => self.opaque(Unsupported::Call),
            HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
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
            | HirExprKind::Prefetch(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Error => self.opaque(Unsupported::Expression),
        }
    }

    /// A comparison as the condition of a select: a `Compare` node over the
    /// lane the operands share.
    pub(super) fn condition(&mut self, e: &HirExpr) -> ExprId {
        let HirExprKind::CmpBinary(comparison) = &e.kind else {
            return self.opaque(Unsupported::Expression);
        };

        let Some(lane) = lane::of_type(&comparison.unified_ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let op = match comparison.op {
            CmpOp::Eq => CompareOp::Eq,
            CmpOp::NotEq => CompareOp::Ne,
            CmpOp::Less => CompareOp::Lt,
            CmpOp::LessEq => CompareOp::Le,
            CmpOp::Greater => CompareOp::Gt,
            CmpOp::GreaterEq => CompareOp::Ge,
        };

        let lhs = self.expr(&comparison.lhs);
        let rhs = self.expr(&comparison.rhs);
        self.push(Expr::Compare { op, lhs, rhs }, lane)
    }

    /// `receiver[idx]` as a load at a constant offset from the induction.
    fn load(&mut self, e: &HirExpr, index: &HirIndexExpr) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        // The vector loop reads the receiver once per vector where the scalar
        // loop read it per element, so it must be one place however often it is
        // evaluated: a call would run fewer times, an indexed buffer could
        // change under the loop.
        let element_matches = index.receiver.ty.peel_indexable() == Some(&e.ty);
        if !index.receiver.names_one_buffer() || !element_matches {
            return self.opaque(Unsupported::Expression);
        }

        let access = self.access(
            &index.receiver,
            &index.idx,
            index.check.value,
            index.len_source,
        );

        match access {
            Some(access) => self.push(Expr::Load(access), lane),
            None => self.opaque(Unsupported::Index),
        }
    }

    /// A read of a local: the induction, a temporary, an accumulator, or — when
    /// the body never writes it — a loop-invariant value to broadcast.
    fn local(&mut self, e: &HirExpr, id: LocalId) -> ExprId {
        let lane = lane::of_type(&e.ty).unwrap_or(Lane::NONE);
        if id == self.induction {
            return self.push(Expr::Induction, lane);
        }

        if self.index_aliases.contains_key(&id) {
            return self.opaque(Unsupported::Expression);
        }

        if self.unmasked_flags.contains(&id) {
            return self.opaque(Unsupported::Flag);
        }

        if let Some((temp, mask_lane)) = self.mask_temp(id) {
            return self.push(Expr::Temp(temp), mask_lane);
        }

        if let Some(temp) = self.temps.get(&id).copied() {
            return self.push(Expr::Temp(temp), lane);
        }

        if let Some(accumulator) = self.accumulators.get(&id).copied() {
            return self.push(Expr::Accumulator(accumulator), lane);
        }

        match self.written.locals.contains(&id) {
            true => self.opaque(Unsupported::Expression),
            false => self.invariant(e),
        }
    }

    fn param(&mut self, e: &HirExpr, id: ParamId) -> ExprId {
        match self.written.params.contains(&id) {
            true => self.opaque(Unsupported::Expression),
            false => self.invariant(e),
        }
    }

    /// A value the loop never writes, broadcast to every lane.
    pub(super) fn invariant(&mut self, e: &HirExpr) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let id = self.push(Expr::Invariant, lane);
        self.invariants.insert(id, e.clone());
        id
    }

    fn arithmetic(&mut self, e: &HirExpr, binary: &HirArithBinary) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let wraps_in_lanes = matches!(binary.op, ArithOp::Add | ArithOp::Sub | ArithOp::Mul);
        if wraps_in_lanes && !binary.is_modular_safe() {
            return self.opaque(Unsupported::CheckedArithmetic);
        }

        let (op, trap) = match binary.op {
            ArithOp::Add => (BinaryOp::Add, TrapRisk::Cannot),
            ArithOp::Sub => (BinaryOp::Sub, TrapRisk::Cannot),
            ArithOp::Mul => (BinaryOp::Mul, TrapRisk::Cannot),
            ArithOp::Div => (BinaryOp::Div, division_risk(binary)),
            ArithOp::Mod => (BinaryOp::Rem, division_risk(binary)),
        };

        let lhs = self.promoted(&binary.lhs, lane);
        let rhs = self.promoted(&binary.rhs, lane);
        self.push(Expr::Binary { op, lhs, rhs, trap }, lane)
    }

    /// An operand read in the lane its operation computes in.
    ///
    /// The language computes an integer operation in the wider of its operand
    /// types (`i8 % 3` is an `i32`), so a narrower operand reaches it through
    /// an implicit widening that carries no cast node; it is a lane conversion
    /// all the same, and the engine must see it.
    fn promoted(&mut self, operand: &HirExpr, lane: Lane) -> ExprId {
        let id = self.expr(operand);

        match lane::of_type(&operand.ty) {
            Some(from) if from.is_integer() && lane.is_integer() && from.bits < lane.bits => {
                self.push(Expr::Convert { operand: id }, lane)
            }
            Some(_) | None => id,
        }
    }

    fn bitwise(&mut self, e: &HirExpr, binary: &HirBitBinary) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let op = match binary.op {
            BitOp::And => BinaryOp::And,
            BitOp::Or => BinaryOp::Or,
            BitOp::Xor => BinaryOp::Xor,
            BitOp::Shl => BinaryOp::ShiftLeft,
            BitOp::Shr => BinaryOp::ShiftRight,
            BitOp::Ushr => BinaryOp::ShiftRightLogical,
        };

        let lhs = self.expr(&binary.lhs);
        let rhs = self.expr(&binary.rhs);
        self.push(
            Expr::Binary {
                op,
                lhs,
                rhs,
                trap: TrapRisk::Cannot,
            },
            lane,
        )
    }

    fn unary(&mut self, e: &HirExpr, unary: &HirUnaryExpr) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let op = match unary.op {
            // Integer negation is `0 - x`, checked like a difference.
            UnaryOp::Neg if !(e.ty.is_float() || unary.exactness.permits_modular_rewrite()) => {
                return self.opaque(Unsupported::CheckedArithmetic);
            }
            UnaryOp::Neg => LaneUnary::Negate,
            UnaryOp::BitNot => LaneUnary::Complement,
            UnaryOp::LogicalNot => return self.opaque(Unsupported::Operator),
        };

        let operand = self.expr(&unary.operand);
        self.push(Expr::Unary { op, operand }, lane)
    }

    /// `cond ? a : b` as a select; both arms are evaluated for every lane.
    fn ternary(&mut self, e: &HirExpr, conditional: &HirConditional) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let taken = self.expr(&conditional.then_expr);
        let otherwise = self.expr(&conditional.else_expr);
        self.select(&conditional.cond, taken, otherwise, lane)
    }

    /// An integer or float conversion as a lane conversion: the vector builtin
    /// answers each lane as the scalar `as` does. The checked and fallible
    /// narrowings trap or build a nullable, which a lane has no form for. A cast
    /// to the operand's own type changes nothing and is read through.
    fn cast(&mut self, e: &HirExpr, cast: &HirCastExpr) -> ExprId {
        if cast.expr.ty == e.ty {
            return self.expr(&cast.expr);
        }

        let lane_conversion = matches!(
            cast.kind,
            CastKind::IntWidening
                | CastKind::IntTruncation
                | CastKind::IntToFloat
                | CastKind::FloatToInt
                | CastKind::FloatWidening
                | CastKind::FloatTruncation
        );
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        if !lane_conversion {
            return self.opaque(Unsupported::Operator);
        }

        let operand = self.expr(&cast.expr);
        self.push(Expr::Convert { operand }, lane)
    }
}

/// Whether a division can trap on a lane the scalar loop would skip: an
/// integer one traps on `0` and on `-1`, so only a literal divisor other than
/// those makes it total; a float one never traps.
fn division_risk(binary: &HirArithBinary) -> TrapRisk {
    match binary.division_cannot_trap() {
        true => TrapRisk::Cannot,
        false => TrapRisk::May,
    }
}
