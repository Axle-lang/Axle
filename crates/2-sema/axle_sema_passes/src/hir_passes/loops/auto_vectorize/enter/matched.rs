//! A `match` over an integer or a comparison, described as selects.
//!
//! Entry: a `match` expression of the loop body. Exit: the node of the chain,
//! or an `Opaque` node the engine refuses by name. The engine already holds
//! what a choice among arms needs — a comparison and a two-way select — so the
//! arms are not given a node of their own: a second place for "the first arm
//! that matches wins" would be a second rule to keep equal to the first.
//!
//! ```text
//!   match k { 0 => a, 1 => b, _ => c }      ──►  Select(k == 0, a, Select(k == 1, b, c))
//!   match x < y { true => a, false => b }   ──►  Select(x < y, a, b)
//! ```
//!
//! The nesting is the order of the arms: the arm written first is the outermost
//! test, so a pattern that an earlier one overlaps is never the answer, as in
//! the scalar `match`. Only what the lanes can compute is described: integer
//! literals and a closing catch-all over an integer key, or the two flags over
//! a comparison; no guard, no binding, every arm a pure expression the rest of
//! the entry door describes.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
use axle_hir::pattern::HirPattern;

use axle_sema_kernel::vectorize::{CompareOp, Expr, ExprId, Lane, Unsupported};

use super::describer::Describer;
use crate::hir_passes::loops::auto_vectorize::lane;

/// The most arms a described `match` may have. The vector body repeats the key
/// and nests one select per arm, so a longer chain costs more than the lanes
/// repay.
const MAX_MATCH_ARMS: usize = 16;

/// What one arm tests.
enum Test {
    /// The key equals this integer.
    Literal(i128),
    /// The scrutinee, a comparison, has this truth value.
    Flag(bool),
    /// Any key: the arm that closes the chain.
    Always,
}

impl Test {
    /// The test an arm states, or `None` when its pattern or guard has no lane
    /// form.
    fn of(arm: &HirMatchArm) -> Option<Test> {
        if arm.guard.is_some() {
            return None;
        }

        match &arm.pattern {
            HirPattern::IntLiteral(value) => Some(Test::Literal(*value)),
            HirPattern::BoolLiteral(flag) => Some(Test::Flag(*flag)),
            HirPattern::Wildcard => Some(Test::Always),
            HirPattern::Binding(_)
            | HirPattern::CharLiteral(_)
            | HirPattern::StringLiteral { .. }
            | HirPattern::NullLiteral
            | HirPattern::IntRange { .. }
            | HirPattern::ConstEq { .. }
            | HirPattern::Or(_)
            | HirPattern::Struct { .. }
            | HirPattern::EnumVariant { .. }
            | HirPattern::Unsupported(_) => None,
        }
    }
}

/// The arms a chain keeps, each with the value it answers.
type ChainArms<'m> = Vec<(Test, &'m HirExpr)>;

