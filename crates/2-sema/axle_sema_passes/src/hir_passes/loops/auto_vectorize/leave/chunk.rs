//! One chunk of the vector body: the loop's statements, each over `lanes`
//! consecutive iterations starting at an index.
//!
//! Entry: an [`Emission`] and the chunk's index — a counter local and a literal
//! offset from it. Exit: the chunk's statements (vector `let`s and stores, in
//! the order the body wrote them) and the vector value each reduction folds in.
//! The same body is built again for each interleaved chunk and for the
//! overlapping final vector, each time over fresh locals, so no two chunks share
//! a temporary.
//!
//! This file holds the statements and the indices they address; the vector
//! value of a node is `value`'s.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorOp;
use axle_hir_core::verdict::{ArithFit, ArithOverflow, OverflowSafety};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_kernel::vectorize::{
    Access, AccumulatorId, ExprId, IndexWrap, Lane, ReduceOp, Stmt, TempId,
};

use super::Emission;
use crate::hir_passes::loops::auto_vectorize::refusal::Refusal;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// Where a chunk starts: a counter local plus a literal.
#[derive(Clone, Copy)]
pub(super) struct Chunk {
    pub(super) counter: LocalId,
    pub(super) base: i128,
}

/// The vector a reduction folds in for one chunk.
pub(super) struct ReduceOperand {
    pub(super) op: ReduceOp,
    pub(super) accumulator: AccumulatorId,
    pub(super) lane: Lane,
    pub(super) value: HirExpr,
}

/// What building one chunk produced.
pub(super) struct ChunkBody {
    pub(super) stmts: Vec<HirStmt>,
    pub(super) operands: Vec<ReduceOperand>,
}

/// One chunk being built: the temporaries its `let`s have bound so far.
pub(super) struct ChunkLowering<'x, 'e> {
    pub(super) emission: &'x Emission<'e>,
    pub(super) chunk: Chunk,
    pub(super) temps: HashMap<TempId, LocalId>,
}

impl ChunkLowering<'_, '_> {
    /// The local the chunk bound `temp` to.
    pub(super) fn local_of(&self, temp: TempId) -> Result<LocalId, Refusal> {
        self.temps
            .get(&temp)
            .copied()
            .ok_or_else(Refusal::inconsistent)
    }
}

/// A node's vector value, evaluated into a local of its own.
struct BoundVector {
    declaration: HirStmt,
    local: LocalId,
    lane: Lane,
    ty: HirType,
}

impl Vectorizer<'_> {
    /// Build the body for the chunk at `chunk`.
    pub(super) fn chunk_body(
        &mut self,
        emission: &Emission<'_>,
        chunk: Chunk,
    ) -> Result<ChunkBody, Refusal> {
        let mut lowering = ChunkLowering {
            emission,
            chunk,
            temps: HashMap::new(),
        };

        let mut body = ChunkBody {
            stmts: Vec::new(),
            operands: Vec::new(),
        };

        for stmt in &emission.description.stmts {
            match stmt {
                Stmt::Let { temp, value } => {
                    let bound = self.bind(&lowering, *value)?;
                    body.stmts.push(bound.declaration);
                    lowering.temps.insert(*temp, bound.local);
                }
                Stmt::Store { access, value } => {
                    let store = self.store(&lowering, access, *value)?;
                    body.stmts.push(store);
                }
                Stmt::Reduce {
                    accumulator,
                    op,
                    operand,
                } => {
                    // The fold runs after the chunk's stores, so the operand is
                    // read here, where the body wrote it.
                    let read = self.bind(&lowering, *operand)?;
                    let value = self.local_ref(read.local, &read.ty, emission.site.span);
                    body.stmts.push(read.declaration);
                    body.operands.push(ReduceOperand {
                        op: *op,
                        accumulator: *accumulator,
                        lane: read.lane,
                        value,
                    });
                }
                Stmt::Unsupported(_) => return Err(Refusal::inconsistent()),
            }
        }

        Ok(body)
    }

    /// Evaluate the node `value` into a fresh vector local.
    fn bind(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        value: ExprId,
    ) -> Result<BoundVector, Refusal> {
        let emission = lowering.emission;
        let span = emission.site.span;
        let lane = emission.node(value)?.lane;
        let ty = emission.vector_type(value)?;
        let init = self.vector_of(lowering, value)?;
        let local = self.fresh_local(&ty, span).ok_or_else(Refusal::exhausted)?;
        Ok(BoundVector {
            declaration: self.declare(local, &ty, init, span),
            local,
            lane,
            ty,
        })
    }

    /// The vector store of the node `value` at the chunk's first index.
    fn store(
        &mut self,
        lowering: &ChunkLowering<'_, '_>,
        access: &Access,
        value: ExprId,
    ) -> Result<HirStmt, Refusal> {
        let emission = lowering.emission;
        let span = emission.site.span;
        let shape = emission.shape(emission.node(value)?.lane)?;
        let value = self.vector_of(lowering, value)?;
        let destination = emission.buffer(access.buffer)?.receiver.clone();
        let wrap = emission.plan.index_wrap(access.buffer, 0);
        let index = self.chunk_index(emission, lowering.chunk, 0, wrap)?;
        let store = self.vector_call(
            shape,
            VectorOp::Store,
            vec![destination, index, value],
            span,
        );
        Ok(HirStmt::new(HirStmtKind::Expression(store), span))
    }

    /// The index `counter + base + offset` the chunk's accesses sit at, its
    /// addition carrying the overflow claim the plan proved for it, if any.
    pub(super) fn chunk_index(
        &mut self,
        emission: &Emission<'_>,
        chunk: Chunk,
        offset: i64,
        wrap: Option<IndexWrap>,
    ) -> Result<HirExpr, Refusal> {
        let span = emission.site.span;
        let ty = &emission.site.counter_ty;
        let counter = self.local_ref(chunk.counter, ty, span);

        match chunk.base + i128::from(offset) {
            0 => Ok(counter),
            shift => {
                let literal = self.int_lit(shift, ty, span);
                let exactness = exactness_of(wrap);
                Ok(self.arith_exact(ArithOp::Add, counter, literal, ty, span, exactness))
            }
        }
    }

    /// The element a chunk's first record starts at: `stride * (counter + base)`.
    pub(super) fn record_index(
        &mut self,
        emission: &Emission<'_>,
        chunk: Chunk,
        stride: u32,
    ) -> Result<HirExpr, Refusal> {
        let span = emission.site.span;
        let ty = &emission.site.counter_ty;
        let first_record = self.chunk_index(emission, chunk, 0, None)?;
        let width = self.int_lit(i128::from(stride), ty, span);
        Ok(self.arith(ArithOp::Mul, first_record, width, ty, span))
    }
}

/// What a claim of the plan proves of an index addition, as the overflow
/// verdict codegen reads; without a claim the addition wraps, as lanes do.
fn exactness_of(wrap: Option<IndexWrap>) -> OverflowSafety {
    match wrap {
        None => OverflowSafety::of(ArithOverflow::Wrapping),
        Some(IndexWrap::NoSignedWrap) => exact_with(ArithFit::Proven),
        Some(IndexWrap::NoWrap) => exact_with(ArithFit::ProvenBothWays),
    }
}

/// An exact addition whose fit the vectoriser's plan proved.
fn exact_with(fit: ArithFit) -> OverflowSafety {
    let mut exact = OverflowSafety::of(ArithOverflow::Exact);
    exact.set_fit(Stamped::new(
        fit,
        PassId::AutoVectorize,
        Reason::SynthesisedInRange,
    ));
    exact
}
