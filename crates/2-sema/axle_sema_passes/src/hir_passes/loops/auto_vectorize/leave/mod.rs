//! The exit door: the engine's plan becomes HIR again.
//!
//! Entry: the [`Entered`] the entry door made and the [`Plan`] the engine
//! returned. Exit: one statement replacing the scalar loop, or a refusal that
//! leaves the function exactly as it was — the locals minted on the way are
//! rolled back. This is the only place the pass builds a vector loop; every
//! choice it transcribes (lane count, remainder, accumulators, fusion, guards)
//! is the plan's, and none is derived here again.
//!
//! ```text
//!   Block {
//!     let vector_accumulator… = seed                         one per accumulator × interleave
//!     let iv = lo
//!     for (; iv < n_chunk; iv += lanes·acc) {  vector body, `acc` independent chains
//!         lets ; stores ; vacc_k = vacc_k ⊕ operand_k
//!     }
//!     for (; iv < n_vec; iv += lanes) { … }    only when whole vectors may remain
//!     vacc_0 = vacc_0 ⊕ vacc_k ;  acc = acc ⊕ horizontal(vacc_0)
//!     tail                                     none | scalar `for` | overlapping vector
//!   }
//! ```
//!
//! When the bounds do not prove the range arithmetic exact, that block is the
//! taken side of a test and the source loop the other ([`span`]).

mod chunk;
mod covered;
mod loops;
mod mask;
mod reduction;
mod span;
mod tail;
mod value;

use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorShape;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_kernel::vectorize::{
    AccumulatorId, BufferId, Cleanup, ExprId, Lane, Loop, Node, Plan,
};

use crate::hir_passes::loops::auto_vectorize::bounds::BufferSite;
use crate::hir_passes::loops::auto_vectorize::lane;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::site::{AccumulatorSite, Entered, LoopSite};
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// What one rebuild reads: the description, the HIR it came from and the plan.
pub(super) struct Emission<'e> {
    pub(super) description: &'e Loop,
    pub(super) site: &'e LoopSite,
    pub(super) plan: &'e Plan,
}

impl Emission<'_> {
    /// The node `id` names.
    pub(super) fn node(&self, id: ExprId) -> Result<&Node, Refusal> {
        self.description.node(id).ok_or_else(Refusal::inconsistent)
    }

    /// The vector shape of `lane` at the plan's lane count.
    pub(super) fn shape(&self, lane: Lane) -> Result<VectorShape, Refusal> {
        let elem = lane::elem_of(lane).ok_or_else(Refusal::inconsistent)?;
        Ok(VectorShape::new(elem, self.plan.lanes))
    }

    /// The type of the vector the node `id` computes: the integer mask of its
    /// lane for a mask, the lane's own vector for a value.
    pub(super) fn vector_type(&self, id: ExprId) -> Result<HirType, Refusal> {
        let shape = self.shape(self.node(id)?.lane)?;
        match self.plan.is_mask(id) {
            true => Ok(shape.integer_mask().vec()),
            false => Ok(shape.vec()),
        }
    }

    /// The buffer `id` names.
    pub(super) fn buffer(&self, id: BufferId) -> Result<&BufferSite, Refusal> {
        let at = usize::try_from(id.0).map_err(|_| Refusal::inconsistent())?;
        self.site.buffers.get(at).ok_or_else(Refusal::inconsistent)
    }

    /// The accumulator `id` names, as the loop's source wrote it.
    pub(super) fn accumulator(&self, id: AccumulatorId) -> Result<&AccumulatorSite, Refusal> {
        let at = usize::try_from(id.0).map_err(|_| Refusal::inconsistent())?;
        self.site
            .accumulators
            .get(at)
            .ok_or_else(Refusal::inconsistent)
    }

    /// Iterations one vector covers.
    pub(super) fn lane_width(&self) -> i128 {
        i128::from(self.plan.lanes)
    }

    /// Iterations one trip of the interleaved loop covers.
    pub(super) fn chunk_width(&self) -> i128 {
        i128::from(self.plan.chunk())
    }
}

impl Vectorizer<'_> {
    /// Build the vector form of the loop `entered` described, as `plan` says.
    ///
    /// The one door out. A refusal changes nothing: the locals the attempt
    /// minted are taken back, so the function is as it was.
    pub(super) fn leave(&mut self, entered: Entered, plan: Plan) -> Result<HirStmt, Refusal> {
        let locals_before = self.locals.len();
        let next_before = self.next_local;
        let emission = Emission {
            description: &entered.description,
            site: &entered.site,
            plan: &plan,
        };

        let built = self.rebuild(&emission);
        if built.is_err() {
            self.locals.truncate(locals_before);
            self.next_local = next_before;
        }
        built
    }

    fn rebuild(&mut self, emission: &Emission<'_>) -> Result<HirStmt, Refusal> {
        let span = emission.site.span;
        let mut stmts = Vec::new();
        let reductions = self.seed_reductions(emission, &mut stmts)?;
        let guards = self.restated_guards(emission)?;
        stmts.push(self.main_loop(emission, &reductions, guards)?);

        if emission.plan.cleanup == Cleanup::Needed {
            stmts.push(self.cleanup_loop(emission, &reductions)?);
        }
        self.finish_reductions(emission, &reductions, &mut stmts)?;
        self.append_tail(emission, &mut stmts)?;
        let mut stmts = self.within_exact_span(emission, stmts);
        self.settle_counter(emission, &mut stmts);
        Ok(HirStmt::new(
            HirStmtKind::Block(HirBlock::new(stmts, span)),
            span,
        ))
    }
}
