//! The legality half of the vectoriser: every reason a described loop must stay
//! scalar, and the facts the plan is then built from.
//!
//! Entry: a [`Loop`] and the [`Target`]'s float contract. Exit: [`Facts`], or the
//! first [`Refusal`]. Nothing here is lenient about the description's own
//! consistency — an id that names nothing is a refusal, not a panic — and no
//! check reads a name the caller chose.

use super::loads::EXPANSION_LIMIT;
use super::mask::Masks;
use super::statements;
use crate::vectorize::description::{Bounds, BufferId, Expr, ExprId, Loop, Node};
use crate::vectorize::operators::{BinaryOp, TrapRisk, UnaryOp};
use crate::vectorize::plan::{Contraction, FusedMultiplyAdd, OwedAccess, Target};
use crate::vectorize::refusal::Refusal;

/// What the checks learned that the plan needs.
#[derive(Debug, Default)]
pub(in crate::vectorize) struct Facts {
    /// The widest lane in the loop, in bits: it fills the register.
    pub widest_lane_bits: u32,
    /// Buffers the body stores into.
    pub stored: Vec<BufferId>,
    /// Buffers the body loads from.
    pub loaded: Vec<BufferId>,
    /// Whether the body reduces.
    pub reduces: bool,
    /// Guarded accesses, each once.
    pub owed: Vec<OwedAccess>,
    /// Plain-element accesses whose index range a guard or a literal span covers.
    pub covered: Vec<CoveredAccess>,
    /// Additions that fuse.
    pub fused: Vec<FusedMultiplyAdd>,
    /// Which nodes hold a mask.
    pub masks: Masks,
}

/// A plain-element access whose whole index range is known to lie in its buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::vectorize) struct CoveredAccess {
    /// The buffer.
    pub buffer: BufferId,
    /// The access's offset from the induction.
    pub offset: i64,
}

/// Check `loop_` against everything that keeps a loop scalar.
///
/// The order is part of the contract: every node is checked first, then mask
/// reads, then the statements. A part of a test the describer could not read is
/// an `Opaque` node, so it is refused for its own reason before any statement
/// binds or stores it.
pub(in crate::vectorize) fn check(loop_: &Loop, target: &Target) -> Result<Facts, Refusal> {
    match loop_.bounds {
        Bounds::Stable => {}
        Bounds::WrittenByLoop => return Err(Refusal::BoundWrittenByLoop),
        Bounds::NotDuplicable => return Err(Refusal::BoundNotDuplicable),
    }

    let masks = loop_.masks();
    for (index, node) in loop_.nodes.iter().enumerate() {
        loop_.check_node(index, node, &masks)?;
    }
    loop_.check_mask_uses(&masks)?;

    let mut facts = Facts {
        widest_lane_bits: loop_.nodes.iter().map(|n| n.lane.bits).max().unwrap_or(0),
        masks,
        ..Facts::default()
    };

    if target.contraction == Contraction::Fuse {
        facts.fused = loop_.fused_multiply_adds();
    }
    statements::check_statements(loop_, target, &mut facts)?;
    Ok(facts)
}

impl Loop {
    /// The node `id` names, when it is defined before position `before`.
    fn earlier(&self, before: usize, id: ExprId) -> Result<&Node, Refusal> {
        let at = usize::try_from(id.0).map_err(|_| Refusal::MalformedDescription)?;
        match at < before {
            true => self.nodes.get(at).ok_or(Refusal::MalformedDescription),
            false => Err(Refusal::MalformedDescription),
        }
    }

    /// The node `id` names, when it is defined before position `before` and
    /// holds a mask: the one door every reader that takes a mask asks, so a
    /// select's condition and an operand of a mask operation are refused alike.
    fn earlier_mask(&self, before: usize, id: ExprId, masks: &Masks) -> Result<&Node, Refusal> {
        let node = self.earlier(before, id)?;
        match masks.holds(id) {
            true => Ok(node),
            false => Err(Refusal::MaskExpected),
        }
    }

    /// `true` when the node holds the same value in every lane: built from
    /// loop-invariant values alone. A shift by a count that differs per lane
    /// has no cheap vector form on every target.
    ///
    /// The walk visits a shared operand once per path to it, so a description
    /// built as a layered DAG costs exponentially many visits; the walk stops
    /// at [`EXPANSION_LIMIT`] with [`Refusal::TooLarge`] and an explicit stack,
    /// so neither the time nor the call depth follows the description.
    fn is_uniform(&self, id: ExprId) -> Result<bool, Refusal> {
        let mut pending = vec![id];
        let mut visited = 0usize;
        while let Some(id) = pending.pop() {
            visited += 1;
            if visited > EXPANSION_LIMIT {
                return Err(Refusal::TooLarge);
            }

            let Some(node) = self.node(id) else {
                return Err(Refusal::MalformedDescription);
            };

            match &node.expr {
                Expr::Invariant => {}
                Expr::Unary { operand, .. } | Expr::Convert { operand } => pending.push(*operand),
                Expr::Binary { lhs, rhs, .. } => {
                    pending.push(*lhs);
                    pending.push(*rhs);
                }
                Expr::Load(_)
                | Expr::Induction
                | Expr::Accumulator(_)
                | Expr::Temp(_)
                | Expr::Compare { .. }
                | Expr::MaskBinary { .. }
                | Expr::MaskNot { .. }
                | Expr::Select { .. }
                | Expr::Opaque(_) => return Ok(false),
            }
        }
        Ok(true)
    }

