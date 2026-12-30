//! The per-function retargeting walk: the guard-threading [`Lower`] carrier and
//! the retarget of a `recv.f(args) ?? default` read to `f`'s happy path.
//!
//! **Entry**: a function body and the guards that dominate it (none at the
//! root). **Exit**: every dischargeable bounded read in the body replaced by its
//! raw access; a read whose guard does not provably hold at its node is left as
//! the checked call. A guard is in force only on the statements it dominates
//! *and* that no earlier statement of the same pass may have invalidated — the
//! kill lives in [`super::kill`], the statement routing in [`super::route`].

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::build::refresh_subtree_ids;
use axle_hir::expr::{Binding, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_kernel::relational::Dbc;

use super::recognise::{bounded_reads, BoundedRead, LenAccessor};
use super::splice::substitute;
use super::write::{bounded_writes, BoundedWrite};
use crate::hir_analyses::relational::interproc::size_effect::LengthTable;
use crate::hir_analyses::relational::methods::MethodTable;

/// What the whole program says about its accessors, built once and read by every
/// function's [`Lower`] walk.
pub(super) struct ProgramIndexes {
    pub(super) reads: HashMap<FunctionId, BoundedRead>,
    pub(super) writes: HashMap<FunctionId, BoundedWrite>,
    /// The `return self.<F>` length accessors, so a guard `i < recv.len()` proves
    /// `i < recv.<F>`.
    pub(super) lengths: HashMap<FunctionId, LenAccessor>,
    /// Resolves a same-class accessor call, which lowers to a `Method` target, to
    /// the monomorphised `FunctionId` the other indexes are keyed by.
    pub(super) table: MethodTable,
    /// Recognised pure-accessor functions (every length accessor, and every
    /// bounded read whose happy path is a read): the only calls that can sit
    /// between a guard and its access without invalidating the guard, because
    /// they mutate nothing. A bounded read is admitted only on that proof — its
    /// shape alone (`non_fault_return`) accepts a mutating tail expression.
    pub(super) pure: HashSet<FunctionId>,
    /// The `recv.get(i)` / `recv.set(i, v)` call node ids the relational dataflow
    /// proved `0 <= i < recv.size()` at (`HirProgram::discharged_faults`) — an
    /// upper+lower discharge consumed directly, without a syntactic dominating
    /// guard. A copy, so the published table on the program stays whole for its
    /// other readers — the fingerprint, and any pass after this one — instead of
    /// being read in place.
    pub(super) dataflow_discharged: HashSet<HirNodeId>,
}

impl ProgramIndexes {
    /// The indexes of `program`, or `None` when it recognises no bounded accessor
    /// and there is nothing to retarget.
    pub(super) fn of(program: &HirProgram) -> Option<Self> {
        let reads = bounded_reads(program);
        let writes = bounded_writes(program);
        if reads.is_empty() && writes.is_empty() {
            return None;
        }
        let lengths = LengthTable::build(program).accessors().clone();
        // A length accessor's body is exactly `return self.<F>` (`length_return`),
        // a bare field read, so it is pure by construction. A bounded read's is
        // not: `non_fault_return` accepts any single unconditional tail, a
        // mutating call included, so its membership rests on the *happy path*
        // being a read — proven from the expression itself, because the body's
        // fault guard is an `if` and that statement alone forces the per-function
        // purity stamp to `Unknown`.
        let mut pure: HashSet<FunctionId> = lengths.keys().copied().collect();
        pure.extend(
            reads
                .iter()
                .filter(|(_, read)| read.happy_path.is_read_only_expr())
                .map(|(fid, _)| *fid),
        );
        Some(Self {
            reads,
            writes,
            lengths,
            table: MethodTable::build(program),
            pure,
            dataflow_discharged: program.discharged_faults.clone(),
        })
    }
}

/// The per-function retargeting walk, threading the dominating `i < recv.len()`
/// guards.
pub(super) struct Lower<'a> {
    pub(super) program: &'a ProgramIndexes,
    pub(super) nonneg: &'a HashSet<LocalId>,
    /// This function's interprocedural entry facts, over its canonical interface
    /// keys. A local guard `i < Param(n)` synthesises a length-guard on any
    /// receiver parameter this store relates `Param(n)` to.
    pub(super) entry: &'a Dbc,
    /// Per parameter position, the container metadata a synthesised length-guard
    /// needs — `None` for a parameter that is not a length-exposing container.
    pub(super) recv_meta: &'a [Option<LenAccessor>],
    pub(super) ids: &'a mut NodeIdAllocator,
}

