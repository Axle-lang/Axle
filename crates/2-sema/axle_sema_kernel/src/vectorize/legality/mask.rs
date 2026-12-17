//! Which nodes of a loop hold a mask, and where a mask may be read.
//!
//! Entry: a [`Loop`] whose nodes may include comparisons, mask operations and
//! temporaries bound to either. Exit: a [`Masks`] saying, per node, whether the
//! lanes it computes are a mask, and the refusal of a loop that reads a mask as
//! a number.
//!
//! A mask is not a value of any lane: it has no number to store, add or
//! reduce, so the places it may stand are the three that take one.
//!
//! | A mask is read by | |
//! |---|---|
//! | a select, as its condition | the lanes that take the first arm |
//! | a mask operation ([`Expr::MaskBinary`], [`Expr::MaskNot`]) | the masks it joins or negates |
//! | a `let`, which names it | later reads are the temporary |
//!
//! Every other reader — an arm, an operand, a stored or reduced value — is
//! [`Refusal::MaskUsedAsValue`].
//!
//! A mask has a width and no class: the lane of a mask node says how wide its
//! vector is, and masks join, negate and select by width alone, whatever the
//! classes of the comparisons that made them.

use std::collections::HashMap;

use crate::vectorize::description::{Expr, ExprId, Loop, Stmt, TempId};
use crate::vectorize::refusal::Refusal;

/// For every node of a loop, whether it holds a mask.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::vectorize) struct Masks {
    /// One flag per node, in arena order.
    flags: Vec<bool>,
    /// How many nodes compute a mask, as against naming one.
    computed: usize,
}

impl Masks {
    /// Whether the node `id` holds a mask; `false` for an id that names
    /// nothing.
    #[must_use]
    pub(in crate::vectorize) fn holds(&self, id: ExprId) -> bool {
        usize::try_from(id.0)
            .ok()
            .and_then(|at| self.flags.get(at))
            .copied()
            .unwrap_or(false)
    }

    /// How many masks the loop computes: each comparison and each join or
    /// negation builds one, where a read of a named mask builds nothing.
    #[must_use]
    pub(in crate::vectorize) fn computed(&self) -> usize {
        self.computed
    }
}

impl Loop {
    /// Which nodes hold a mask: a comparison or a mask operation always does, a
    /// temporary does when the `let` that defines it binds a mask.
    ///
    /// A temporary read before its definition, or one never defined, holds no
    /// mask here; the statement checks refuse such a loop. A temporary defined
    /// twice is named by its first `let`, and the statement checks refuse the
    /// second.
    pub(in crate::vectorize) fn masks(&self) -> Masks {
        let mut bound: HashMap<TempId, ExprId> = HashMap::new();
        for stmt in &self.stmts {
            match stmt {
                Stmt::Let { temp, value } => {
                    bound.entry(*temp).or_insert(*value);
                }
                Stmt::Store { .. } | Stmt::Reduce { .. } | Stmt::Unsupported(_) => {}
            }
        }

        let mut masks = Masks::default();
        for node in &self.nodes {
            let holds = match &node.expr {
                Expr::Compare { .. } | Expr::MaskBinary { .. } | Expr::MaskNot { .. } => {
                    masks.computed += 1;
                    true
                }
                Expr::Temp(temp) => bound.get(temp).is_some_and(|value| masks.holds(*value)),
                Expr::Load(_)
                | Expr::Invariant
                | Expr::Induction
                | Expr::Accumulator(_)
                | Expr::Unary { .. }
                | Expr::Binary { .. }
                | Expr::Select { .. }
                | Expr::Convert { .. }
                | Expr::Opaque(_) => false,
            };
            masks.flags.push(holds);
        }

        masks
    }

    /// A mask is read only by a select's condition, another mask operation or a
    /// `let`: never as an arm, an operand, a stored value or a reduced one.
    pub(in crate::vectorize) fn check_mask_uses(&self, masks: &Masks) -> Result<(), Refusal> {
        for node in &self.nodes {
            let read_as_value = match &node.expr {
                Expr::Select {
                    taken, otherwise, ..
                } => masks.holds(*taken) || masks.holds(*otherwise),
                Expr::MaskBinary { .. } | Expr::MaskNot { .. } => false,
                other => other.operands().into_iter().any(|id| masks.holds(id)),
            };

            if read_as_value {
                return Err(Refusal::MaskUsedAsValue);
            }
        }

        for stmt in &self.stmts {
            let value = match stmt {
                Stmt::Store { value, .. } => Some(*value),
                Stmt::Reduce { operand, .. } => Some(*operand),
                Stmt::Let { .. } | Stmt::Unsupported(_) => None,
            };

            if value.is_some_and(|id| masks.holds(id)) {
                return Err(Refusal::MaskUsedAsValue);
            }
        }

        Ok(())
    }
}
