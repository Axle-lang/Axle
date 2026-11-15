//! `EscapeCollector` — read-only `HirVisit` walk that records every
//! `HeapAlloc` `HirNodeId` whose owning value can outlive its
//! declaring scope. The set is consumed by
//! [`super::promoter::StackPromoter`] to decide which allocations
//! stay heap-resident vs. get rewritten to `StackAlloc`.
//!
//! This module owns the state and the escape rules — *what* escapes;
//! [`walk`] owns the exhaustive per-variant descent that decides *where* each
//! rule applies (a new `HirExprKind` breaks the build there, which is the
//! point), and [`super::seal`] owns the alias fixpoint that closes over the
//! reassignment edges both promotion stages record.

use axle_hir::HirType;

use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::seal::{seal, ReassignSource, SealPlan};
use super::{OriginMap, OriginVariants};

mod walk;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::HirVisit;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, LocalId, TypeId};

/// What the escape walk learns about a body's allocations: two facts, read by
/// two consumers.
pub(super) struct EscapeSets {
    /// The allocations a reference to which survives the frame's hold on
    /// them: their release belongs to whoever they escaped to.
    pub(super) escapes: HashSet<HirNodeId>,
    /// The allocations kept off the stack although the frame still owns
    /// them: a frame slot would be reused while they are read, or torn down
    /// once over values released one by one.
    pub(super) off_the_stack: HashSet<HirNodeId>,
}

/// Run a read-only escape walk on `block` and return which `HeapAlloc` nodes
/// escape and which only stay off the stack.
///
/// `torn_down` names the classes whose objects run a destructor when they die.
pub(super) fn collect_escaped_block(
    block: &HirBlock,
    facts: &OwnershipFacts,
    torn_down: &HashSet<TypeId>,
) -> EscapeSets {
    let local_origins = OriginMap::build(block, OriginVariants::HeapOnly);
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        escaped_locals: HashSet::new(),
        pinned: HashSet::new(),
        pinned_locals: HashSet::new(),
        reassigns: Vec::new(),
        loop_depth: 0,
        decl_loop_depth: HashMap::new(),
        facts,
        torn_down,
        local_origins: &local_origins,
    };
    collector.visit_block(block);
    let escapes = seal(SealPlan {
        escaped_locals: collector.escaped_locals,
        escaped_allocs: collector.escaped,
        reassigns: &collector.reassigns,
        origins: &local_origins,
    });
    let pinned = seal(SealPlan {
        escaped_locals: collector.pinned_locals,
        escaped_allocs: collector.pinned,
        reassigns: &collector.reassigns,
        origins: &local_origins,
    });
    EscapeSets {
        off_the_stack: pinned.difference(&escapes).copied().collect(),
        escapes,
    }
}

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
    /// The classes whose objects run a destructor when they die.
    torn_down: &'a HashSet<TypeId>,
    local_origins: &'a OriginMap,
}

impl<'a> EscapeCollector<'a> {
    /// Peel through `Cast` wrappers and mark the underlying node if it
    /// is a `HeapAlloc`. A `Local` read whose binding was initialised
    /// from a `HeapAlloc` (tracked in `local_origins`) marks that
    /// origin too — without this, `let p = new T(); return p;`
    /// would let `StackPromoter` rewrite the `HeapAlloc` even though
    /// its pointer escapes the frame.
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

