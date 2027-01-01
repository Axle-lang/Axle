//! The abstract loop a caller describes to the vectoriser.
//!
//! Entry: the caller's one translation of its own loop into this vocabulary.
//! Exit: a [`Loop`] the engine reads and never mutates. The vocabulary is the
//! loop's *meaning* — same-index accesses at a constant offset, loop-invariant
//! values, lane-wise operations, temporaries, selects, stores, reductions —
//! never the caller's syntax, so the verdict cannot depend on how a statement
//! was spelled.
//!
//! Expressions live in an arena: a node refers to earlier nodes by [`ExprId`],
//! so a description is acyclic by construction and the engine checks the
//! ordering instead of trusting it.

use crate::induction::LevelId;

use super::access::Access;
use super::lane::Lane;
use super::operators::{BinaryOp, CompareOp, MaskOp, TrapRisk, UnaryOp};

/// The one loop level a description has. Every index is a [`crate::induction::Recurrence`] over it.
pub const INDUCTION_LEVEL: LevelId = LevelId(0);

/// Names one buffer the loop reads or writes, in the caller's numbering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BufferId(pub u32);

/// Names one node of the expression arena: its position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExprId(pub u32);

/// Names one `let` temporary of the loop body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TempId(pub u32);

/// Names one accumulator a reduction folds into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccumulatorId(pub u32);

/// An opaque loop-invariant term of an index, in the caller's numbering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IndexKey(pub u32);

/// How many iterations the loop runs, as far as the caller can prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trip {
    /// Not known before the loop runs.
    Runtime,
    /// Exactly this many iterations (0 for a reversed or empty range).
    Constant(u64),
}

/// The induction's first value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Not a literal.
    Unknown,
    /// A literal the caller can write into a guard.
    Literal(i64),
}

/// Whether the loop's bounds may be read once per shape the rewrite emits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bounds {
    /// A bound is a pure read the body never writes: duplicating it is safe.
    Stable,
    /// The body writes a local a bound reads, so a later read sees another value.
    WrittenByLoop,
    /// A bound could carry an effect, so it cannot be evaluated again.
    NotDuplicable,
}

/// Whether the iterations after the last full vector may be replayed rather
/// than run one by one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Residual {
    /// The caller's installation needs the scalar remainder.
    ScalarOnly,
    /// The caller can place an extra, overlapping vector at the end.
    MayOverlap,
}

/// What the scalar access owed, and what it proved about its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardOwed {
    /// The scalar access carried no guard to restate, and nothing is known of
    /// where its index lands: a raw pointer, a proof elsewhere, a waiver.
    Nothing,
    /// The scalar access was guarded: the vector loop restates it once, up front.
    Precheck,
    /// The scalar access was guarded, and a literal span inside the buffer's
    /// constant count proves every index in range: nothing to restate, and the
    /// indices are known to lie inside the buffer.
    Proven,
}

impl GuardOwed {
    /// The verdict of one access written in two places that must agree, as the
    /// arms of a conditional store: a guard owed by either is owed, and the
    /// indices are proven in range only when both arms say so.
    pub fn joined(self, other: GuardOwed) -> GuardOwed {
        match (self, other) {
            (GuardOwed::Precheck, _) | (_, GuardOwed::Precheck) => GuardOwed::Precheck,
            (GuardOwed::Proven, GuardOwed::Proven) => GuardOwed::Proven,
            (GuardOwed::Nothing, _) | (_, GuardOwed::Nothing) => GuardOwed::Nothing,
        }
    }

    /// `true` when the index of the access is known to lie inside its buffer,
    /// by the guard the vector loop restates or by a literal span.
    pub fn covers_the_range(self) -> bool {
        match self {
            GuardOwed::Precheck | GuardOwed::Proven => true,
            GuardOwed::Nothing => false,
        }
    }
}

/// The integer type the induction counts in, as far as an index built from it
/// can claim not to wrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// A signed integer of this many bits.
    Signed {
        /// Width of the counter.
        bits: u32,
    },
    /// Any other counter: no claim about its arithmetic is made.
    Other,
}

/// What the caller could not express in this vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// An expression form the vocabulary has no node for.
    Expression,
    /// An operator the vocabulary has no lane-wise form for.
    Operator,
    /// An integer operation that traps on the element that overflows: a lane
    /// computes modulo its width and cannot report which element left it.
    CheckedArithmetic,
    /// A call.
    Call,
    /// A statement the vocabulary has no form for.
    Statement,
    /// An element type with no vector lane.
    ElementType,
    /// An index the caller could not state as a recurrence.
    Index,
    /// A `bool` read as a test that no comparison computes for the lanes:
    /// reassigned, bound to something no comparison computes, or a value the
    /// loop never writes, which is one answer for every lane.
    Flag,
}

/// A lane-wise value, with the lane it computes in.
#[derive(Clone, Debug)]
pub struct Node {
    /// What the node computes.
    pub expr: Expr,
    /// The lane the node's value is in. A comparison names the lane it reads.
    pub lane: Lane,
}