/// A dominating guard `bound < recv.len()` in force: the guarded binding and the
/// receiver / length-accessor it is bounded by.
#[derive(Clone, Copy)]
pub(super) struct LenGuard {
    /// The bounded index binding (`Local`/`Param`).
    pub(super) idx: Binding,
    /// The receiver binding the length accessor is called on.
    pub(super) recv: Binding,
    /// The class + length-accessor field the guard proves `idx <` .
    pub(super) class: TypeId,
    pub(super) field: FieldIndex,
    /// Bit-width of the length accessor's return type (`TS`): the guard bound
    /// `B = recv.len()` satisfies `B <= max(TS)`, so an index cast into any type
    /// at least this wide cannot truncate a value in `[0, B)`.
    pub(super) len_bits: u32,
}

/// Whether the context of a block uses the value of its trailing expression.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockValue {
    /// The result is the value of a lambda body, a ternary arm or the like.
    Consumed,
    /// The block sits in statement position, so its result is evaluated for
    /// effect only.
    Discarded,
}

impl Lower<'_> {
    /// Walk a block whose value is consumed by its context, threading the
    /// dominating guards **and killing a guard the moment a prior sibling
    /// statement may invalidate it** ([`Lower::retain_surviving`]): a guard proven
    /// at the block head holds for each statement until — in program order — some
    /// earlier statement reassigns its index or receiver binding or performs a
    /// mutation that could shrink a container. This is the whole soundness of
    /// trusting a loop-header guard inside a body that also mutates: `v = get(i)`
    /// sees the guard, a following `i = i + 1` or `list.clear()` kills it for
    /// everything after.
    pub(super) fn block(&mut self, b: &mut HirBlock, guards: &[LenGuard]) {
        self.walk_block(b, guards, BlockValue::Consumed);
    }

    /// [`Self::block`] for a block in statement position. Sema parks the last
    /// statement of such a block in `HirBlock::result`, so a discarded
    /// `recv.set(i, v)` there is a statement in effect and takes the statement
    /// retarget.
    pub(super) fn statement_block(&mut self, b: &mut HirBlock, guards: &[LenGuard]) {
        self.walk_block(b, guards, BlockValue::Discarded);
    }

    fn walk_block(&mut self, b: &mut HirBlock, guards: &[LenGuard], value: BlockValue) {
        let mut cur = guards.to_vec();
        for s in &mut b.stmts {
            self.stmt(s, &cur);
            self.retain_surviving(&mut cur, s);
        }
        let Some(result) = &mut b.result else {
            return;
        };
        let retargeted_set = match value {
            BlockValue::Discarded => self.try_retarget_set(result, &cur),
            BlockValue::Consumed => None,
        };
        match retargeted_set {
            Some(store) => **result = store,
            None => self.expr(result, &cur),
        }
    }

    /// `guards` extended with the len-guard `cond` establishes, if any.
    pub(super) fn extend(&self, guards: &[LenGuard], cond: &HirExpr) -> Vec<LenGuard> {
        let mut out = guards.to_vec();
        if let Some(g) = self.len_guard(cond) {
            out.push(g);
        }
        out
    }

    /// Retarget a `recv.f(args) ?? default` when `f` is a dischargeable bounded
    /// read; otherwise recurse.
    pub(super) fn expr(&mut self, e: &mut HirExpr, guards: &[LenGuard]) {
        if let Some(retargeted) = self.try_retarget(e, guards) {
            *e = retargeted;
            return;
        }
        let mut w = ExprWalk {
            lower: self,
            guards,
        };
        walk_hir_expr_mut(&mut w, e);
    }

    /// If `e` is `recv.f(args) ?? default` with `f` a bounded read whose fault
    /// `0 <= idx < recv.<F>` is discharged, return the substituted happy path.
    fn try_retarget(&mut self, e: &HirExpr, guards: &[LenGuard]) -> Option<HirExpr> {
        let HirExprKind::NullCoalesce(nc) = &e.kind else {
            return None;
        };
        let HirExprKind::Call(c) = &nc.lhs.kind else {
            return None;
        };
        let fid = self.program.table.callee(c)?;
        let read = self.program.reads.get(&fid)?;
        if !read.elem_scalar {
            return None;
        }
        let recv = c.args.first()?;
        let idx = c.args.get(read.bound.index_param)?;
        if !self.discharged(nc.lhs.id, recv, idx, &read.bound, guards) {
            return None;
        }

        // Splice `f`'s happy path with `self ↦ recv`, `Param(p) ↦ args[p]`.
        let mut body = read.happy_path.clone();
        substitute(&mut body, recv, &c.args);
        refresh_subtree_ids(&mut body, self.ids);
        Some(body)
    }
}

