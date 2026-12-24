//! The one walk the local reclaim reads: per local of a body, whether it is
//! born fresh, reassigned, given a value that is not a fresh allocation, moved
//! or aliased out, or read by a launch.
//!
//! Entry: a body whose reclaimable-typed locals are known. Exit: the facts
//! [`super::local_reclaim`] asks its floor and its flow sites of.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, StorageOrigin};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::reclaim::{is_fresh_owned_alloc, is_huge_tier_alloc};

use super::aliasing::aliased_operands;
use super::local_cfg::HandOvers;
use super::store_transfer::TransferCandidate;
use crate::hir_passes::memory::drop_insertion::bindings::fresh_storage::FreshStorage;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// One walk gathering, per local: whether it has a fresh-alloc initialiser
/// (`fresh_init`), whether it is reassigned, whether any value assigned to
/// it is not a direct fresh allocation (`non_fresh_def`), and whether it is
/// moved or aliased out (`escaped`).
pub(super) struct Scan<'a> {
    /// What a call leaves its caller holding: the answer the teardown of a
    /// binding a call initialises is registered on.
    pub(super) callees: CalleeReturns<'a>,
    /// Entry bindings of a solely-owned `own` parameter: their `Param`
    /// initialiser is the transfer, and counts as the fresh value it is.
    pub(super) transferred: HashSet<LocalId>,
    pub(super) reassigned: HashSet<LocalId>,
    /// The calls, as an initialiser or a stored value, whose callee hands its
    /// result over: the value is as fresh as an allocation, so the flow
    /// analysis defines the slot with it.
    pub(super) fresh_values: HashSet<HirNodeId>,
    /// Where each local escapes, by the id of the operand that carries it.
    /// A local whose only entry is one store is dead after that store as far
    /// as ownership goes.
    pub(super) escape_sites: HashMap<LocalId, Vec<HirNodeId>>,
    /// The `x = c` stores that are the last word on a block-local `c`.
    pub(super) transfer_candidates: Vec<TransferCandidate>,
    pub(super) fresh_init: HashSet<LocalId>,
    pub(super) non_fresh_def: HashSet<LocalId>,
    /// Locals one of whose assigned values allocates in a tier the reclaim's
    /// free would not match. Disqualifying everywhere, flow or not.
    pub(super) wrong_tier_def: HashSet<LocalId>,
    pub(super) escaped: HashSet<LocalId>,
    /// The locals whose launches the frame awaits on every normal exit
    /// ([`LaunchJoins::AwaitedAtEveryNormalExit`]).
    pub(super) joined: HashSet<LocalId>,
    /// The `joined` locals a launch reads: held by a task until its await, not
    /// escaped for good.
    pub(super) held_by_launch: HashSet<LocalId>,
    /// Nesting depth inside a `spawn` operand. Every local read at depth
    /// `> 0` escapes: the new thread holds the pointer for its whole
    /// lifetime, whatever ownership convention the callee declares, so a
    /// reclaim on the spawning frame's next store would free a buffer the
    /// thread is still reading. A `joined` local is held instead: the task
    /// ends before the frame does, and the release waits for it.
    pub(super) in_spawn: u32,
}

impl Scan<'_> {
    /// `true` when `value` leaves this local the sole owner of what it holds:
    /// a direct allocation, a call whose callee hands its result over, or a
    /// choice between such values.
    ///
    /// The second half is what makes a helper that *builds* a buffer —
    /// `copyOf(src, n)`, a reader's `spillFrom` — as reclaimable as the
    /// `malloc` it wraps. Without it, re-binding a local from such a call
    /// leaked every superseded value, which on the shape a byte-stream reader
    /// is written in is a leak per loop iteration.
    ///
    /// [`CalleeReturns::hands_over_value`] rather than the stricter freshness: it
    /// is the verdict the walker already registers this
    /// binding's scope-exit release on, so the release the reclaim performs
    /// and the one it anticipates are the same claim about the same value.
    fn owns_result(&self, value: &HirExpr) -> bool {
        self.callees.hands_over_value(value)
            || FreshStorage::of(value, self.callees).is_released_by_the_binding()
            || self.owns_every_struct_of(value)
    }

    /// `true` when `value` chooses among struct values, each a literal over
    /// storage made in place or a result handed over.
    fn owns_every_struct_of(&self, value: &HirExpr) -> bool {
        let arms = value.value_leaves_through_casts();
        let mut structs = 0;
        let all_owned = arms.iter().filter(|arm| !arm.leaves_join()).all(|arm| {
            let literal = matches!(arm.storage_origin(), StorageOrigin::StructLiteral(_));
            structs += usize::from(literal);
            match literal {
                true => is_fresh_owned_alloc(arm),
                false => self.callees.hands_over_value(arm),
            }
        });
        value.is_branching_value() && all_owned && structs > 0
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
    pub(super) fn hand_overs(&self) -> HandOvers {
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
            HirStmtKind::Return(None)
            | HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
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
        for operand in aliased_operands(expr, self.callees.facts) {
            self.note_escape(operand);
        }

        // `spawn f(s)` hands `s` to a thread outliving the spawning frame, so
        // the whole operand is walked at spawn depth, marking every local it
        // reads: a borrowed parameter still keeps the pointer live on the other
        // thread.
        match &expr.kind {
            HirExprKind::Spawn(_) => {
                self.in_spawn += 1;
                walk_hir_expr(self, expr);
                self.in_spawn -= 1;
            }
            _ => walk_hir_expr(self, expr),
        }
    }
}