/// What one node of the arena computes.
#[derive(Clone, Debug)]
pub enum Expr {
    /// A load at a constant offset from the induction, or one member of a
    /// record loaded whole and split across lanes.
    Load(Access),
    /// A value the loop never writes, broadcast to every lane.
    Invariant,
    /// The induction itself used as a value.
    Induction,
    /// A read of an accumulator, which changes every iteration.
    Accumulator(AccumulatorId),
    /// A read of a temporary a `let` statement defined.
    Temp(TempId),
    /// A unary operation.
    Unary {
        /// The operator.
        op: UnaryOp,
        /// Its operand.
        operand: ExprId,
    },
    /// A binary operation; both operands are in the node's lane.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// Left operand.
        lhs: ExprId,
        /// Right operand.
        rhs: ExprId,
        /// Whether a lane the scalar loop would skip could trap.
        trap: TrapRisk,
    },
    /// A comparison of two values of one lane, producing a mask; only a select
    /// or another mask operation may consume it. The node's lane is the lane
    /// the two operands are compared in.
    Compare {
        /// The relation.
        op: CompareOp,
        /// Left operand.
        lhs: ExprId,
        /// Right operand.
        rhs: ExprId,
    },
    /// `condition ? taken : otherwise`, both arms evaluated.
    Select {
        /// A mask: a [`Expr::Compare`], a mask operation over masks, or a
        /// temporary bound to one.
        condition: ExprId,
        /// The value where the condition holds.
        taken: ExprId,
        /// The value elsewhere.
        otherwise: ExprId,
    },
    /// Two masks joined lane by lane: the lanes where both hold, or where
    /// either does. A mask has a width and no class, so the join and its
    /// operands agree on `Lane::bits` and on nothing else.
    MaskBinary {
        /// How the two join.
        op: MaskOp,
        /// Left mask.
        lhs: ExprId,
        /// Right mask.
        rhs: ExprId,
    },
    /// The lanes where a mask does not hold.
    MaskNot {
        /// The mask negated.
        operand: ExprId,
    },
    /// The operand converted to the node's lane, integers only.
    Convert {
        /// The value converted.
        operand: ExprId,
    },
    /// A form the caller could not express.
    Opaque(Unsupported),
}

impl Expr {
    /// The nodes this one reads, in operand order.
    pub fn operands(&self) -> Vec<ExprId> {
        match self {
            Expr::Load(_)
            | Expr::Invariant
            | Expr::Induction
            | Expr::Accumulator(_)
            | Expr::Temp(_)
            | Expr::Opaque(_) => Vec::new(),
            Expr::Unary { operand, .. } | Expr::MaskNot { operand } | Expr::Convert { operand } => {
                vec![*operand]
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::Compare { lhs, rhs, .. }
            | Expr::MaskBinary { lhs, rhs, .. } => vec![*lhs, *rhs],
            Expr::Select {
                condition,
                taken,
                otherwise,
            } => vec![*condition, *taken, *otherwise],
        }
    }
}

/// How a reduction folds one lane value into its accumulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReduceOp {
    /// `acc + x`.
    Add,
    /// `acc * x`.
    Mul,
    /// `acc & x`.
    And,
    /// `acc | x`.
    Or,
    /// `acc ^ x`.
    Xor,
    /// The smaller of `acc` and `x`.
    Min,
    /// The larger of `acc` and `x`.
    Max,
}

impl ReduceOp {
    /// `true` when folding a value in twice changes nothing, so every lane may
    /// start from the accumulator's own value instead of an identity.
    pub fn is_idempotent(self) -> bool {
        matches!(
            self,
            ReduceOp::And | ReduceOp::Or | ReduceOp::Min | ReduceOp::Max
        )
    }

    /// `true` for the operators defined on integer bits only.
    pub fn is_bitwise(self) -> bool {
        matches!(self, ReduceOp::And | ReduceOp::Or | ReduceOp::Xor)
    }
}

/// One statement of the loop body, in order.
#[derive(Clone, Debug)]
pub enum Stmt {
    /// `let temp = value`.
    Let {
        /// The temporary defined.
        temp: TempId,
        /// What it holds.
        value: ExprId,
    },
    /// `buffer[i] = value`, at offset zero.
    Store {
        /// The destination.
        access: Access,
        /// The value stored.
        value: ExprId,
    },
    /// `accumulator = accumulator op operand`.
    Reduce {
        /// The accumulator folded into.
        accumulator: AccumulatorId,
        /// The fold.
        op: ReduceOp,
        /// The lane value folded in.
        operand: ExprId,
    },
    /// A statement the caller could not express.
    Unsupported(Unsupported),
}

/// Two buffers the caller proved never overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DistinctPair {
    /// One buffer.
    pub first: BufferId,
    /// The other.
    pub second: BufferId,
}

