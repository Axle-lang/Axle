//! The state one translation of a HIR loop into the engine's description keeps.
//!
//! Entry: built once per candidate loop by the entry door. Exit: its arena,
//! statements and side tables become the [`axle_sema_kernel::vectorize::Loop`] and
//! the [`super::super::site::LoopSite`]. Every method that records a node is
//! total — a form it cannot express is recorded as an `Opaque` node, never
//! dropped — so the engine, not this file, decides the loop stays scalar.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirLocal;
use axle_hir::query::BindingWrites;

use axle_sema_facts::place::counts::BufferCounts;
use axle_sema_kernel::induction::Recurrence;
use axle_sema_kernel::vectorize::{
    AccumulatorId, BufferId, Expr, ExprId, IndexKey, Lane, Node, Stmt, TempId, Unsupported,
};

use crate::hir_passes::loops::auto_vectorize::bounds::{BufferSite, LaneSpan};
use crate::hir_passes::loops::auto_vectorize::site::AccumulatorSite;

/// Whose value an opaque index term stands for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum KeyOwner {
    Local(LocalId),
    Param(ParamId),
}

/// A temporary one `let` of the loop defines.
#[derive(Clone, Copy, Debug)]
pub(super) struct Temporary {
    /// Its name in the engine's description.
    pub(super) id: TempId,
    /// The lane a mask is read in — that of the comparison it was bound to,
    /// since a `bool` has none of its own — or `None` for a number.
    pub(super) mask_lane: Option<Lane>,
}

/// A position in an arena or table, as the `u32` an id wraps. An arena that
/// outgrows `u32` saturates: the engine's expansion bound refuses such a body
/// long before.
pub(super) fn id_of(position: usize) -> u32 {
    u32::try_from(position).unwrap_or(u32::MAX)
}

/// One loop being described.
pub(super) struct Describer<'a> {
    pub(super) induction: LocalId,
    pub(super) written: BindingWrites,
    pub(super) span: LaneSpan<'a>,
    pub(super) counts: &'a BufferCounts,
    pub(super) locals: &'a [HirLocal],
    pub(super) nodes: Vec<Node>,
    pub(super) stmts: Vec<Stmt>,
    pub(super) invariants: HashMap<ExprId, HirExpr>,
    pub(super) buffers: Vec<BufferSite>,
    pub(super) keys: HashMap<KeyOwner, IndexKey>,
    /// The temporaries the loop's `let`s define, by the local that names them.
    pub(super) temps: HashMap<LocalId, Temporary>,
    /// The locals that name an index (`let t = 3 * i`), each as the recurrence
    /// it stands for. They are read through an index and nowhere else, and the
    /// vector loop never computes them.
    pub(super) index_aliases: HashMap<LocalId, Recurrence<IndexKey>>,
    pub(super) accumulators: HashMap<LocalId, AccumulatorId>,
    pub(super) accumulator_sites: Vec<AccumulatorSite>,
    /// The index of every access whose guard the vector loop restates.
    pub(super) prechecked: HashSet<HirNodeId>,
}

impl<'a> Describer<'a> {
    /// A describer for the loop over `induction` spanning `span`.
    pub(super) fn new(
        induction: LocalId,
        written: BindingWrites,
        span: LaneSpan<'a>,
        counts: &'a BufferCounts,
        locals: &'a [HirLocal],
    ) -> Self {
        Self {
            induction,
            written,
            span,
            counts,
            locals,
            nodes: Vec::new(),
            stmts: Vec::new(),
            invariants: HashMap::new(),
            buffers: Vec::new(),
            keys: HashMap::new(),
            temps: HashMap::new(),
            index_aliases: HashMap::new(),
            accumulators: HashMap::new(),
            accumulator_sites: Vec::new(),
            prechecked: HashSet::new(),
        }
    }

    /// Append a node and name it.
    pub(super) fn push(&mut self, expr: Expr, lane: Lane) -> ExprId {
        self.nodes.push(Node { expr, lane });
        ExprId(id_of(self.nodes.len() - 1))
    }

    /// Append a node standing for a form the vocabulary cannot express.
    pub(super) fn opaque(&mut self, why: Unsupported) -> ExprId {
        self.push(Expr::Opaque(why), Lane::NONE)
    }

    /// The lane of a node already recorded.
    pub(super) fn lane_of(&self, id: ExprId) -> Lane {
        usize::try_from(id.0)
            .ok()
            .and_then(|at| self.nodes.get(at))
            .map_or(Lane::NONE, |node| node.lane)
    }

    /// The buffer `receiver` names, recorded on first sight.
    pub(super) fn buffer_of(&mut self, receiver: &HirExpr, len_source: HirLenSource) -> BufferId {
        let known = self
            .buffers
            .iter()
            .position(|site| site.receiver.same_pure_value(receiver));
        let at = match known {
            Some(at) => at,
            None => {
                self.buffers.push(BufferSite {
                    receiver: receiver.clone(),
                    len_source,
                });
                self.buffers.len() - 1
            }
        };
        BufferId(id_of(at))
    }

    /// A new temporary holding a number, named by `local` from here on.
    pub(super) fn define_temp(&mut self, local: LocalId) -> TempId {
        self.bind_temp(local, None)
    }

    /// A new temporary holding a mask read in `lane`, named by `local` from
    /// here on.
    pub(super) fn define_mask_temp(&mut self, local: LocalId, lane: Lane) -> TempId {
        self.bind_temp(local, Some(lane))
    }

    fn bind_temp(&mut self, local: LocalId, mask_lane: Option<Lane>) -> TempId {
        let id = TempId(id_of(self.temps.len()));
        self.temps.insert(local, Temporary { id, mask_lane });
        id
    }

    /// The temporary `local` names when it holds a mask, with its lane.
    pub(super) fn mask_temp(&self, local: LocalId) -> Option<(TempId, Lane)> {
        let temporary = self.temps.get(&local)?;
        let lane = temporary.mask_lane?;
        Some((temporary.id, lane))
    }

    /// The type of a local of the enclosing function, when it has a binding.
    pub(super) fn local_type(&self, id: LocalId) -> Option<HirType> {
        self.locals
            .iter()
            .find(|local| local.id == id)
            .map(|local| local.ty.clone())
    }
}
