//! `EscapeCollector` — read-only `HirVisit` walk that records every
//! `HeapAlloc` `HirNodeId` whose owning value can outlive its
//! declaring scope. The set is consumed by
//! [`super::promoter::StackPromoter`] to decide which allocations
//! stay heap-resident vs. get rewritten to `StackAlloc`.
//!
//! This module owns the state and the escape rules — *what* escapes;
//! [`walk`] owns the exhaustive per-variant descent that decides *where* each
//! rule applies (a new `HirExprKind` breaks the build there, which is the
//! point); [`reassign`] records the edge a local rebound after its declaration
//! leaves, and [`super::seal`] owns the alias fixpoint that closes over the
//! reassignment edges both promotion stages record.

use std::collections::{HashMap, HashSet};
use std::mem;
use std::ptr;

use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::verdict::LentArguments;

use axle_hir::expr::{AggregateFlow, HirCallExpr, HirExpr, HirExprKind, HirSpawn};
use axle_hir::stmt::HirBlock;

use axle_sema_facts::ownership::retention::{ConstructorArgument, OwnershipFacts};

use super::seal::ReassignSource;
use super::OriginMap;
use crate::hir_passes::memory::drop_insertion::{CallMoves, TakenFields};

mod entry;
mod reassign;
mod walk;

use entry::LaunchArguments;
pub(in crate::hir_passes::memory::escape) use entry::{
    collect_escaped_block, escapes_beyond_launches, EscapeBody, EscapeSets,
};

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    /// Local slots observed in an escaping read position. A heap value
    /// later reassigned into one of these escapes too — reconciled by
    /// [`super::seal::seal`].
    escaped_locals: HashSet<LocalId>,
    /// The allocations kept off the stack for a reason that is not an escape
    /// ([`Self::pinning_off_the_stack`]), and the slots that carry it.
    pinned: HashSet<HirNodeId>,
    pinned_locals: HashSet<LocalId>,
    /// `(target_local, source)` for every reassignment to a local.
    reassigns: Vec<(LocalId, ReassignSource)>,
    /// Number of loop statements enclosing the node being visited. `0`
    /// means the walk is in straight-line frame scope, where every slot
    /// is written at most once per frame and no slot can be reused
    /// across iterations.
    loop_depth: u32,
    /// Local slot → the `loop_depth` its declaration sits at. A slot
    /// written at a *deeper* depth than it was declared at is written
    /// from inside a loop it outlives — see [`Self::outlives_iteration`].
    decl_loop_depth: HashMap<LocalId, u32>,
    facts: &'a OwnershipFacts,
    /// Who holds a call argument once the call returns, as `drop_insertion`
    /// reads it.
    calls: CallMoves<'a>,
    /// The classes whose objects run a destructor when they die.
    torn_down: &'a HashSet<TypeId>,
    /// The fields this body's returns take out of a holder it releases: such a
    /// return hands out the object and leaves the holder in the frame.
    taken: &'a TakenFields,
    local_origins: &'a OriginMap<'a>,
    launches: LaunchArguments,
    /// The launches awaited where they are made whose result may name an
    /// argument, by address: their arguments stay with the frame.
    awaited_views: HashSet<*const HirExpr>,
}

impl<'a> EscapeCollector<'a> {
    /// Peel through `Cast` wrappers and mark the underlying node if it
    /// is a `HeapAlloc`. A `Local` read whose binding was initialised
    /// from a `HeapAlloc` (tracked in `local_origins`) marks that
    /// origin too — without this, `let p = new T(); return p;`
    /// would let `StackPromoter` rewrite the `HeapAlloc` even though
    /// its pointer escapes the frame.
    /// A returned value escapes, unless it is an object the return takes out
    /// of its holder's field: the field is emptied before the holder dies, so
    /// the holder stays, and the object came in through a constructor argument
    /// the callee keeps.
    fn mark_returned(&mut self, expr: &HirExpr) {
        if self.taken.takes_out(expr) {
            return;
        }
        self.mark_if_heap(expr);
    }

    /// The tail of a block leaves it like a returned value: what the block made or named
    /// outlives it. A name from outside does not: it goes on past the block, and whatever
    /// receives the value of the block is followed to it.
    fn mark_block_tail(&mut self, block: &HirBlock) {
        if block.yields_a_name_from_outside() {
            return;
        }
        if let Some(tail) = &block.result {
            self.mark_if_heap(tail);
        }
    }