/// The whole loop.
#[derive(Clone, Debug)]
pub struct Loop {
    /// The iteration count.
    pub trip: Trip,
    /// The induction's first value.
    pub start: Start,
    /// The type the induction counts in.
    pub counter: Counter,
    /// Whether the bounds may be read again.
    pub bounds: Bounds,
    /// Whether an overlapping final vector may replace the scalar remainder.
    pub residual: Residual,
    /// The expression arena.
    pub nodes: Vec<Node>,
    /// The body, in order.
    pub stmts: Vec<Stmt>,
    /// The buffer pairs proven disjoint; every other pair may overlap.
    pub distinct: Vec<DistinctPair>,
}

impl Loop {
    /// The node `id` names, when it names one.
    pub fn node(&self, id: ExprId) -> Option<&Node> {
        self.nodes.get(usize::try_from(id.0).ok()?)
    }

    /// `true` unless the caller proved `a` and `b` are different storage.
    pub fn may_alias(&self, a: BufferId, b: BufferId) -> bool {
        a == b
            || !self.distinct.iter().any(|pair| {
                (pair.first == a && pair.second == b) || (pair.first == b && pair.second == a)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_FOLD: [ReduceOp; 7] = [
        ReduceOp::Add,
        ReduceOp::Mul,
        ReduceOp::And,
        ReduceOp::Or,
        ReduceOp::Xor,
        ReduceOp::Min,
        ReduceOp::Max,
    ];

    #[test]
    fn test_guard_owed_joined_owes_what_either_arm_owes() {
        assert_eq!(
            GuardOwed::Nothing.joined(GuardOwed::Precheck),
            GuardOwed::Precheck
        );
        assert_eq!(
            GuardOwed::Proven.joined(GuardOwed::Precheck),
            GuardOwed::Precheck
        );
    }

    #[test]
    fn test_guard_owed_joined_proves_the_range_only_when_both_arms_do() {
        assert_eq!(
            GuardOwed::Proven.joined(GuardOwed::Proven),
            GuardOwed::Proven
        );
        assert_eq!(
            GuardOwed::Proven.joined(GuardOwed::Nothing),
            GuardOwed::Nothing
        );
        assert!(!GuardOwed::Nothing.covers_the_range());
        assert!(GuardOwed::Proven.covers_the_range());
    }

    #[test]
    fn test_loop_may_alias_is_true_unless_proven_distinct() {
        let described = Loop {
            trip: Trip::Runtime,
            start: Start::Unknown,
            counter: Counter::Other,
            bounds: Bounds::Stable,
            residual: Residual::ScalarOnly,
            nodes: Vec::new(),
            stmts: Vec::new(),
            distinct: vec![DistinctPair {
                first: BufferId(0),
                second: BufferId(1),
            }],
        };
        assert!(described.may_alias(BufferId(0), BufferId(0)));
        assert!(!described.may_alias(BufferId(1), BufferId(0)));
        assert!(described.may_alias(BufferId(0), BufferId(2)));
    }

    #[test]
    fn test_reduce_op_idempotent_holds_for_the_folds_that_repeat_harmlessly() {
        let idempotent: Vec<ReduceOp> = EVERY_FOLD
            .into_iter()
            .filter(|op| op.is_idempotent())
            .collect();
        assert_eq!(
            idempotent,
            [ReduceOp::And, ReduceOp::Or, ReduceOp::Min, ReduceOp::Max]
        );
    }

    #[test]
    fn test_reduce_op_xor_is_bitwise_but_not_idempotent() {
        assert!(ReduceOp::Xor.is_bitwise());
        assert!(!ReduceOp::Xor.is_idempotent());
    }

    #[test]
    fn test_reduce_op_min_and_max_are_idempotent_but_not_bitwise() {
        for op in [ReduceOp::Min, ReduceOp::Max] {
            assert!(op.is_idempotent(), "{op:?}");
            assert!(!op.is_bitwise(), "{op:?}");
        }
    }

    #[test]
    fn test_reduce_op_bitwise_is_the_three_bit_folds() {
        let bitwise: Vec<ReduceOp> = EVERY_FOLD
            .into_iter()
            .filter(|op| op.is_bitwise())
            .collect();
        assert_eq!(bitwise, [ReduceOp::And, ReduceOp::Or, ReduceOp::Xor]);
    }

    #[test]
    fn test_guard_owed_joined_takes_the_guard_of_either_arm() {
        assert_eq!(
            GuardOwed::Precheck.joined(GuardOwed::Nothing),
            GuardOwed::Precheck
        );
        assert_eq!(
            GuardOwed::Nothing.joined(GuardOwed::Precheck),
            GuardOwed::Precheck
        );
        assert_eq!(
            GuardOwed::Precheck.joined(GuardOwed::Proven),
            GuardOwed::Precheck
        );
    }

    #[test]
    fn test_guard_owed_covers_the_range_for_a_restated_or_proven_guard_only() {
        assert!(GuardOwed::Precheck.covers_the_range());
        assert!(GuardOwed::Proven.covers_the_range());
        assert!(!GuardOwed::Nothing.covers_the_range());
    }
}
