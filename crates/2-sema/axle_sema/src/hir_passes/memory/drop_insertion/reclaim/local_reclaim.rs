//! Eligibility for reclaiming the old value of a reassigned owned local.
//!
//! A local of a single-owner owned heap type (`T[]` / `HeapOwned<T>`) that is
//! reassigned leaks its previous value unless it is freed before the overwrite.
//! The reclaim reuses `Walker::mk_dec_stmt` — the exact origin-aware cleanup
//! drop-insertion emits at scope exit — so the free shape can never diverge from
//! the binding's real teardown.
//!
//! Eligible only when, conservatively dropping to "not eligible" (leak) on any
//! doubt: (1) the type is a reclaimable single-owner slot (refcounted
//! `HeapShared` / `HeapWeak` and owning enums are left to their own balance);
//! (2) it is never moved or aliased out — reads of values *out of* it (`s[i]`, a
//! borrow argument) do not disqualify; (3) every value assigned to it (initialiser
//! and reassignment alike) is uniquely owned, a direct fresh allocation or a
//! call whose callee hands its result over ([`ReturnedStorage::caller_solely_owns`],
//! the same verdict the `Call`-init teardown registers a release on). A
//! local-to-local `s = c` makes `s` *alias* `c` — the defuse keeps `c` the owner —
//! so a reclaim of `s` would double-free `c`; that is why 3 excludes it, unlike a
//! field store where a moved-in temp becomes the sole owner.
//!
//! The reclaim is spliced *before* the store it guards, so everything `V` reads
//! is read after the old value of `s` is gone: a `V` that could reach it (`s`, a
//! projection, a call handed `s`) would read freed storage. Condition 3 admits
//! only a fresh allocation or a hand-over call, neither reaching what `s` held —
//! the whole of why 3 is load-bearing. The same ordering holds one layer up in
//! `element_reclaim::movable_source`, which admits a bare parameter and nothing
//! else; widening either predicate converts a leak into a use-after-free.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId, HirStmt, HirStmtKind,
    LocalId, TypeId,
};

use axle_hir_facts::ownership::reclaim::{is_fresh_owned_alloc, is_huge_tier_alloc};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::aliasing::aliased_operands;
use super::local_flow;
use crate::hir_passes::memory::drop_insertion::bindings::own_params::RetargetedParam;
use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::is_reclaimable_local_ty;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// What the reclaim scan reads besides the body, travelling together through the
/// three questions it answers.
#[derive(Clone, Copy)]
pub(in super::super) struct ReclaimInputs<'a> {
    /// Call-target resolution and per-parameter retention.
    pub(in super::super) facts: &'a OwnershipFacts,
    /// Per-`FunctionId` verdict on what a call's result leaves the caller
    /// holding.
    pub(in super::super) returns_owned_fresh: &'a [ReturnedStorage],
    /// The locals the move collector already gave away.
    pub(in super::super) moved_out: &'a HashSet<LocalId>,
    /// The classes whose value a destructor frees.
    pub(in super::super) value_dtors: &'a HashSet<TypeId>,
    /// The trait ids: a `dyn Trait` local is a heap object released by tag
    /// dispatch, and `User(trait)` alone reads as a struct value.
    pub(in super::super) traits: &'a HashSet<TypeId>,
}

impl<'a> ReclaimInputs<'a> {
    /// Run the per-local scan over `f`'s body (empty when nothing is
    /// reclaimable-typed), returning the reclaimable-typed local ids and the
    /// gathered facts.
    ///
    /// `retargeted` are the entry bindings of written `own` parameters — locals
    /// `f.locals` does not list yet, whose initialiser is the parameter itself.
    /// The transfer is what a fresh allocation is to any other local: the
    /// binding is the only name of what it holds.
    fn scan(self, f: &HirFunction, retargeted: &[RetargetedParam]) -> (HashSet<LocalId>, Scan<'a>) {
        let reclaimable: HashSet<LocalId> = f
            .locals
            .iter()
            .map(|l| (l.id, &l.ty))
            .chain(retargeted.iter().map(|r| (r.binding, &r.ty)))
            .filter(|(_, ty)| is_reclaimable_local_ty(ty, self.value_dtors, self.traits))
            .map(|(id, _)| id)
            .collect();
        let mut scan = Scan {
            facts: self.facts,
            returns_owned_fresh: self.returns_owned_fresh,
            transferred: retargeted.iter().map(|r| r.binding).collect(),
            reassigned: HashSet::new(),
            self_reading_def: HashSet::new(),
            fresh_init: HashSet::new(),
            non_fresh_def: HashSet::new(),
            wrong_tier_def: HashSet::new(),
            escaped: HashSet::new(),
            in_spawn: 0,
        };
        if !reclaimable.is_empty() {
            walk_hir_block(&mut scan, &f.body);
        }
        (reclaimable, scan)
    }

