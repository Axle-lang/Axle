//! Eligibility for reclaiming the old value of a reassigned owned local.
//!
//! A local of a single-owner owned heap type (`T[]` / `HeapOwned<T>` / an owning enum) that is
//! reassigned leaks its previous value unless it is freed before the overwrite.
//! The reclaim reuses `Walker::mk_dec_stmt` — the exact origin-aware cleanup
//! drop-insertion emits at scope exit — so the free shape can never diverge from
//! the binding's real teardown.
//!
//! Eligible only when, conservatively dropping to "not eligible" (leak) on any
//! doubt: (1) the type is a reclaimable single-owner slot (refcounted
//! `HeapShared` / `HeapWeak` and owning enums are left to their own balance);
//! (2) it is never moved or aliased out — reads of values *out of* it (`s[i]`,
//! a borrow argument) do not disqualify; (3) every value assigned to it
//! (initialiser and reassignment alike) is uniquely owned, a direct fresh
//! allocation or a call whose callee hands its result over
//! ([`ReturnedStorage::caller_solely_owns`], the same verdict the `Call`-init
//! teardown registers a release on).
//!
//! A local-to-local `s = c` makes `s` *alias* `c` — the defuse keeps `c` the
//! owner — so a reclaim of `s` would double-free `c`; that is why 3 excludes
//! it, unlike a field store where a moved-in temp becomes the sole owner.
//!
//! The reclaim is spliced *before* the store it guards, so everything `V` reads
//! is read after the old value of `s` is gone: a `V` that could reach it (`s`,
//! a projection, a call handed `s`) would read freed storage. Condition 3
//! admits only a fresh allocation or a hand-over call, neither reaching what
//! `s` held — the whole of why 3 is load-bearing.
//!
//! The same ordering holds one layer up in
//! `element_reclaim::movable_source`, which admits a bare parameter and nothing
//! else; widening either predicate converts a leak into a use-after-free.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId, HirStmt, HirStmtKind,
    LaunchJoins, LocalId,
};