/// A `HirVisitMut` that retargets under a fixed guard set — for the sub-trees the
/// structured `Lower` walk delegates to (call arguments, loop bodies).
pub(super) struct ExprWalk<'a, 'b> {
    pub(super) lower: &'a mut Lower<'b>,
    pub(super) guards: &'a [LenGuard],
}

impl HirVisitMut for ExprWalk<'_, '_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        if let Some(r) = self.lower.try_retarget(e, self.guards) {
            *e = r;
            return;
        }
        walk_hir_expr_mut(self, e);
    }

    /// A block reached through expression descent — a lambda body, a `Block` /
    /// `Ternary` / `Match`-arm expression — runs in its own control context, so
    /// re-enter the structured guard-tracking walk from scratch with **no**
    /// inherited guard rather than carrying this expression's guard set across.
    fn visit_block(&mut self, b: &mut HirBlock) {
        self.lower.block(b, &[]);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr, HirLValue};

    use super::*;
    use crate::hir_analyses::relational::fault::fault_lower::recognise::BoundSpec;

    const CALL_NODE: HirNodeId = HirNodeId::new(77);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    /// `self.<data>[Param(1)] = Param(2)`, the store a bounded setter splices.
    fn setter_store() -> HirExpr {
        let data = HirFieldExpr::new(
            Box::new(expr(HirExprKind::SelfExpr)),
            FieldIndex::new(0),
            TypeId::new(1),
        );
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(expr(HirExprKind::Field(data))),
                idx: Box::new(expr(HirExprKind::Param(ParamId::new(1)))),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            value: Box::new(expr(HirExprKind::Param(ParamId::new(2)))),
        }))
    }

    /// Indexes recognising function 0 as a bounded setter whose fault the
    /// dataflow discharged at [`CALL_NODE`].
    fn indexes_with_discharged_setter() -> ProgramIndexes {
        let mut writes = HashMap::new();
        writes.insert(
            FunctionId::new(0),
            BoundedWrite {
                bound: BoundSpec {
                    class: TypeId::new(1),
                    length_field: FieldIndex::new(1),
                    index_bits: 64,
                    index_param: 1,
                },
                store: setter_store(),
                elem_scalar: true,
            },
        );
        ProgramIndexes {
            reads: HashMap::new(),
            writes,
            lengths: HashMap::new(),
            table: MethodTable::default(),
            pure: HashSet::new(),
            dataflow_discharged: HashSet::from([CALL_NODE]),
        }
    }

    /// A block whose only content is the discarded setter call, parked in
    /// `HirBlock::result` as sema leaves a sole statement.
    fn block_with_set_result() -> HirBlock {
        let call = HirExpr::new(
            CALL_NODE,
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![local(0), local(1), local(2)],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let mut block = HirBlock::new(vec![], Span::dummy());
        block.result = Some(Box::new(call));
        block
    }

    fn lowered(statement_position: bool) -> HirBlock {
        let indexes = indexes_with_discharged_setter();
        let nonneg = HashSet::new();
        let entry = Dbc::new();
        let mut ids = NodeIdAllocator::new(1000);
        let mut lower = Lower {
            program: &indexes,
            nonneg: &nonneg,
            entry: &entry,
            recv_meta: &[],
            ids: &mut ids,
        };
        let mut block = block_with_set_result();
        if statement_position {
            lower.statement_block(&mut block, &[]);
        } else {
            lower.block(&mut block, &[]);
        }
        block
    }

    /// A then-block whose sole statement is a discarded, discharged `set` takes
    /// the raw store. Reddens when the block result is walked as an expression
    /// only.
    #[test]
    fn test_statement_block_result_discarded_set_becomes_raw_store() {
        let block = lowered(true);
        let result = block.result.expect("the result stays in place");
        assert!(matches!(result.kind, HirExprKind::Assign(_)));
    }

    /// A block whose value is consumed keeps the call: the raw store yields no
    /// value for the context to use.
    #[test]
    fn test_consumed_block_result_set_keeps_the_call() {
        let block = lowered(false);
        let result = block.result.expect("the result stays in place");
        assert!(matches!(result.kind, HirExprKind::Call(_)));
    }
}
