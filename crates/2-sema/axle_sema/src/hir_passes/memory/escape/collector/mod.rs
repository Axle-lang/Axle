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
use axle_hir_facts::place::alias;

use super::seal::{seal, ReassignSource, SealPlan};
use super::{OriginMap, OriginVariants};

mod walk;

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::HirVisit;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, LocalId, TypeId};

/// Run a read-only escape walk on `block` and return the set of
/// `HirNodeId`s of `HeapAlloc` nodes that escape.
///
/// `torn_down` names the classes whose objects run a destructor when they die.
pub(super) fn collect_escaped_block(
    block: &HirBlock,
    facts: &OwnershipFacts,
    torn_down: &HashSet<TypeId>,
) -> HashSet<HirNodeId> {
    let local_origins = OriginMap::build(block, OriginVariants::HeapOnly);
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        escaped_locals: HashSet::new(),
        reassigns: Vec::new(),
        loop_depth: 0,
        decl_loop_depth: HashMap::new(),
        facts,
        torn_down,
        local_origins: &local_origins,
    };
    collector.visit_block(block);
    seal(SealPlan {
        escaped_locals: collector.escaped_locals,
        escaped_allocs: collector.escaped,
        reassigns: &collector.reassigns,
        origins: &local_origins,
    })
}

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    /// Local slots observed in an escaping read position. A heap value
    /// later reassigned into one of these escapes too — reconciled by
    /// [`super::seal::seal`].
    escaped_locals: HashSet<LocalId>,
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
        let expr = alias::peel_transparent(expr);
        // A field / element read whose value escapes carries its container's
        // ownership — peel to the receiver and escape it too (see
        // `super::peel_escape_receiver`).
        if let Some(recv) = super::peel_escape_receiver(expr) {
            return self.mark_if_heap(recv);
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
            HirExprKind::Cast(c) => self.mark_if_heap(&c.expr),
            HirExprKind::Local(id) => {
                // The binding's `let`-init origin (if any) escapes — and
                // the slot itself is recorded so a value *reassigned* into
                // it later (which `local_origins` does not track) is
                // reconciled in `seal`.
                if let Some(origin) = self.local_origins.lookup_local(*id) {
                    self.escaped.insert(origin);
                }
                self.escaped_locals.insert(*id);
            }
            HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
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
        // A write to a slot that outlives the iteration performing it
        // publishes the value to the NEXT iteration, so the allocation
        // must survive its own iteration — see
        // [`Self::outlives_iteration`] for why stack promotion cannot.
        if self.outlives_iteration(target) {
            self.mark_if_heap(rhs);
            self.keep_declaration_with_stores(target, rhs);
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
            self.mark_if_heap(rhs);
            self.keep_declaration_with_stores(target, rhs);
        }
        if let Some(src) = reassign_source(rhs) {
            self.reassigns.push((target_local, src));
        }
    }

    /// `true` when `value` is an object whose class runs a destructor when it dies.
    fn is_torn_down(&self, value: &HirExpr) -> bool {
        value
            .ty
            .peel_class_id()
            .is_some_and(|class| self.torn_down.contains(&class))
    }

    /// Keep the allocation a slot was declared with off the stack when a fresh
    /// allocation is stored into the slot from a loop it outlives.
    ///
    /// Such a store stays off the stack ([`Self::outlives_iteration`]), and a
    /// reassigned local's release is planned from its declaration's tier. A
    /// declaration value left alone on the stack beside heap-tier stores is
    /// then neither reclaimed at the overwrite nor destroyed at scope exit; one
    /// tier for every value the slot holds lets the later stages release them
    /// alike. The cost is a stack promotion the declaration could have had.
    fn keep_declaration_with_stores(&mut self, target: &HirLValue, rhs: &HirExpr) {
        let (HirLValue::Local(slot), Some(ReassignSource::Origin(_))) =
            (target, reassign_source(rhs))
        else {
            return;
        };
        if let Some(declaration) = self.local_origins.lookup_local(*slot) {
            self.escaped.insert(declaration);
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
    /// not be dragged onto the heap by this rule. A slot with no
    /// recorded declaration is treated as outer (conservative: at worst
    /// a heap allocation that could have been a stack one).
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

/// Classify the RHS of `target = rhs` for reassignment escape tracking:
/// a directly-materialised `HeapAlloc` (peeling `Cast` / `AddrOf`), an alias
/// of another local, or a value reaching a known `let`-origin. Returns `None`
/// for any RHS that carries no heap value to track.
///
/// A value-position block yields its tail, so `q = { …; p }` is peeled to the
/// same edge `q = p` would record. Peeling it can only add an escape edge,
/// which keeps an allocation heap-resident that might have been promotable —
/// the direction that costs a tier; not peeling it drops the edge entirely
/// and promotes an allocation whose pointer left through `q`.
///
/// A field / element read peels to its receiver for the same reason and by
/// the same rule as `mark_if_heap` and `OriginMap::resolve`
/// (`super::peel_escape_receiver`): `q = c.child; return q;` hands out a
/// pointer the container owns, so the edge recorded is the container's. The
/// three classifiers must answer alike here — the reassignment form is the
/// one `local_origins` cannot see, and a peel missing only on this path
/// leaves the container stack-promoted while its child's address escapes.
fn reassign_source(rhs: &HirExpr) -> Option<ReassignSource> {
    if let Some(recv) = super::peel_escape_receiver(rhs) {
        return reassign_source(recv);
    }
    match &rhs.kind {
        HirExprKind::HeapAlloc(_) => Some(ReassignSource::Origin(rhs.id)),
        HirExprKind::Closure(_) => Some(ReassignSource::Origin(rhs.id)),
        HirExprKind::Cast(c) => reassign_source(&c.expr),
        HirExprKind::AddrOf(inner) => reassign_source(inner),
        HirExprKind::Block(b) => b.result.as_deref().and_then(reassign_source),
        HirExprKind::Local(id) => Some(ReassignSource::Alias(*id)),
        _ => None,
    }
}