    /// The reassigned owned locals of `f` whose superseded value is safe to
    /// reclaim before **every** overwrite — the flow-insensitive floor. A local
    /// never aliased-out anywhere uniquely owns each value it holds, so all its
    /// reassignment stores are reclaim sites.
    pub(in super::super) fn eligible_reassigned_locals(self, f: &HirFunction) -> HashSet<LocalId> {
        let (reclaimable, scan) = self.scan(f, &[]);
        self.floor_of(&reclaimable, &scan)
    }

    /// The same floor over the entry bindings of written `own` parameters, asked
    /// once those bindings are in the body.
    pub(in super::super) fn eligible_retargeted_params(
        self,
        f: &HirFunction,
        retargeted: &[RetargetedParam],
    ) -> HashSet<LocalId> {
        let (reclaimable, scan) = self.scan(f, retargeted);
        let bindings: HashSet<LocalId> = reclaimable
            .intersection(&scan.transferred)
            .copied()
            .collect();
        self.floor_of(&bindings, &scan)
    }

    /// The locals among `candidates` every store of which is a reclaim site.
    fn floor_of(self, candidates: &HashSet<LocalId>, scan: &Scan<'_>) -> HashSet<LocalId> {
        candidates
            .iter()
            .filter(|id| {
                // A local the move collector already gave away — an `own`
                // argument, a store into a longer-lived place, a `spawn` operand
                // — is owned by its new holder: reclaiming its superseded value
                // would free storage that holder still reads. Consulting
                // `moved_out` keeps this in step with the walker's separate
                // notion of the same thing.
                if self.moved_out.contains(*id) {
                    return false;
                }
                // `fresh_init` is load-bearing for safety, not precision: a
                // local with no fresh-alloc initialiser (no `init`, or a param
                // with no `VariableDecl` here) holds an unowned value before its
                // first reassignment, and reclaiming that frees storage it never
                // owned.
                scan.fresh_init.contains(id)
                    && scan.reassigned.contains(id)
                    && !scan.self_reading_def.contains(id)
                    && !scan.escaped.contains(id)
                    && !scan.non_fresh_def.contains(id)
                    && !scan.wrong_tier_def.contains(id)
            })
            .copied()
            .collect()
    }

    /// Flow-sensitive **extra** reclaim sites the floor misses: for a local
    /// aliased *somewhere* (so excluded from [`Self::eligible_reassigned_locals`])
    /// but freshly reassigned since, the specific stores where it is uniquely
    /// owned. Keyed by the store's assignment-expression id. Empty when the
    /// function's control flow is not modellable (the floor still applies).
    ///
    /// Candidates are the value-gated locals (reclaimable type, fresh
    /// initialiser, every assigned value a non-huge fresh allocation) —
    /// *including* aliased ones, which the flow analysis refines per store.
    pub(in super::super) fn flow_extra_sites(self, f: &HirFunction) -> HashSet<HirNodeId> {
        let (reclaimable, scan) = self.scan(f, &[]);
        // `non_fresh_def` is **not** consulted here, unlike the floor: it
        // describes a store's *out*-state (the slot may become an alias), not
        // the value the store **displaces** — `y = x` says nothing about the
        // buffer `y` held until then, which is what a reclaim frees.
        // `wrong_tier_def` *is* consulted for every shape: the free shape comes
        // from the declaration's plan, so a store that crossed the huge boundary
        // would use the wrong allocator.
        let candidates: HashSet<LocalId> = reclaimable
            .into_iter()
            .filter(|id| {
                !self.moved_out.contains(id)
                    && scan.fresh_init.contains(id)
                    && !scan.wrong_tier_def.contains(id)
            })
            .collect();
        local_flow::flow_sensitive_sites(f, self.facts, &candidates).unwrap_or_default()
    }
}