use axle_hir_facts::ownership::reclaim::{is_fresh_owned_alloc, is_huge_tier_alloc};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::aliasing::aliased_operands;
use super::local_cfg::HandOvers;
use super::local_flow;
use super::store_transfer::TransferCandidate;
use crate::hir_passes::memory::drop_insertion::bindings::own_params::RetargetedParam;
use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;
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
    /// The type tables that say which local types a reclaim releases.
    pub(in super::super) types: ReclaimableTypes<'a>,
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
    fn scan(
        self,
        f: &HirFunction,
        retargeted: &[RetargetedParam],
        joined: HashSet<LocalId>,
    ) -> (HashSet<LocalId>, Scan<'a>) {
        let reclaimable: HashSet<LocalId> = f
            .locals
            .iter()
            .map(|l| (l.id, &l.ty))
            .chain(retargeted.iter().map(|r| (r.binding, &r.ty)))
            .filter(|(_, ty)| self.types.admits(ty))
            .map(|(id, _)| id)
            .collect();
        let mut scan = Scan {
            facts: self.facts,
            returns_owned_fresh: self.returns_owned_fresh,
            transferred: retargeted.iter().map(|r| r.binding).collect(),
            reassigned: HashSet::new(),
            fresh_values: HashSet::new(),
            escape_sites: HashMap::new(),
            transfer_candidates: Vec::new(),
            fresh_init: HashSet::new(),
            non_fresh_def: HashSet::new(),
            wrong_tier_def: HashSet::new(),
            escaped: HashSet::new(),
            joined,
            held_by_launch: HashSet::new(),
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
        let (reclaimable, scan) = self.scan(f, &[], HashSet::new());
        self.floor_of(&reclaimable, &scan, LaunchUse::Unlaunched)
    }

    /// The same floor over the entry bindings of written `own` parameters, asked
    /// once those bindings are in the body.
    pub(in super::super) fn eligible_retargeted_params(
        self,
        f: &HirFunction,
        retargeted: &[RetargetedParam],
    ) -> HashSet<LocalId> {
        let (reclaimable, scan) = self.scan(f, retargeted, HashSet::new());
        let bindings: HashSet<LocalId> = reclaimable
            .intersection(&scan.transferred)
            .copied()
            .collect();
        self.floor_of(&bindings, &scan, LaunchUse::Unlaunched)
    }

    /// The reassigned locals whose launches are all joined
    /// ([`LaunchJoins::AwaitedAtEveryNormalExit`]) and whose every store displaces
    /// a value only the local holds: the floor with the launch reads not counted
    /// as escapes. Their displaced values are released after the awaits, never
    /// at the store, where a task may still read them.
    pub(in super::super) fn eligible_after_tasks(self, f: &HirFunction) -> HashSet<LocalId> {
        let joined =
            f.locals_stamped(|local| local.launch_joins == LaunchJoins::AwaitedAtEveryNormalExit);
        if joined.is_empty() {
            return HashSet::new();
        }
        let (reclaimable, scan) = self.scan(f, &[], joined.clone());
        let candidates: HashSet<LocalId> = reclaimable.intersection(&joined).copied().collect();
        self.floor_of(&candidates, &scan, LaunchUse::JoinedLaunches)
    }

    /// The locals among `candidates` every store of which is a reclaim site, and
    /// whose launches `launches` accounts for.
    fn floor_of(
        self,
        candidates: &HashSet<LocalId>,
        scan: &Scan<'_>,
        launches: LaunchUse,
    ) -> HashSet<LocalId> {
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
                let launched = scan.held_by_launch.contains(id);
                let launches_accounted = match launches {
                    LaunchUse::Unlaunched => !launched,
                    LaunchUse::JoinedLaunches => launched,
                };
                if !launches_accounted {
                    return false;
                }
                // `fresh_init` is load-bearing for safety, not precision: a
                // local with no fresh-alloc initialiser (no `init`, or a param
                // with no `VariableDecl` here) holds an unowned value before its
                // first reassignment, and reclaiming that frees storage it never
                // owned.
                scan.fresh_init.contains(id)
                    && scan.reassigned.contains(id)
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
    /// *including* aliased ones, which the flow analysis refines per store,
    /// and ones moved out later: a move is an escape the analysis places, so a
    /// store it calls a site displaces a value that has not reached it yet.
    pub(in super::super) fn flow_extra_sites(self, f: &HirFunction) -> HashSet<HirNodeId> {
        let (reclaimable, scan) = self.scan(f, &[], HashSet::new());
        // `non_fresh_def` is **not** consulted here, unlike the floor: it
        // describes a store's *out*-state (the slot may become an alias), not
        // the value the store **displaces** — `y = x` says nothing about the
        // buffer `y` held until then, which is what a reclaim frees.
        // `wrong_tier_def` *is* consulted for every shape: the free shape comes
        // from the declaration's plan, so a store that crossed the huge boundary
        // would use the wrong allocator.
        let candidates: HashSet<LocalId> = reclaimable
            .into_iter()
            .filter(|id| scan.fresh_init.contains(id) && !scan.wrong_tier_def.contains(id))
            .collect();
        let hand_overs = scan.hand_overs();
        local_flow::flow_sensitive_sites(f, self.facts, &candidates, &hand_overs)
            .unwrap_or_default()
    }
}

/// How a reclaim floor treats the launches that read a local.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LaunchUse {
    /// No launch reads the local that the floor admits: a launch read keeps
    /// the local out.
    Unlaunched,
    /// Launches read the local and the frame awaits every one, so the floor
    /// admits only a local a launch reads.
    JoinedLaunches,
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
    /// The calls, as an initialiser or a stored value, whose callee hands its
    /// result over: the value is as fresh as an allocation, so the flow
    /// analysis defines the slot with it.
    fresh_values: HashSet<HirNodeId>,
    /// Where each local escapes, by the id of the operand that carries it.
    /// A local whose only entry is one store is dead after that store as far
    /// as ownership goes.
    escape_sites: HashMap<LocalId, Vec<HirNodeId>>,
    /// The `x = c` stores that are the last word on a block-local `c`.
    transfer_candidates: Vec<TransferCandidate>,
    fresh_init: HashSet<LocalId>,
    non_fresh_def: HashSet<LocalId>,
    /// Locals one of whose assigned values allocates in a tier the reclaim's
    /// free would not match. Disqualifying everywhere, flow or not.
    wrong_tier_def: HashSet<LocalId>,
    escaped: HashSet<LocalId>,
    /// The locals whose launches the frame awaits on every normal exit
    /// ([`LaunchJoins::AwaitedAtEveryNormalExit`]).
    joined: HashSet<LocalId>,
    /// The `joined` locals a launch reads: held by a task until its await, not
    /// escaped for good.
    held_by_launch: HashSet<LocalId>,
    /// Nesting depth inside a `spawn` operand. Every local read at depth
    /// `> 0` escapes: the new thread holds the pointer for its whole
    /// lifetime, whatever ownership convention the callee declares, so a
    /// reclaim on the spawning frame's next store would free a buffer the
    /// thread is still reading. A `joined` local is held instead: the task
    /// ends before the frame does, and the release waits for it.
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
            self.escape_sites.entry(id).or_default().push(expr.id);
        }
    }

    /// A local read inside a launch operand. It stays an escape site, so no
    /// store can take it over while a task reads it.
    fn note_launch_read(&mut self, expr: &HirExpr) {
        let HirExprKind::Local(id) = expr.kind else {
            return;
        };
        match self.joined.contains(&id) {
            true => {
                self.held_by_launch.insert(id);
                self.escape_sites.entry(id).or_default().push(expr.id);
            }
            false => self.note_escape(expr),
        }
    }

    /// The stores that hand a block-local's value to another local for good
    /// ([`TransferCandidate::escapes_only_into_transfers`]), and the owning calls: what the
    /// flow analysis needs to call a slot freshly defined by something other
    /// than an allocation expression.
    ///
    /// The source's escapes are the scan's own sites, the positions
    /// [`aliased_operands`] names: the move collector counts the transfer
    /// itself as a move out of the source's block, so asking it would refuse
    /// every transfer into a longer-lived local.
    fn hand_overs(&self) -> HandOvers {
        HandOvers {
            fresh_values: self.fresh_values.clone(),
            transfers: self
                .transfer_candidates
                .iter()
                .filter(|c| {
                    c.escapes_only_into_transfers(&self.escape_sites, &self.transfer_candidates)
                })
                .map(|c| c.store)
                .collect(),
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = block.result.as_ref() {
            self.note_escape(tail);
        }
        let fresh_decl = |init: &HirExpr| is_fresh_owned_alloc(init) || self.owns_result(init);
        let found = TransferCandidate::in_block(block, fresh_decl);
        self.transfer_candidates.extend(found);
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
                    if self.owns_result(init) {
                        self.fresh_values.insert(init.id);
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
            // A `for-of` holds the buffer it walks for its whole run, so a
            // store into the iterated local inside it must not free that buffer.
            // `local_cfg::cond_effect` models the same hold.
            HirStmtKind::ForOf(f) => self.note_escape(&f.iterable),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Inside a `spawn` operand every local read is handed to the new
        // thread, so it escapes regardless of the callee's convention.
        if self.in_spawn > 0 {
            self.note_launch_read(expr);
        }
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = &a.target {
                self.reassigned.insert(*id);
                if self.owns_result(&a.value) {
                    self.fresh_values.insert(a.value.id);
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

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArrayCountCheck, ArrayCountProof, ArraySize, DataInit, FunctionId, HirAllocStrategy,
        HirAllocation, HirArraySegment, HirAssignExpr, HirBlock, HirCallTarget, HirForOfStmt,
        HirForPattern, HirFunction, HirLocal, HirNewArray, HirNodeId, HirProgram, HirSpawn,
        HirType, HirVariableDecl, ParamId, TypeId,
    };

    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
    use crate::hir_passes::memory::drop_insertion::program::returns_fresh;
    use crate::tests::analyze_code_uninlined;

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
                count_proof: Box::new(ArrayCountProof {
                    check: ArrayCountCheck::None,
                    ..Default::default()
                }),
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
            types: ReclaimableTypes {
                value_destructors: &HashSet::new(),
                traits: &HashSet::new(),
                owning_enums: &HashSet::new(),
            },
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
            types: ReclaimableTypes {
                value_destructors: &HashSet::new(),
                traits,
                owning_enums: &HashSet::new(),
            },
        }
        .eligible_reassigned_locals(&p.functions[0])
    }

    /// A callee that *borrows* its single array parameter, so
    /// no party keeps its argument (`holders_of` is empty) — an unresolved or `own`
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

    /// `for (x of l<iterated>) { l0 = fresh(); }` over one local or another.
    fn store_inside_a_for_of_over(iterated: u32) -> HirFunction {
        let walk = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(ELEMENT)),
                iterable: local(iterated),
                body: HirBlock::new(vec![reassign(0, fresh())], sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        );
        func(
            &[(0, arr_ty()), (OTHER, arr_ty())],
            vec![decl(0, fresh()), decl(OTHER, fresh()), walk],
        )
    }

    /// The binding a `for-of` fixture iterates with.
    const ELEMENT: u32 = 50;
    /// A second buffer a fixture may iterate instead.
    const OTHER: u32 = 7;

    /// The loop walks the buffer the store would free: not a floor local.
    #[test]
    fn test_eligible_locals_store_into_the_iterated_local_is_not_reclaimed() {
        let eligible_locals = eligible(store_inside_a_for_of_over(0));
        assert!(!eligible_locals.contains(&LocalId::new(0)));
    }

    /// Control: the same store under a loop over another buffer is reclaimed.
    #[test]
    fn test_eligible_locals_store_under_a_loop_over_another_local_is_reclaimed() {
        let eligible_locals = eligible(store_inside_a_for_of_over(OTHER));
        assert!(eligible_locals.contains(&LocalId::new(0)));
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
    /// a borrowing callee has no holder for its argument.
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

    /// `reassign` at a chosen node id, so a flow site can be named by it.
    fn reassign_at(id: u32, target: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(id),
            sp(),
            arr_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(target)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// `borrowing_callee()(local)` typed as the array it would hand back. The
    /// callee borrows its argument, so the argument is read and not moved.
    fn borrowed_call_of(local_id: u32) -> HirExpr {
        expr(
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![local(local_id)],
                callee_span: sp(),
                effect: Default::default(),
            }),
            arr_ty(),
        )
    }

    /// The flow-sensitive reclaim sites of `f`, with `others` following it as
    /// its callees and `moved` the locals the move collector gave away.
    fn flow_sites_of(
        f: HirFunction,
        others: Vec<HirFunction>,
        moved: &HashSet<LocalId>,
    ) -> HashSet<HirNodeId> {
        let mut p = HirProgram::new();
        p.push_function(f);
        for o in others {
            p.push_function(o);
        }
        let facts = OwnershipFacts::build(&p);
        let dispatch = TraitDispatch::of(&p);
        let returns_owned_fresh = returns_fresh::compute(&p, &facts, &dispatch);
        ReclaimInputs {
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            moved_out: moved,
            types: ReclaimableTypes {
                value_destructors: &HashSet::new(),
                traits: &HashSet::new(),
                owning_enums: &HashSet::new(),
            },
        }
        .flow_extra_sites(&p.functions[0])
    }

    /// The flow-insensitive floor of `f` with `moved` as the move collector's
    /// answer.
    fn floor_with_moved(f: HirFunction, moved: &HashSet<LocalId>) -> HashSet<LocalId> {
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        let dispatch = TraitDispatch::of(&p);
        let returns_owned_fresh = returns_fresh::compute(&p, &facts, &dispatch);
        ReclaimInputs {
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            moved_out: moved,
            types: ReclaimableTypes {
                value_destructors: &HashSet::new(),
                traits: &HashSet::new(),
                owning_enums: &HashSet::new(),
            },
        }
        .eligible_reassigned_locals(&p.functions[0])
    }

    /// `let s = fresh(); s = fresh()@10; s = borrowed(s)@20;`. Both stores
    /// displace a buffer nothing else holds, so both are sites; the walker
    /// decides *when* to release (after the store, from a snapshot, for the one
    /// whose value reads `s`) and refuses the one whose value is no allocation.
    #[test]
    fn test_flow_sites_keep_a_store_whose_value_reads_the_local_it_overwrites() {
        let build = || {
            func(
                &[(0, arr_ty())],
                vec![
                    decl(0, fresh()),
                    reassign_at(10, 0, fresh()),
                    reassign_at(20, 0, borrowed_call_of(0)),
                ],
            )
        };
        let sites = flow_sites_of(build(), vec![borrowing_callee()], &HashSet::new());
        assert!(
            sites.contains(&HirNodeId::new(10)),
            "the control store displaces a buffer nothing reads, so it is a site"
        );
        assert!(
            sites.contains(&HirNodeId::new(20)),
            "the displaced buffer is still uniquely owned when the new value reads it"
        );
    }

    /// A callee taking its single array parameter by `kind`, `is_async` when
    /// it is a coroutine.
    fn keeping_callee(kind: OwnershipKind, is_async: bool) -> HirFunction {
        HirFunction {
            params: vec![axle_hir::HirParameter {
                id: ParamId::new(0),
                name: "b".to_string(),
                ty: arr_ty(),
                ownership: kind,
                span: sp(),
                ..Default::default()
            }],
            is_async,
            ..Default::default()
        }
    }

    /// `callee(local(0));` as a statement, the callee being function 1.
    fn hand_to_callee() -> HirStmt {
        let call = expr(
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![local(0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
            HirType::Unit,
        );
        HirStmt::new(HirStmtKind::Expression(call), sp())
    }

    /// A local that moves out is a flow site up to its move and not after it,
    /// whichever party keeps the argument: the store before the move displaces
    /// a value only the local holds, the store after it one the new holder
    /// reads. The move collector's set is not consulted: the move is an escape
    /// the analysis places.
    #[test]
    fn test_flow_sites_a_local_moved_out_is_a_site_before_its_move_only() {
        let build = || {
            func(
                &[(0, arr_ty())],
                vec![
                    decl(0, fresh()),
                    reassign_at(10, 0, fresh()),
                    hand_to_callee(),
                    reassign_at(20, 0, fresh()),
                ],
            )
        };
        let moved = HashSet::from([LocalId::new(0)]);
        for (keeper, is_async) in [
            (OwnershipKind::Owned, false),
            (OwnershipKind::Borrowed, true),
        ] {
            let sites = flow_sites_of(build(), vec![keeping_callee(keeper, is_async)], &moved);
            assert!(
                sites.contains(&HirNodeId::new(10)),
                "{keeper:?} async={is_async}: the store ahead of the move is a site"
            );
            assert!(
                !sites.contains(&HirNodeId::new(20)),
                "{keeper:?} async={is_async}: the store after the move is not"
            );
        }
    }

    /// A store into the huge tier disqualifies its whole local, so the flow
    /// refinement must not offer that local any store — while a sibling local
    /// with only ordinary stores keeps its site.
    #[test]
    fn test_flow_sites_exclude_a_local_with_a_huge_tier_store_and_keep_its_sibling() {
        let f = func(
            &[(0, arr_ty()), (1, arr_ty())],
            vec![
                decl(0, fresh()),
                decl(1, fresh()),
                reassign_at(10, 0, huge()),
                reassign_at(20, 1, fresh()),
            ],
        );
        let sites = flow_sites_of(f, vec![], &HashSet::new());
        assert!(
            !sites.contains(&HirNodeId::new(10)),
            "the wrong-tier store must not be reclaimed with the mmap tier's free"
        );
        assert!(
            sites.contains(&HirNodeId::new(20)),
            "the sibling local is not disqualified by another local's huge store"
        );
    }

    /// `spawn s` hands the buffer to a thread that outlives the store, so the
    /// flow refinement must treat the spawned local as aliased from then on.
    #[test]
    fn test_flow_sites_skip_a_store_after_the_local_was_spawned() {
        let quiet = func(
            &[(0, arr_ty())],
            vec![decl(0, fresh()), reassign_at(10, 0, fresh())],
        );
        assert!(
            flow_sites_of(quiet, vec![], &HashSet::new()).contains(&HirNodeId::new(10)),
            "control: without the spawn the store is a site"
        );
        let spawned = func(
            &[(0, arr_ty())],
            vec![
                decl(0, fresh()),
                spawn_stmt(local(0)),
                reassign_at(10, 0, fresh()),
            ],
        );
        assert!(
            !flow_sites_of(spawned, vec![], &HashSet::new()).contains(&HirNodeId::new(10)),
            "the thread holds the buffer past the store, so the store is not a site"
        );
    }

    /// The floor refuses a local the move collector gave away even when every
    /// one of its stores is a fresh allocation.
    #[test]
    fn test_eligible_locals_a_local_moved_out_is_not_reclaimed_though_every_store_is_fresh() {
        let build = || {
            func(
                &[(0, arr_ty())],
                vec![decl(0, fresh()), reassign(0, fresh())],
            )
        };
        assert_eq!(
            floor_with_moved(build(), &HashSet::new()),
            HashSet::from([LocalId::new(0)]),
            "control: the unmoved local is reclaimed"
        );
        assert!(
            floor_with_moved(build(), &HashSet::from([LocalId::new(0)])).is_empty(),
            "a local its new holder owns must not be reclaimed"
        );
    }

    /// `s = null` owns nothing, so it neither disqualifies the local nor
    /// supplies a value to free: the later fresh store still reclaims the one
    /// the null store left (a `free(null)`).
    #[test]
    fn test_eligible_locals_null_store_does_not_disqualify_the_reclaim() {
        let f = func(
            &[(0, arr_ty())],
            vec![
                decl(0, fresh()),
                reassign(0, expr(HirExprKind::NullLiteral, arr_ty())),
                reassign(0, fresh()),
            ],
        );
        assert_eq!(eligible(f), HashSet::from([LocalId::new(0)]));
    }

    /// The statement at the top level of `stmts` that frees a local.
    fn freed_arrays_in(stmts: &[HirStmt]) -> Vec<LocalId> {
        stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                HirStmtKind::FreeArray { ptr, .. } | HirStmtKind::DropArray { ptr, .. } => {
                    match &ptr.kind {
                        HirExprKind::Local(local) => Some(*local),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    }

    fn is_assignment_to_a_local(stmt: &HirStmt) -> bool {
        matches!(&stmt.kind, HirStmtKind::Expression(e)
            if matches!(&e.kind, HirExprKind::Assign(a) if matches!(a.target, HirLValue::Local(_))))
    }

    fn named_function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
    }

    fn named_local(f: &HirFunction, name: &str) -> LocalId {
        f.locals
            .iter()
            .find(|l| l.name == name)
            .map(|l| l.id)
            .expect("the fixture declares the local")
    }

    /// `s` is grown once from `n`, then again by a count that reads `s`'s own
    /// first element. The second store's count is evaluated from the buffer
    /// that store is about to replace.
    const RESIZE_FROM_ITS_OWN_ELEMENT: &str = "
fn resize(n : i64) : i64 {
    let mut s : i64[] = new i64[n];
    s = new i64[n + 1];
    s = new i64[s[0] + 1];
    return s[0];
}
";

    /// Source-level form of the hazard the hand-built flow test pins: a store
    /// whose count reads `s` evaluates against the buffer it is about to
    /// replace, so that buffer must still be live when the store runs.
    ///
    /// A computed store copies the displaced buffer into a temp and frees the
    /// copy after the store. Before the second store the only buffer freed is
    /// therefore the first store's displaced one, through its copy and behind
    /// the first store; `s` itself is never freed there, and the second store's
    /// own copy is freed only once the store has run.
    #[test]
    fn test_reclaim_is_not_taken_before_a_store_whose_size_reads_the_overwritten_buffer() {
        let program = analyze_code_uninlined(RESIZE_FROM_ITS_OWN_ELEMENT);
        let f = named_function(&program, "resize");
        let s = named_local(f, "s");
        let stores: Vec<usize> = f
            .body
            .stmts
            .iter()
            .enumerate()
            .filter(|(_, stmt)| is_assignment_to_a_local(stmt))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(stores.len(), 2, "the fixture has two stores to `s`");
        let HirStmtKind::VariableDecl(first_copy) = &f.body.stmts[stores[0] - 1].kind else {
            panic!("a copy of the displaced buffer precedes the first store");
        };
        assert!(
            matches!(
                first_copy.init.as_ref().map(|init| &init.kind),
                Some(HirExprKind::Local(held)) if *held == s
            ),
            "the copy reads `s`: {first_copy:?}"
        );
        let before_second_store = &f.body.stmts[..stores[1]];
        assert_eq!(
            freed_arrays_in(before_second_store),
            vec![first_copy.local],
            "only the first store's displaced buffer, through its copy, may be freed before the second store: {:?}",
            f.body.stmts.iter().map(|st| &st.kind).collect::<Vec<_>>()
        );
        let first_release = f.body.stmts[..stores[1]]
            .iter()
            .position(|stmt| !freed_arrays_in(std::slice::from_ref(stmt)).is_empty())
            .expect("the first copy is freed before the second store");
        assert!(
            first_release > stores[0],
            "the copy is freed behind the store, never ahead of it"
        );
    }

    /// The enum every enum fixture below stores through.
    const SLOT_ENUM: TypeId = TypeId(9);
    /// The class a `Slot::Full` payload owns.
    const NODE_CLASS: TypeId = TypeId(7);

    fn slot_ty() -> HirType {
        HirType::User(SLOT_ENUM)
    }

    fn owned_node_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(NODE_CLASS)))
    }

    /// `new Node()`, a fresh owned object.
    fn fresh_node() -> HirExpr {
        expr(
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: NODE_CLASS,
                args: vec![],
                strategy: HirAllocStrategy::LibcMalloc,
                unwind: Default::default(),
            }),
            owned_node_ty(),
        )
    }

    /// A read of a node somebody else owns.
    fn borrowed_node() -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(5)), owned_node_ty())
    }

    /// `Slot::Full(payload)`.
    fn full_slot(payload: HirExpr) -> HirExpr {
        expr(
            HirExprKind::EnumCtor {
                enum_ty: SLOT_ENUM,
                variant_index: 1,
                discriminant: 1,
                payload: vec![payload],
            },
            slot_ty(),
        )
    }

    /// The floor over `f`, with `owning_enums` naming the enums whose payload
    /// owns a resource.
    fn eligible_with_enums(f: HirFunction, owning_enums: &HashSet<TypeId>) -> HashSet<LocalId> {
        let mut p = HirProgram::new();
        p.push_function(f);
        let facts = OwnershipFacts::build(&p);
        let dispatch = TraitDispatch::of(&p);
        let returns_owned_fresh = returns_fresh::compute(&p, &facts, &dispatch);
        ReclaimInputs {
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            moved_out: &HashSet::new(),
            types: ReclaimableTypes {
                value_destructors: &HashSet::new(),
                traits: &HashSet::new(),
                owning_enums,
            },
        }
        .eligible_reassigned_locals(&p.functions[0])
    }

    /// `let s = Slot::Full(new Node()); s = Slot::Full(new Node());`
    fn enum_replaced_by(payload: HirExpr) -> HirFunction {
        func(
            &[(0, slot_ty())],
            vec![
                decl(0, full_slot(fresh_node())),
                reassign(0, full_slot(payload)),
            ],
        )
    }

    #[test]
    fn test_eligible_locals_enum_with_an_owning_payload_replaced_by_a_fresh_one_is_reclaimed() {
        let owning = HashSet::from([SLOT_ENUM]);
        let eligible = eligible_with_enums(enum_replaced_by(fresh_node()), &owning);
        assert_eq!(eligible, HashSet::from([LocalId::new(0)]));
    }

    #[test]
    fn test_eligible_locals_enum_without_an_owning_payload_is_not_reclaimed() {
        let eligible = eligible_with_enums(enum_replaced_by(fresh_node()), &HashSet::new());
        assert!(eligible.is_empty(), "a plain enum owns nothing to release");
    }

    #[test]
    fn test_eligible_locals_enum_replaced_by_a_borrowed_payload_is_not_reclaimed() {
        let owning = HashSet::from([SLOT_ENUM]);
        let eligible = eligible_with_enums(enum_replaced_by(borrowed_node()), &owning);
        assert!(
            eligible.is_empty(),
            "a payload somebody else owns makes the enum a second holder"
        );
    }
}