    fn check_node(&self, index: usize, node: &Node, masks: &Masks) -> Result<(), Refusal> {
        match &node.expr {
            Expr::Opaque(why) => return Err(Refusal::Unsupported(*why)),
            Expr::Induction => return Err(Refusal::InductionUsedAsValue),
            Expr::Accumulator(_) => return Err(Refusal::AccumulatorRead),
            Expr::Load(access) => {
                access.shape()?;
            }
            Expr::Invariant | Expr::Temp(_) => {}
            Expr::Unary { op, operand } => {
                let operand = self.earlier(index, *operand)?;

                if operand.lane != node.lane {
                    return Err(Refusal::MixedLanes);
                }

                match (op, node.lane.is_float()) {
                    (UnaryOp::Complement, true) => return Err(Refusal::BitwiseOnFloat),
                    (UnaryOp::Negate, _) | (UnaryOp::Complement, false) => {}
                }
            }
            Expr::Binary { op, lhs, rhs, trap } => {
                let count = *rhs;
                let lhs = self.earlier(index, *lhs)?;
                let rhs = self.earlier(index, *rhs)?;

                if lhs.lane != node.lane || rhs.lane != node.lane {
                    return Err(Refusal::MixedLanes);
                }

                if *trap == TrapRisk::May {
                    return Err(Refusal::MayTrap);
                }

                if *op == BinaryOp::Rem && node.lane.is_float() {
                    return Err(Refusal::RemainderOnFloat);
                }

                if op.is_bitwise() && node.lane.is_float() {
                    return Err(Refusal::BitwiseOnFloat);
                }

                if op.is_shift() && !self.is_uniform(count)? {
                    return Err(Refusal::ShiftCountVaries);
                }
            }
            Expr::Compare { lhs, rhs, .. } => {
                let lhs = self.earlier(index, *lhs)?;
                let rhs = self.earlier(index, *rhs)?;

                if lhs.lane != rhs.lane || lhs.lane != node.lane {
                    return Err(Refusal::MixedLanes);
                }
            }
            Expr::Select {
                condition,
                taken,
                otherwise,
            } => {
                let condition = self.earlier_mask(index, *condition, masks)?;
                let taken = self.earlier(index, *taken)?;
                let otherwise = self.earlier(index, *otherwise)?;

                if taken.lane != node.lane || otherwise.lane != node.lane {
                    return Err(Refusal::MixedLanes);
                }

                if !condition.lane.has_width_of(node.lane) {
                    return Err(Refusal::MaskWidthMismatch);
                }
            }
            Expr::MaskBinary { lhs, rhs, .. } => {
                let lhs = self.earlier_mask(index, *lhs, masks)?;
                let rhs = self.earlier_mask(index, *rhs, masks)?;

                if !lhs.lane.has_width_of(node.lane) || !rhs.lane.has_width_of(node.lane) {
                    return Err(Refusal::MaskWidthMismatch);
                }
            }
            Expr::MaskNot { operand } => {
                let operand = self.earlier_mask(index, *operand, masks)?;

                if !operand.lane.has_width_of(node.lane) {
                    return Err(Refusal::MaskWidthMismatch);
                }
            }
            Expr::Convert { operand } => {
                let operand = self.earlier(index, *operand)?;

                if !operand.lane.has_packed_conversion_to(node.lane) {
                    return Err(Refusal::ConversionWithoutPackedForm);
                }
            }
        }

        match node.lane.is_vectorisable() {
            true => Ok(()),
            false => Err(Refusal::LaneNotVectorisable),
        }
    }

    /// Every float addition with a product operand, when the contract fuses.
    fn fused_multiply_adds(&self) -> Vec<FusedMultiplyAdd> {
        let is_product = |id: ExprId| {
            self.node(id).is_some_and(|node| {
                matches!(
                    node.expr,
                    Expr::Binary {
                        op: BinaryOp::Mul,
                        ..
                    }
                )
            })
        };

        let mut fused = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let Expr::Binary {
                op: BinaryOp::Add,
                lhs,
                rhs,
                ..
            } = &node.expr
            else {
                continue;
            };

            if !node.lane.is_float() {
                continue;
            }

            let Ok(position) = u32::try_from(index) else {
                continue;
            };

            let add = ExprId(position);
            match (is_product(*lhs), is_product(*rhs)) {
                (true, _) => fused.push(FusedMultiplyAdd {
                    add,
                    product: *lhs,
                    addend: *rhs,
                }),
                (false, true) => fused.push(FusedMultiplyAdd {
                    add,
                    product: *rhs,
                    addend: *lhs,
                }),
                (false, false) => {}
            }
        }
        fused
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectorize::description::{Counter, Residual, Start, Trip};
    use crate::vectorize::lane::{Lane, LaneClass};

    /// A 32-bit signed lane.
    const LANE: Lane = Lane {
        bits: 32,
        class: LaneClass::Signed,
    };

    /// An id past the arena's end.
    const MISSING_NODE: ExprId = ExprId(7);

    fn loop_of(nodes: Vec<Node>) -> Loop {
        Loop {
            trip: Trip::Runtime,
            start: Start::Literal(0),
            counter: Counter::Signed { bits: 32 },
            bounds: Bounds::Stable,
            residual: Residual::ScalarOnly,
            nodes,
            stmts: Vec::new(),
            distinct: Vec::new(),
        }
    }

    #[test]
    fn test_is_uniform_an_id_naming_nothing_is_malformed_not_varying() {
        let loop_ = loop_of(Vec::new());
        assert_eq!(
            loop_.is_uniform(MISSING_NODE),
            Err(Refusal::MalformedDescription)
        );
    }

    #[test]
    fn test_is_uniform_an_invariant_node_is_uniform() {
        let loop_ = loop_of(vec![Node {
            expr: Expr::Invariant,
            lane: LANE,
        }]);
        assert_eq!(loop_.is_uniform(ExprId(0)), Ok(true));
    }
}