impl Describer<'_> {
    /// The node standing for the `match` expression `e`, whose payload is `m`.
    pub(super) fn matched(&mut self, e: &HirExpr, m: &HirMatch) -> ExprId {
        let Some(lane) = lane::of_type(&e.ty) else {
            return self.opaque(Unsupported::ElementType);
        };

        let Some(arms) = Self::chain_arms(m) else {
            return self.opaque(Unsupported::Expression);
        };

        match matches!(m.scrutinee.ty, HirType::Bool) {
            true => self.flag_select(m, &arms, lane),
            false => self.literal_chain(e, m, &arms, lane),
        }
    }

    /// `match comparison { true => a, false => b }` as one select. The flags may
    /// come in either order, and the second arm may be the catch-all.
    fn flag_select(&mut self, m: &HirMatch, arms: &ChainArms<'_>, lane: Lane) -> ExprId {
        let (taken, otherwise) = match arms.as_slice() {
            [(Test::Flag(flag), first), (Test::Flag(other), second)] if flag != other => {
                Self::by_flag(*flag, first, second)
            }
            [(Test::Flag(flag), first), (Test::Always, second)] => {
                Self::by_flag(*flag, first, second)
            }
            _ => return self.opaque(Unsupported::Expression),
        };

        let condition = self.condition(&m.scrutinee);
        let taken = self.expr(taken);
        let otherwise = self.expr(otherwise);
        if self.lane_of(taken) != lane || self.lane_of(otherwise) != lane {
            return self.opaque(Unsupported::ElementType);
        }
        self.push(
            Expr::Select {
                condition,
                taken,
                otherwise,
            },
            lane,
        )
    }

    /// The value the comparison selects when it holds, and the one it selects
    /// otherwise, given that `first` answers the `flag` side.
    fn by_flag<'m>(
        flag: bool,
        first: &'m HirExpr,
        second: &'m HirExpr,
    ) -> (&'m HirExpr, &'m HirExpr) {
        match flag {
            true => (first, second),
            false => (second, first),
        }
    }

    /// `match key { 0 => a, 1 => b, _ => c }` as nested selects over `key == literal`.
    fn literal_chain(
        &mut self,
        e: &HirExpr,
        m: &HirMatch,
        arms: &ChainArms<'_>,
        lane: Lane,
    ) -> ExprId {
        let Some(key_lane) = lane::of_type(&m.scrutinee.ty).filter(|key| key.is_integer()) else {
            return self.opaque(Unsupported::ElementType);
        };

        let key = self.expr(&m.scrutinee);
        if self.lane_of(key) != key_lane {
            return self.opaque(Unsupported::ElementType);
        }

        let mut values = Vec::with_capacity(arms.len());
        for (_, body) in arms {
            let value = self.expr(body);
            if self.lane_of(value) != lane {
                return self.opaque(Unsupported::ElementType);
            }
            values.push(value);
        }

        let mut chosen = None;
        for ((test, _), value) in arms.iter().zip(values).rev() {
            chosen = Some(match (test, chosen) {
                (Test::Always, _) => value,
                (Test::Literal(literal), Some(otherwise)) => {
                    if !key_lane.can_hold(*literal) {
                        return self.opaque(Unsupported::Expression);
                    }

                    let operand = HirExpr::new(
                        HirNodeId::SYNTHETIC,
                        e.span,
                        m.scrutinee.ty.clone(),
                        HirExprKind::IntLiteral(*literal),
                    );
                    let wanted = self.invariant(&operand);
                    let condition = self.push(
                        Expr::Compare {
                            op: CompareOp::Eq,
                            lhs: key,
                            rhs: wanted,
                        },
                        key_lane,
                    );
                    self.push(
                        Expr::Select {
                            condition,
                            taken: value,
                            otherwise,
                        },
                        lane,
                    )
                }
                (Test::Literal(_), None) | (Test::Flag(_), _) => {
                    return self.opaque(Unsupported::Expression)
                }
            });
        }

        match chosen {
            Some(chain) => chain,
            None => self.opaque(Unsupported::Expression),
        }
    }

    /// The arms the chain keeps, in order, ending at the catch-all when there is
    /// one. `None` when an arm up to it has no lane form, there is no arm, or
    /// the chain is longer than [`MAX_MATCH_ARMS`]. Arms written after the
    /// catch-all are never reached, so they are not described. A chain over an
    /// integer key must end at the catch-all, which the chain's own fold checks.
    fn chain_arms(m: &HirMatch) -> Option<ChainArms<'_>> {
        let mut arms = Vec::new();

        for arm in &m.arms {
            let test = Test::of(arm)?;
            let closes = matches!(test, Test::Always);
            arms.push((test, &arm.body));
            if arms.len() > MAX_MATCH_ARMS {
                return None;
            }

            if closes {
                break;
            }
        }
        (!arms.is_empty()).then_some(arms)
    }
}