        // A field / element read whose value escapes carries its container's
        // ownership — peel to the receiver and escape it too (see
        // `super::peel_escape_receiver`).
        if let Some(recv) = super::peel_escape_receiver(expr) {
            return self.mark_reaching_allocs(recv);
        }
        // The value of a conditional is whichever arm ran, so a conditional that
        // escapes escapes every arm; one that stays in its frame leaves its arms
        // confined. No early return: a `Block` falls through to the tail it
        // already peeled to.
        if let Some(cf) = expr.as_control_flow() {
            cf.for_each_branch(|arm| self.mark_if_heap(arm));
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

    /// Escape only the `new Class(..)` arguments the class RETAINS — an
    /// `own` parameter stored into a field the container owns and later
    /// frees. A `borrow` read-through argument (the ctor reads its fields
    /// and keeps no reference) is a frame-local temporary and stays
    /// stack-promotable. A closure argument is always escaped: the callee
    /// may store it past this frame (at worst a leak, never a dangle).
    ///
    /// This mirrors the arena pass's `place_ctor_arg` and the plain-`Call`
    /// arm's retention consult — the shared rule across the `HeapAlloc` /
    /// `StackAlloc` / `SharedAlloc` / `ArenaAlloc` nodes, whose payload
    /// structs differ but both carry `(ty, args)`.
    fn mark_retained_ctor_args(&mut self, alloc: &HirExpr) {
        for arg in self.facts.allocation_ctor_args(alloc) {
            if arg.retains() || matches!(arg.value.ty, HirType::Function(_)) {
                self.mark_if_heap(arg.value);
            }
        }
    }

    /// Record a reassignment `target = rhs` to a local slot. The RHS's
    /// heap origin (or its alias source local) is remembered so
    /// [`super::seal::seal`] can let escape flow from an escaping `target`
    /// back to the alloc it holds — the path `local_origins` cannot see
    /// because it only maps `VariableDecl` inits, never later `Assign`s.
    fn record_local_reassign(&mut self, target: &HirLValue, rhs: &HirExpr) {
        // A parameter slot is not tracked through `local_origins`, so what it is
        // handed may leave through the parameter itself (`return p`) with no edge
        // to follow: the value stays off the frame.
        if let HirLValue::Param(_) = target {
            self.mark_if_heap(rhs);
        }
        // A write to a slot that outlives the iteration performing it
        // publishes the value to the NEXT iteration, so the allocation
        // must survive its own iteration — see
        // [`Self::outlives_iteration`] for why stack promotion cannot.
        if self.outlives_iteration(target) {
            self.pinning_off_the_stack(|collector| {
                collector.mark_if_heap(rhs);
                collector.keep_declaration_with_stores(target, rhs);
            });
        }
        let Some(target_local) = target.as_local() else {
            return;
        };
        // An object with a destructor stored into a reassigned slot is released
        // object by object — each superseded one at its overwrite, the last at
        // scope exit — and that is the heap path's release. A frame slot is
        // torn down once, over whatever it holds last, so both the declaration
        // and the stored value stay off the stack.
        if self.is_torn_down(rhs) {
            self.pinning_off_the_stack(|collector| {
                collector.mark_if_heap(rhs);
                collector.keep_declaration_with_stores(target, rhs);
            });
        }
        for source in reassign_sources(rhs) {
            self.reassigns.push((target_local, source));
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

    /// `true` when `value` is an object whose class runs a destructor when it dies.
    fn is_torn_down(&self, value: &HirExpr) -> bool {
        value
            .ty
            .peel_class_id()
            .is_some_and(|class| self.torn_down.contains(&class))
    }

    /// Keep the allocation a slot was declared with off the stack when an
    /// allocation is stored into the slot from a loop it outlives, or when an
    /// object with a destructor is.
    ///
    /// Such a store stays off the stack ([`Self::outlives_iteration`],
    /// [`Self::is_torn_down`]), and a reassigned local's release is planned
    /// from its declaration's tier.
    ///
    /// A declaration value left alone on the stack beside heap-tier stores is
    /// then neither reclaimed at the overwrite nor destroyed at scope exit; one
    /// tier for every value the slot holds lets the later stages release them
    /// alike. The cost is a stack promotion the declaration could have had.
    ///
    /// The store need not be a fresh `new`: `prev = cur` hands the slot the
    /// allocation `cur` was declared with, which the caller has just escaped,
    /// so the declaration must follow it.
    fn keep_declaration_with_stores(&mut self, target: &HirLValue, rhs: &HirExpr) {
        let HirLValue::Local(slot) = target else {
            return;
        };
        let stores_allocation = reassign_sources(rhs)
            .iter()
            .any(|source| self.source_holds_allocation(source));
        if stores_allocation {
            self.escaped
                .extend(self.local_origins.origins_of_local(*slot));
        }
    }

    /// `true` when a reassignment source hands the slot an allocation: a fresh
    /// one, or an alias of a local declared with one. An alias of a value no
    /// allocation leads to (a parameter, a call result) carries nothing to
    /// keep a tier with.
    fn source_holds_allocation(&self, source: &ReassignSource) -> bool {
        match source {
            ReassignSource::Origin(_) => true,
            ReassignSource::Alias(local) => !self.local_origins.origins_of_local(*local).is_empty(),
        }
    }

    /// `true` when `target` names a slot that stays live across loop
    /// iterations while the write itself happens *inside* that loop: a
    /// parameter (frame-scoped by definition), or a local declared
    /// outside the innermost enclosing loop.
    ///
    /// Such a write hands the value to a later iteration, so each `new`
    /// the loop runs must land at a distinct address. Stack promotion
    /// cannot honour that: it gives the whole loop ONE reused
    /// entry-block alloca, which the next iteration re-initialises
    /// (`store zeroinitializer` + constructor) before the reader loads
    /// through the outer slot — the reader then observes the writer's
    /// re-initialised object instead of the one it was handed. Keeping
    /// the allocation heap/arena-resident restores one address per
    /// `new`.
    ///
    /// A slot declared *at* the current loop's own depth is re-created
    /// every iteration and never read by the next one, so it stays
    /// promotable — the common `let cur = new T(); use(cur);` body must
    /// not be dragged onto the heap by this rule.
    ///
    /// A slot with no recorded declaration is treated as outer (conservative:
    /// at worst a heap allocation that could have been a stack one).
    fn outlives_iteration(&self, target: &HirLValue) -> bool {
        if self.loop_depth == 0 {
            return false;
        }
        match target {
            HirLValue::Param(_) => true,
            HirLValue::Local(id) => self
                .decl_loop_depth
                .get(id)
                .is_none_or(|depth| *depth < self.loop_depth),
            // A store through a field, an element or a pointer is not a slot
            // write: the walk escapes its value outright, so no iteration
            // question arises. Enumerated so a new lvalue naming a frame slot
            // cannot land here by default and skip the escape a loop write
            // needs.
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        }
    }

    /// Pin `local`'s declaring loop depth. The first record wins: a
    /// slot is declared once, and the C-style `for` init is pinned at
    /// the enclosing depth before the descent revisits it inside the
    /// loop (see [`HirVisit::visit_stmt`]).
    fn record_decl_scope(&mut self, local: LocalId) {
        self.decl_loop_depth.entry(local).or_insert(self.loop_depth);
    }
}

/// Classify the RHS of `target = rhs` for reassignment escape tracking: each
/// directly-materialised `HeapAlloc` (peeling `Cast` / `AddrOf`), each alias of
/// another local, and each value reaching a known `let`-origin. Empty for a RHS
/// that carries no heap value to track.
///
/// A conditional RHS contributes the sources of every arm — `q = c ? new A() :
/// new B()` records both edges, because `q` holds whichever ran and an escaping
/// `q` escapes them both. Recording none would drop the edge the walk no longer
/// gets from marking every arm unconditionally.
///
/// A value-position block yields its tail, so `q = { …; p }` is peeled to the
/// same edge `q = p` would record. Peeling it can only add an escape edge,
/// which keeps an allocation heap-resident that might have been promotable —
/// the direction that costs a tier; not peeling it drops the edge entirely
/// and promotes an allocation whose pointer left through `q`.
///
/// A field / element read peels to its receiver for the same reason and by the
/// same rule as [`EscapeCollector::mark_if_heap`] and `OriginMap`
/// (`super::peel_escape_receiver`): `q = c.child; return q;` hands out a
/// pointer the container owns, so the edge recorded is the container's. The
/// three classifiers must answer alike here — the reassignment form is the one
/// `local_origins` cannot see, and a peel missing only on this path leaves the
/// container stack-promoted while its child's address escapes.
///
/// A strong handle read through a pure projection carries its own count
/// (`HirExpr::is_counted_projection`), so it records no edge to its container.
fn reassign_sources(rhs: &HirExpr) -> Vec<ReassignSource> {
    let mut sources = Vec::new();
    if !rhs.is_counted_projection() {
        collect_reassign_sources(rhs, &mut sources);
    }
    sources
}

/// The walk under [`reassign_sources`]: receivers are peeled to their
/// container without being asked about their own count; each conditional arm
/// is asked about its own.
fn collect_reassign_sources(rhs: &HirExpr, sources: &mut Vec<ReassignSource>) {
    if let Some(recv) = super::peel_escape_receiver(rhs) {
        return collect_reassign_sources(recv, sources);
    }
    match &rhs.kind {
        HirExprKind::HeapAlloc(_) | HirExprKind::Closure(_) => {
            sources.push(ReassignSource::Origin(rhs.id));
        }
        HirExprKind::Cast(c) => collect_reassign_sources(&c.expr, sources),
        HirExprKind::AddrOf(inner) => collect_reassign_sources(inner, sources),
        HirExprKind::Block(b) => {
            if let Some(tail) = b.result.as_deref() {
                collect_reassign_sources(tail, sources);
            }
        }
        HirExprKind::Local(id) => sources.push(ReassignSource::Alias(*id)),
        HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_) => {
            if let Some(cf) = rhs.as_control_flow() {
                cf.for_each_branch(|arm| {
                    if !arm.is_counted_projection() {
                        collect_reassign_sources(arm, sources);
                    }
                });
            }
        }
        _ => {}
    }
}