    /// Keep on the heap what a `drop` of `operand` releases: the allocator is
    /// handed its address, which a frame slot is not.
    ///
    /// Dropping a place it empties ends the object in that place, not the
    /// holder: the frame still owns the holder and releases it. Any other
    /// projection leaves its place set, so the holder escapes rather than run
    /// a teardown that would release the object a second time.
    fn mark_dropped(&mut self, operand: &HirExpr) {
        match operand.is_emptied_by_a_drop() {
            true => self.pinning_off_the_stack(|collector| collector.mark_if_heap(operand)),
            false => self.mark_if_heap(operand),
        }
    }

    fn mark_if_heap(&mut self, expr: &HirExpr) {
        // The same notion of "the same place" the release side uses: `*&p` and a
        // block ending in `p` escape what `p` does.
        let expr = expr.peel_transparent();
        if expr.is_counted_projection() {
            return;
        }
        self.mark_reaching_allocs(expr);
    }

    /// The allocations `expr` reaches, escaped with it — the walk under
    /// [`Self::mark_if_heap`]. A receiver met here is not asked whether it
    /// carries its own count: what escapes through it is what it holds.
    fn mark_reaching_allocs(&mut self, expr: &HirExpr) {
        let expr = expr.peel_transparent();

        if let Some(container) = self.facts.container_kept_by(expr) {
            return self.mark_reaching_allocs(container);
        }
        // The value of a conditional is whichever arm ran, so a conditional that
        // escapes escapes every arm; one that stays in its frame leaves its arms
        // confined. No early return: a `Block` falls through to the tail it
        // already peeled to.
        if let Some(cf) = expr.as_control_flow() {
            cf.for_each_branch(|arm| self.mark_if_heap(arm));
        }
        // A literal that leaves takes every value it carries with it.
        if let AggregateFlow::Stores(operands) = expr.aggregate_flow() {
            for operand in operands {
                self.mark_if_heap(operand);
            }
            return;
        }
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => {
                self.escaped.insert(expr.id);
            }

            // A capturing closure carries a heap environment when it
            // escapes: treat the `Closure` node exactly like a `HeapAlloc`
            // so the tier promoter downgrades a non-escaping one to a stack
            // environment and keeps an escaping one on the heap.
            HirExprKind::Closure(_) => {
                self.escaped.insert(expr.id);
            }
            HirExprKind::Cast(c) => self.mark_reaching_allocs(&c.expr),
            // A result that may be an argument escapes that argument with it:
            // `return a.me()` hands `a` out, and `return await view(h)` hands
            // out what `view`'s value names of `h`.
            HirExprKind::Call(_) | HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
                for arg in self.local_origins.arguments_named_by(expr) {
                    self.mark_reaching_allocs(arg);
                }
            }
            HirExprKind::Local(id) => {
                // The binding's `let`-init origins (every arm of a branching
                // init) escape — and
                // the slot itself is recorded so a value *reassigned* into
                // it later (which `local_origins` does not track) is
                // reconciled in `seal`.
                self.escaped
                    .extend(self.local_origins.origins_of_local(*id));
                self.escaped_locals.insert(*id);
            }
            HirExprKind::AddrOf(inner) => self.mark_reaching_allocs(inner),
            _ => {}
        }
    }

    /// Escape argument `index` of `call_expr` when a party holds it past the
    /// call.
    ///
    /// A machine callee's coroutine frame is such a party, unless the creation
    /// leaves its borrowed arguments with the caller
    /// ([`LentArguments::CallerKeeps`]), which then outlives the frame's last
    /// read. A future stored, returned, passed on or awaited later may still be
    /// read by its frame after the caller's release, so the frame stays a
    /// holder there even where the release side strikes it
    /// ([`CallMoves::argument_holders`]).
    ///
    /// The argument the caller keeps stays off the stack rather than confined:
    /// the frame reads it through its address across a suspension, and should
    /// the release side read the frame as taking it over after all, the block
    /// it releases is one the allocator owns.
    fn mark_call_argument(&mut self, call_expr: &HirExpr, call: &HirCallExpr, index: usize) {
        let Some(arg) = call.args.get(index) else {
            return;
        };
        if !self.facts.holders_of(&call.target, index).any() {
            return;
        }
        let caller_keeps = call.effect.lent_arguments() == LentArguments::CallerKeeps;
        let nobody_holds = !self.calls.argument_holders(call_expr, index).any();
        match caller_keeps && nobody_holds {
            true => self.pinning_off_the_stack(|collector| collector.mark_if_heap(arg)),
            false => self.mark_if_heap(arg),
        }
    }

    /// Note `future`, the operand of an `await`, when it launches a task whose
    /// result may name an argument. The frame reads that result as the call's
    /// own value, so what the value names is followed as for a plain call.
    fn note_awaited_view(&mut self, future: &HirExpr) {
        let future = future.peel_transparent();
        let HirExprKind::Spawn(spawn) = &future.kind else {
            return;
        };
        if self.calls.results.result_may_borrow_arguments(&spawn.call) {
            self.awaited_views.insert(ptr::from_ref(future));
        }
    }

    /// Escape what the task `launch` starts captures past the frame: the value
    /// it runs on and each of its arguments, whichever form the launch takes.
    fn mark_launch(&mut self, launch: &HirExpr, spawn: &HirSpawn) {
        if self.launches == LaunchArguments::Ignored {
            return;
        }
        if self.awaited_views.contains(&ptr::from_ref(launch)) {
            return self.mark_awaited_view(spawn);
        }
        self.mark_if_heap(&spawn.call);
        for arg in spawn.launch_args() {
            self.mark_if_heap(arg);
        }
    }

    /// Keep off the stack the arguments a task awaited on the spot reads: the
    /// frame outlives the task and still releases them. One the callee keeps
    /// escapes as from any call.
    fn mark_awaited_view(&mut self, spawn: &HirSpawn) {
        for (index, arg) in spawn.launch_args().iter().enumerate() {
            match self.calls.argument_holders(&spawn.call, index).any() {
                true => self.mark_if_heap(arg),
                false => self.pinning_off_the_stack(|collector| collector.mark_if_heap(arg)),
            }
        }
    }

    /// Escape only the `new Class(..)` arguments the class RETAINS — an
    /// `own` parameter stored into a field the container owns and later
    /// frees. A `borrow` read-through argument (the ctor reads its fields
    /// and keeps no reference) is a frame-local temporary and stays
    /// stack-promotable.
    ///
    /// This mirrors the arena pass's `place_ctor_arg` and the plain-`Call`
    /// arm's retention consult — the shared rule across the `HeapAlloc` /
    /// `StackAlloc` / `SharedAlloc` / `ArenaAlloc` nodes, whose payload
    /// structs differ but both carry `(ty, args)`.
    fn mark_retained_ctor_args(&mut self, alloc: &HirExpr) {
        // The constructor can park the object it builds — in a field of an
        // argument, a global, a collection — where its holder releases it as an
        // allocator-owned block, which a frame slot is not. The same proof the
        // raising-constructor release rests on.
        if self.facts.allocation_may_park_receiver(alloc) {
            self.mark_reaching_allocs(alloc);
        }
        self.mark_kept_args(self.facts.allocation_ctor_args(alloc));
    }

    /// Mark what a constructor, run by a `new` or by a `super(…)`, keeps of `args`.
    fn mark_kept_args(&mut self, args: Vec<ConstructorArgument<'_>>) {
        for arg in args {
            if arg.retains() {
                self.mark_if_heap(arg.value);
            }
        }
    }

    /// Run `mark` with every allocation and slot it marks recorded as kept off
    /// the stack, not as escaping.
    ///
    /// The two reasons a reassignment keeps a value off the stack — a slot
    /// reused while a later iteration reads it, a destructor owed at each
    /// overwrite — are tier questions: the frame still owns the value and
    /// still releases it. Recorded as an escape, they told `drop_insertion`
    /// that somebody else releases it, and nobody did.
    fn pinning_off_the_stack(&mut self, mark: impl FnOnce(&mut Self)) {
        let escaped = mem::take(&mut self.escaped);
        let escaped_locals = mem::take(&mut self.escaped_locals);
        mark(self);
        self.pinned.extend(mem::replace(&mut self.escaped, escaped));
        self.pinned_locals
            .extend(mem::replace(&mut self.escaped_locals, escaped_locals));
    }

    /// Pin `local`'s declaring loop depth. The first record wins: a
    /// slot is declared once, and the C-style `for` init is pinned at
    /// the enclosing depth before the descent revisits it inside the
    /// loop (see [`HirVisit::visit_stmt`]).
    fn record_decl_scope(&mut self, local: LocalId) {
        self.decl_loop_depth.entry(local).or_insert(self.loop_depth);
    }
}