/// One walk gathering, per local: whether it has a fresh-alloc initialiser
/// (`fresh_init`), whether it is reassigned, whether any value assigned to
/// it is not a direct fresh allocation (`non_fresh_def`), and whether it is
/// moved or aliased out (`escaped`).
struct Scan<'a> {
    facts: &'a OwnershipFacts,
    /// Per-`FunctionId` verdict on what a call's result leaves the caller
    /// holding — the same slice the `Call`-init teardown reads.
    returns_owned_fresh: &'a [ReturnedStorage],
    /// Entry bindings of a solely-owned `own` parameter: their `Param`
    /// initialiser is the transfer, and counts as the fresh value it is.
    transferred: HashSet<LocalId>,
    reassigned: HashSet<LocalId>,
    /// Locals with a reassignment whose value reads the local itself — the
    /// shape the reclaim's before-the-store free would read after freeing.
    self_reading_def: HashSet<LocalId>,
    fresh_init: HashSet<LocalId>,
    non_fresh_def: HashSet<LocalId>,
    /// Locals one of whose assigned values allocates in a tier the reclaim's
    /// free would not match. Disqualifying everywhere, flow or not.
    wrong_tier_def: HashSet<LocalId>,
    escaped: HashSet<LocalId>,
    /// Nesting depth inside a `spawn` operand. Every local read at depth
    /// `> 0` escapes: the new thread holds the pointer for its whole
    /// lifetime, whatever ownership convention the callee declares, so a
    /// reclaim on the spawning frame's next store would free a buffer the
    /// thread is still reading.
    in_spawn: u32,
}

impl Scan<'_> {
    /// `true` when `value` leaves this local the sole owner of what it holds:
    /// a direct allocation, or a call whose callee hands its result over.
    ///
    /// The second half is what makes a helper that *builds* a buffer —
    /// `copyOf(src, n)`, a reader's `spillFrom` — as reclaimable as the
    /// `malloc` it wraps. Without it, re-binding a local from such a call
    /// leaked every superseded value, which on the shape a byte-stream reader
    /// is written in is a leak per loop iteration.
    ///
    /// [`ReturnedStorage::caller_solely_owns`] rather than the stricter
    /// freshness: it is the verdict the walker already registers this
    /// binding's scope-exit release on, so the release the reclaim performs
    /// and the one it anticipates are the same claim about the same value.
    fn owns_result(&self, value: &HirExpr) -> bool {
        let HirExprKind::Call(call) = &value.kind else {
            return false;
        };
        self.facts.resolve(&call.target).is_some_and(|fid| {
            self.returns_owned_fresh
                .get(fid as usize)
                .is_some_and(|s| s.caller_solely_owns())
        })
    }

    fn note_assigned(&mut self, local: LocalId, value: &HirExpr) {
        // `null` owns nothing, so storing it supersedes a value without
        // taking one: it is the one definition that is neither fresh nor foreign.
        let owns_nothing = matches!(value.kind, HirExprKind::NullLiteral);
        if !(owns_nothing || is_fresh_owned_alloc(value) || self.owns_result(value)) {
            self.non_fresh_def.insert(local);
        }
        // A huge-tier (mmap) allocation disqualifies **whole-local**:
        // `mk_dec_stmt` reuses the tier plan the ledger holds for the
        // declaration, so a reassignment crossing the huge boundary would be
        // freed by the wrong allocator.
        if is_huge_tier_alloc(value) {
            self.wrong_tier_def.insert(local);
        }
    }
    fn note_escape(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.escaped.insert(id);
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            self.note_escape(tail);
        }
        walk_hir_block(self, block);
    }
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = decl.init.as_ref() {
                    let local = decl.local;
                    // A transferred binding's `Param` initialiser is the fresh
                    // value, which `note_assigned` would read as a borrow.
                    let transferred = self.transferred.contains(&local);
                    if transferred || is_fresh_owned_alloc(init) || self.owns_result(init) {
                        self.fresh_init.insert(local);
                    }
                    if !transferred {
                        self.note_assigned(local, init);
                    }
                    self.note_escape(init);
                }
            }
            HirStmtKind::Return(Some(e)) => self.note_escape(e),
            // A thrown value leaves the frame with the exception, so the
            // handler owns it from then on — reclaiming it on a later store
            // would free what the handler still reads. `local_cfg::leaf_effect`
            // models the same edge; both stages must agree.
            HirStmtKind::Throw(t) => self.note_escape(&t.value),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Inside a `spawn` operand every local read is handed to the new
        // thread, so it escapes regardless of the callee's convention.
        if self.in_spawn > 0 {
            self.note_escape(expr);
        }
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = &a.target {
                self.reassigned.insert(*id);
                if value_reads_local(&a.value, *id) {
                    self.self_reading_def.insert(*id);
                }
                self.note_assigned(*id, &a.value);
            }
        }
        // A local moved into ANY aliasing position (a store into a
        // field/index/deref or an aliasing `b = s`, an aggregate operand, a
        // retaining constructor argument) escapes: the destination now shares
        // its value, so freeing it on a later reassignment would double free.
        for operand in aliased_operands(expr, self.facts) {
            self.note_escape(operand);
        }
        // `spawn f(s)` hands `s` to a thread outliving the spawning frame, so
        // the whole operand is walked at spawn depth, marking every local it
        // reads: a borrowed parameter still keeps the pointer live on the other
        // thread.
        if matches!(expr.kind, HirExprKind::Spawn(_)) {
            self.in_spawn += 1;
            walk_hir_expr(self, expr);
            self.in_spawn -= 1;
        } else {
            walk_hir_expr(self, expr);
        }
    }
}

