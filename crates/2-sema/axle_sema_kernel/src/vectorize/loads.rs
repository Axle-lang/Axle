//! What the tree of one statement reads: the loads it makes and the
//! temporaries it names.
//!
//! Entry: a [`Loop`] and the root of one statement's expression. Exit: a
//! [`Reach`] holding each load with the place it sits at and whether it is
//! evaluated for lanes the scalar loop skips, or a refusal when the description
//! names a node that does not exist or is too large to walk.

use super::access::AccessShape;
use super::description::{BufferId, Expr, ExprId, GuardOwed, Loop, TempId};
use super::lane::Lane;
use super::refusal::Refusal;

/// The most nodes one walk of an expression tree may visit; a bound, not a
/// shape, so a description built as a heavily shared DAG still terminates.
pub(super) const EXPANSION_LIMIT: usize = 1 << 14;

/// One load found in a statement's tree.
#[derive(Clone, Copy, Debug)]
pub(super) struct LoadSite {
    /// The buffer read.
    pub buffer: BufferId,
    /// Where the read sits relative to the induction.
    pub shape: AccessShape,
    /// What the scalar read owed.
    pub guard: GuardOwed,
    /// Under a select arm or the right clause of a joined mask, so evaluated
    /// for lanes the scalar loop skips.
    pub speculative: bool,
}

/// A load and the position of the statement it runs in.
#[derive(Debug)]
pub(super) struct PlacedLoad {
    /// The statement's position in the body.
    pub position: usize,
    /// The load.
    pub site: LoadSite,
}

/// A store and the position of the statement it runs in.
#[derive(Debug)]
pub(super) struct PlacedStore {
    /// The statement's position in the body.
    pub position: usize,
    /// The buffer written.
    pub buffer: BufferId,
}

/// What one statement's tree reads.
pub(super) struct Reach {
    /// Every load of the tree.
    pub loads: Vec<LoadSite>,
    /// Every temporary the tree names, with the lane it reads it in.
    pub temps: Vec<(TempId, Lane)>,
}

/// What the tree under `root` loads and which temporaries it reads. Loads under
/// a select arm or the right clause of a joined mask are marked: both are
/// evaluated for every lane.
pub(super) fn reach(loop_: &Loop, root: ExprId) -> Result<Reach, Refusal> {
    let mut found = Reach {
        loads: Vec::new(),
        temps: Vec::new(),
    };

    let mut pending = vec![(root, false)];
    let mut visited = 0usize;
    while let Some((id, speculative)) = pending.pop() {
        visited += 1;
        if visited > EXPANSION_LIMIT {
            return Err(Refusal::TooLarge);
        }

        let node = loop_.node(id).ok_or(Refusal::MalformedDescription)?;
        match &node.expr {
            Expr::Load(access) => found.loads.push(LoadSite {
                buffer: access.buffer,
                shape: access.shape()?,
                guard: access.guard,
                speculative,
            }),
            Expr::Temp(temp) => found.temps.push((*temp, node.lane)),
            Expr::Select {
                condition,
                taken,
                otherwise,
            } => {
                pending.push((*condition, speculative));
                pending.push((*taken, true));
                pending.push((*otherwise, true));
            }
            Expr::MaskBinary { lhs, rhs, .. } => {
                pending.push((*lhs, speculative));
                pending.push((*rhs, true));
            }
            Expr::Invariant
            | Expr::Induction
            | Expr::Accumulator(_)
            | Expr::Opaque(_)
            | Expr::MaskNot { .. }
            | Expr::Unary { .. }
            | Expr::Binary { .. }
            | Expr::Compare { .. }
            | Expr::Convert { .. } => {
                for operand in node.expr.operands() {
                    pending.push((operand, speculative));
                }
            }
        }
    }

    Ok(found)
}