/// `true` when `value` reads local `id` anywhere inside it.
///
/// The reclaim frees the superseded buffer **before** the store, so a value
/// that reads the local it is about to overwrite reads storage that is
/// already gone: `out = grow(out, used, cap)` frees `out` and then copies
/// `used` bytes out of it. The corpus cannot see that — the block cache
/// returns a freed buffer to a free-list without scrubbing it, so the copy
/// finds its own bytes and every allocation still balances.
///
/// Refused rather than reordered, the same answer
/// `field_store`'s `Decline::ValueReadsField` gives one place over: moving
/// a free past an expression this pass has not proved side-effect-free
/// trades a use-after-free for a subtler bug. Refusing leaks the displaced
/// buffer, which is the direction every other clause here runs in.
fn value_reads_local(value: &HirExpr, id: LocalId) -> bool {
    struct Reads {
        id: LocalId,
        found: bool,
    }
    impl HirVisit for Reads {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(&e.kind, HirExprKind::Local(read) if *read == self.id) {
                self.found = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut r = Reads { id, found: false };
    r.visit_expr(value);
    r.found
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArrayCountCheck, ArraySize, DataInit, FunctionId, HirAllocStrategy, HirAllocation,
        HirArraySegment, HirAssignExpr, HirBlock, HirCallTarget, HirFunction, HirLocal,
        HirNewArray, HirNodeId, HirProgram, HirSpawn, HirType, HirVariableDecl, ParamId, TypeId,
    };

    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
    use crate::hir_passes::memory::drop_insertion::program::returns_fresh;

    fn sp() -> Span {
        Span::dummy()
    }
    /// A reclaimable owned-array type (`T[]`).
    fn arr_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I8),
        }
    }
    fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }
    /// A fresh single-owner allocation (`ArrayInit` — the simplest
    /// `is_fresh_owned_alloc` shape).
    fn fresh() -> HirExpr {
        expr(HirExprKind::ArrayInit(vec![]), arr_ty())
    }
    /// A statically-huge (≥ 2 MiB) `new i8[n]` — the mmap tier.
    fn huge() -> HirExpr {
        expr(
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I8,
                count: Box::new(expr(HirExprKind::IntLiteral(3_000_000), HirType::I64)),
                strategy: HirAllocStrategy::LibcMalloc,
                runtime_check: ArrayCountCheck::None,
                data_init: DataInit::default(),
                supersedes: None,
                confinement: Default::default(),
            }),
            arr_ty(),
        )
    }
    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)), arr_ty())
    }
    fn decl(id: u32, init: HirExpr) -> HirStmt {
        decl_opt(id, Some(init))
    }
    fn decl_opt(id: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: arr_ty(),
                init,
                mutability: Default::default(),
            }),
            sp(),
        )
    }
    fn reassign(id: u32, value: HirExpr) -> HirStmt {
        let assign = expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
            arr_ty(),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }
    fn func(local_tys: &[(u32, HirType)], stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            locals: local_tys
                .iter()
                .map(|(id, ty)| HirLocal {
                    id: LocalId::new(*id),
                    name: format!("l{id}"),
                    ty: ty.clone(),
                    span: sp(),
                    ..Default::default()
                })
                .collect(),
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        }
    }
    fn eligible(f: HirFunction) -> HashSet<LocalId> {
        eligible_in_program(f, Vec::new())
    }

    /// Run the gate over `f` (pushed first, so it is `functions[0]`) with
    /// `others` following it — a resolvable callee whose parameter
    /// convention the scan must consult.
    fn eligible_in_program(f: HirFunction, others: Vec<HirFunction>) -> HashSet<LocalId> {
        let mut p = HirProgram::new();
        p.push_function(f);
        for o in others {
            p.push_function(o);
        }
        let facts = OwnershipFacts::build(&p);
        // The real verdicts, not an empty slice: a callee that hands its
        // result over is a unique move-in, and a test running without them
        // would exercise a gate the pass never uses.
        let dispatch = TraitDispatch::of(&p);
        let returns_owned_fresh = returns_fresh::compute(&p, &facts, &dispatch);
        ReclaimInputs {
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            moved_out: &HashSet::new(),
            // No value type carries a teardown in these fixtures: every local
            // under test is an array or an owned object.
            value_dtors: &HashSet::new(),
            traits: &HashSet::new(),
        }
        .eligible_reassigned_locals(&p.functions[0])
    }

    /// [`eligible_in_program`] with an explicit trait table — a `dyn Trait`
    /// local is a reclaimable heap object only when the table names its type.
    fn eligible_with_traits(f: HirFunction, traits: &HashSet<TypeId>) -> HashSet<LocalId> {
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        let dispatch = TraitDispatch::of(&p);
        let returns_owned_fresh = returns_fresh::compute(&p, &facts, &dispatch);
        ReclaimInputs {
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            moved_out: &HashSet::new(),
            value_dtors: &HashSet::new(),
            traits,
        }
        .eligible_reassigned_locals(&p.functions[0])
    }

    /// A callee that *borrows* its single array parameter, so
    /// `arg_is_moved` answers `false` for it — an unresolved or `own`
    /// callee would disqualify the local for a different reason and the
    /// spawn tests would pass without the fix.
    fn borrowing_callee() -> HirFunction {
        HirFunction {
            params: vec![axle_hir::HirParameter {
                id: ParamId::new(0),
                name: "b".to_string(),
                ty: arr_ty(),
                ownership: OwnershipKind::Borrowed,
                span: sp(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// A callee that allocates and returns — every return path yields an
    /// allocation made on that path, so its caller solely owns the result.
    fn owning_callee() -> HirFunction {
        HirFunction {
            return_type: arr_ty(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(fresh())), sp())],
                sp(),
            ),
            ..Default::default()
        }
    }

    /// `owning_callee()()` — typed as the array it hands back.
    fn owning_call() -> HirExpr {
        expr(
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
            arr_ty(),
        )
    }

    /// `borrowing_callee()(local(0))` — resolvable, non-retaining.
    fn borrow_call() -> HirExpr {
        expr(
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![local(0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
            HirType::I32,
        )
    }

    /// `spawn <inner>;` as a statement.
    fn spawn_stmt(inner: HirExpr) -> HirStmt {
        let spawned = expr(
            HirExprKind::Spawn(HirSpawn::task(Box::new(inner))),
            HirType::I64,
        );
        HirStmt::new(HirStmtKind::Expression(spawned), sp())
    }

    /// `throw <value>;`
    fn throw_stmt(value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Throw(axle_hir::HirThrowStmt {
                value,
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        )
    }

    /// `let s = fresh(); let t = <aggregate holding s>; s = fresh();` — the
    /// aggregate keeps the superseded buffer, so reclaiming it at the second
    /// store frees storage `t` still names.
    fn assert_aggregate_operand_is_not_reclaimed(aggregate: HirExpr) {
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), decl(1, aggregate), reassign(0, fresh())],
        );
        assert!(
            eligible(f).is_empty(),
            "a local held by an aggregate must not be reclaimed"
        );
    }

    #[test]
    fn test_eligible_locals_moved_into_a_tuple_is_not_reclaimed() {
        assert_aggregate_operand_is_not_reclaimed(expr(
            HirExprKind::TupleInit(vec![local(0)]),
            arr_ty(),
        ));
    }

    #[test]
    fn test_eligible_locals_moved_into_a_heap_array_literal_is_not_reclaimed() {
        assert_aggregate_operand_is_not_reclaimed(expr(
            HirExprKind::HeapArrayInit {
                elements: vec![local(0)],
                strategy: HirAllocStrategy::default(),
            },
            arr_ty(),
        ));
    }

    #[test]
    fn test_eligible_locals_placed_in_a_concat_slot_is_not_reclaimed() {
        assert_aggregate_operand_is_not_reclaimed(expr(
            HirExprKind::ArrayConcat {
                segments: vec![HirArraySegment::One(local(0))],
                strategy: HirAllocStrategy::default(),
                copy_inc: None,
                atomicity: Default::default(),
            },
            arr_ty(),
        ));
    }

    #[test]
    fn test_eligible_locals_fresh_reassigned_array_is_reclaimed() {
        // `let s = fresh(); s = fresh();` — reassigned, never aliased, every
        // value a fresh alloc → eligible.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, fresh())],
        );
        assert_eq!(eligible(f), HashSet::from([LocalId::new(0)]));
    }

    #[test]
    fn test_eligible_locals_reassigned_from_an_owning_call_is_reclaimed() {
        // `let s = build(); s = build();` where `build` hands its result over:
        // the value is as uniquely owned as a direct allocation, so the
        // superseded buffer is reclaimed — otherwise the slot leaks once per
        // store.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, owning_call()), reassign(0, owning_call())],
        );
        assert_eq!(
            eligible_in_program(f, vec![owning_callee()]),
            HashSet::from([LocalId::new(0)])
        );
    }

    #[test]
    fn test_eligible_locals_reassigned_from_an_unproven_call_is_not_reclaimed() {
        // The mirror: a callee whose result may be storage it still owns —
        // here a body with no return at all — proves nothing, so the local may
        // be holding an alias and its superseded value stays untouched.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, owning_call()), reassign(0, owning_call())],
        );
        assert!(eligible_in_program(f, vec![borrowing_callee()]).is_empty());
    }

    #[test]
    fn test_eligible_locals_never_reassigned_is_not_reclaimed() {
        // Only declared, never reassigned — scope-exit already frees it; no
        // superseded value to reclaim.
        let f = func(&[(0, arr_ty())], vec![decl(0, fresh())]);
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_non_fresh_reassignment_is_not_reclaimed() {
        // `s = other` (a bare local) makes `s` alias `other`; freeing it on a
        // later reassignment would double-free. Not a fresh alloc → excluded.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, local(1))],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_aliased_out_is_not_reclaimed() {
        // `let a = s;` aliases s's buffer; reclaiming s later would dangle a.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), decl(1, local(0)), reassign(0, fresh())],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_self_capturing_ctor_reassign_is_not_reclaimed() {
        // `s = new C(s)` — the new object retains the old `s` (an `own` ctor
        // parameter stored into a field), so reclaiming old `s` before the
        // store would free a value the RHS moves in (double-free / UAF). The
        // constructor-argument escape scan excludes `s`.
        let capturing = expr(
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![local(0)],
                strategy: HirAllocStrategy::LibcMalloc,
                unwind: Default::default(),
            }),
            arr_ty(),
        );
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, capturing)],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_without_fresh_initializer_is_not_reclaimed() {
        // `let s;` (no fresh-alloc init) then `s = fresh()`: before the first
        // reassignment `s` holds no owned value, so reclaiming it would free
        // storage it never owned. The fresh-init requirement excludes it.
        let f = func(
            &[(0, arr_ty())],
            vec![decl_opt(0, None), reassign(0, fresh())],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_huge_tier_reassignment_is_not_reclaimed() {
        // `let s = fresh(); s = malloc(3_000_000);` — the huge (mmap) value
        // would be freed with the decl's libc-tier plan (heap corruption), so
        // the local is disqualified. Safety-critical, not just precision.
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign(0, huge())],
        );
        assert!(eligible(f).is_empty());
    }

    /// `let s = fresh(); spawn work(s); s = fresh();` — the thread holds
    /// `s`'s buffer past the store, so reclaiming the superseded value is a
    /// cross-thread use-after-free. The `Call` arm alone would clear it:
    /// a borrowing callee reports `arg_is_moved == false`.
    #[test]
    fn test_eligible_locals_moved_into_spawn_is_not_reclaimed() {
        let f = func(
            &[(0, arr_ty())],
            vec![
                decl(0, fresh()),
                spawn_stmt(borrow_call()),
                reassign(0, fresh()),
            ],
        );
        assert!(eligible_in_program(f, vec![borrowing_callee()]).is_empty());
    }

    /// The control: the same borrowing call *not* wrapped in a `spawn`
    /// leaves the local reclaimable. Without it the spawn test could pass
    /// because the callee disqualified the local for an unrelated reason.
    #[test]
    fn test_eligible_locals_borrowing_call_without_spawn_is_still_reclaimed() {
        let f = func(
            &[(0, arr_ty())],
            vec![
                decl(0, fresh()),
                HirStmt::new(HirStmtKind::Expression(borrow_call()), sp()),
                reassign(0, fresh()),
            ],
        );
        assert_eq!(
            eligible_in_program(f, vec![borrowing_callee()]),
            HashSet::from([LocalId::new(0)])
        );
    }

    /// The bare-operand twin: `spawn s` reads `s` directly, with no call to
    /// consult a convention on.
    #[test]
    fn test_eligible_locals_spawned_bare_local_is_not_reclaimed() {
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), spawn_stmt(local(0)), reassign(0, fresh())],
        );
        assert!(eligible(f).is_empty());
    }

    /// `throw s` hands the value to the handler; a later reclaim would free
    /// what the handler still reads. The CFG sibling already models this
    /// edge — the two stages must not disagree.
    #[test]
    fn test_eligible_locals_thrown_is_not_reclaimed() {
        let f = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), throw_stmt(local(0)), reassign(0, fresh())],
        );
        assert!(eligible(f).is_empty());
    }

    #[test]
    fn test_eligible_locals_non_owned_type_is_not_reclaimed() {
        // A scalar local is not a reclaimable owned slot.
        let f = func(
            &[(0, HirType::I32)],
            vec![
                decl(0, expr(HirExprKind::ArrayInit(vec![]), HirType::I32)),
                reassign(0, expr(HirExprKind::ArrayInit(vec![]), HirType::I32)),
            ],
        );
        assert!(eligible(f).is_empty());
    }

    /// `let mut c : Cell = new Big(1); c = new Big(2);` — a `dyn Trait` local
    /// owes the displaced value a release.
    #[test]
    fn test_eligible_locals_trait_reassigned_is_reclaimed() {
        let trait_id = TypeId::new(4);
        let f = func(
            &[(0, HirType::User(trait_id))],
            vec![decl(0, fresh()), reassign(0, fresh())],
        );
        assert_eq!(
            eligible_with_traits(f, &HashSet::from([trait_id])),
            HashSet::from([LocalId::new(0)])
        );
    }

    /// The negative: an empty trait table leaves the `User` value untouched.
    #[test]
    fn test_eligible_locals_user_not_in_the_trait_table_is_not_reclaimed() {
        let f = func(
            &[(0, HirType::User(TypeId::new(4)))],
            vec![decl(0, fresh()), reassign(0, fresh())],
        );
        assert!(eligible_with_traits(f, &HashSet::new()).is_empty());
    }

    /// A `TraitObject` local names its trait in the type itself.
    #[test]
    fn test_eligible_locals_trait_object_is_reclaimed() {
        let f = func(
            &[(
                0,
                HirType::TraitObject {
                    trait_id: TypeId::new(4),
                    args: Vec::new(),
                },
            )],
            vec![decl(0, fresh()), reassign(0, fresh())],
        );
        assert_eq!(
            eligible_with_traits(f, &HashSet::new()),
            HashSet::from([LocalId::new(0)])
        );
    }
}
