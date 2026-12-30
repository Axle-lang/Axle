//! `FrameWalker` — the state of one frame-escape walk and the rules that file
//! a value as escaping, as held by a container, or as reassigned.
//!
//! The descent that decides *where* each rule applies is [`super::visit`]; the
//! store classification is [`super::assign`].

use std::collections::{HashMap, HashSet};
use std::iter;

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{AggregateFlow, HirExpr, HirExprKind};

use axle_sema_facts::ownership::retention::{ConstructorArgument, OwnershipFacts};

use super::route::EscapeRoute;
use crate::hir_passes::memory::escape::seal::ReassignSource;
use crate::hir_passes::memory::escape::OriginMap;

pub(super) struct FrameWalker<'a> {
    /// Allocs that directly appear in a frame-escape position, with the first
    /// position the walk found each in.
    pub(super) direct: HashMap<HirNodeId, EscapeRoute>,
    /// `parent_alloc → [child_alloc]` — child stored inside parent's
    /// constructor args / struct field / array element. If parent
    /// frame-escapes, so does child (fixpoint propagation).
    pub(super) held_by_alloc: HashMap<HirNodeId, Vec<HirNodeId>>,
    /// `local → [child_alloc]` — child stored into local's field / indexed
    /// slot. If the local's origin alloc frame-escapes, so does child.
    pub(super) held_by_local: HashMap<LocalId, Vec<HirNodeId>>,
    /// Local slots read in a frame-escape position. A value *reassigned* into
    /// one of these (`q = p` / `q = new T()`, which `local_origins` cannot see —
    /// it maps only `VariableDecl` inits) escapes too. Reconciled by the shared
    /// [`seal`](crate::hir_passes::memory::escape::seal::seal).
    pub(super) escaped_local_slots: HashSet<LocalId>,
    /// `(target_local, source)` for every reassignment to a local slot — the
    /// allocations its RHS materialises and any alias source local.
    pub(super) reassigns: Vec<(LocalId, ReassignSource)>,
    pub(super) local_origins: &'a OriginMap<'a>,
    pub(super) facts: &'a OwnershipFacts,
    /// Bindings of the inlined containers whose owned children live in the arena
    /// with them. An owned object stored through one is held by the container
    /// like any other child, not forced onto the heap for a destructor that
    /// never runs.
    pub(super) child_hosts: &'a HashSet<LocalId>,
    /// Stack of currently visited alloc nodes — top is the parent container for
    /// any struct/array/tuple init child.
    pub(super) alloc_stack: Vec<HirNodeId>,
    /// `true` until the outermost (function-body) block's tail has been
    /// processed. Only that tail is a genuine implicit return that must
    /// frame-escape its value; a *nested* block's tail is either a
    /// value-position `Block` expression (whose escape is decided by the
    /// context it flows into — the enclosing `mark_frame` / origin peel that
    /// descends through `Block`) or a discarded statement-block tail.
    ///
    /// So `visit_block` marks the tail for the function body only, letting a
    /// nested block's alloc be arena-promoted when the binding it feeds does
    /// not itself escape.
    pub(super) is_fn_body_tail: bool,
}

impl<'a> FrameWalker<'a> {
    /// A walker over a body whose `let`-init origins are `local_origins`.
    pub(super) fn new(
        local_origins: &'a OriginMap,
        facts: &'a OwnershipFacts,
        child_hosts: &'a HashSet<LocalId>,
    ) -> Self {
        Self {
            direct: HashMap::new(),
            held_by_alloc: HashMap::new(),
            held_by_local: HashMap::new(),
            escaped_local_slots: HashSet::new(),
            reassigns: Vec::new(),
            local_origins,
            facts,
            child_hosts,
            alloc_stack: Vec::new(),
            is_fn_body_tail: true,
        }
    }

    /// Insert every alloc-id reachable from `expr` into `set`, peeling `Cast` /
    /// `AddrOf` / `Local` → origin. Shared by the direct frame-escape path and
    /// the dependency-edge builders.
    ///
    /// A strong handle read through a pure projection pays its own count
    /// (`HirExpr::is_counted_projection`), so it reaches no allocation.
    fn collect_alloc_ids(set: &mut HashSet<HirNodeId>, expr: &HirExpr, origins: &OriginMap) {
        if expr.is_counted_projection() {
            return;
        }
        Self::collect_reached_alloc_ids(set, expr, origins);
    }

    /// The walk under [`Self::collect_alloc_ids`]: a receiver is peeled to its
    /// container without being asked about its own count.
    ///
    /// A struct literal or an enum value carries the operands it stores
    /// ([`AggregateFlow::Stores`]), so whoever keeps the value keeps them: an
    /// `own` constructor parameter handed `Slot::Full(new Node(..))` leaves the
    /// payload to the destructor of the object built, which frees it with the
    /// allocator.
    fn collect_reached_alloc_ids(
        set: &mut HashSet<HirNodeId>,
        expr: &HirExpr,
        origins: &OriginMap,
    ) {
        if let Some(container) = origins.facts.container_kept_by(expr) {
            return Self::collect_reached_alloc_ids(set, container, origins);
        }
        if let AggregateFlow::Stores(operands) = expr.aggregate_flow() {
            for operand in operands {
                Self::collect_alloc_ids(set, operand, origins);
            }
            return;
        }
        match &expr.kind {
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                set.insert(expr.id);
            }
            HirExprKind::Cast(c) => Self::collect_reached_alloc_ids(set, &c.expr, origins),
            HirExprKind::AddrOf(inner) => Self::collect_reached_alloc_ids(set, inner, origins),
            HirExprKind::Local(id) => {
                set.extend(origins.origins_of_local(*id));
            }
            HirExprKind::Call(_) | HirExprKind::Await(_) => {
                for arg in origins.arguments_named_by(expr) {
                    Self::collect_reached_alloc_ids(set, arg, origins);
                }
            }
            // A block's tail escapes with the block; `visit_block` does not mark
            // a nested tail, so `is_fn_body_tail` stays sound only by this peel.
            HirExprKind::Block(b) => {
                if let Some(tail) = &b.result {
                    Self::collect_reached_alloc_ids(set, tail, origins);
                }
            }
            _ => {}
        }
    }

    /// File `expr` as read in a frame-escape position, through `route`: its
    /// allocs, and the local slot it names, escape. An allocation keeps the
    /// first route the walk found it on.
    pub(super) fn mark_frame(&mut self, expr: &HirExpr, route: EscapeRoute) {
        // The place `*&p` or a block ending in `p` names is `p`'s, as the release
        // side reads it.
        let expr = expr.peel_transparent();
        let mut reached = HashSet::new();
        Self::collect_alloc_ids(&mut reached, expr, self.local_origins);
        for node in reached {
            self.direct.entry(node).or_insert(route);
        }
        self.record_escaped_slot(expr);
    }

    /// Record the local slot of an escaping read (peeling `Cast` / `AddrOf`), so
    /// a value reassigned into it later — untracked by `local_origins` — is
    /// reconciled to frame-escape by the shared seal.
    fn record_escaped_slot(&mut self, expr: &HirExpr) {
        if expr.is_counted_projection() {
            return;
        }
        self.record_reached_slot(expr);
    }

    /// The walk under [`Self::record_escaped_slot`], peeling receivers and the
    /// operands an aggregate stores, as [`Self::collect_reached_alloc_ids`]
    /// does: a slot named inside a kept literal is kept with it.
    fn record_reached_slot(&mut self, expr: &HirExpr) {
        if let Some(container) = self.facts.container_kept_by(expr) {
            return self.record_reached_slot(container);
        }
        if let AggregateFlow::Stores(operands) = expr.aggregate_flow() {
            for operand in operands {
                self.record_escaped_slot(operand);
            }
            return;
        }
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.escaped_local_slots.insert(*id);
            }
            HirExprKind::Cast(c) => self.record_reached_slot(&c.expr),
            HirExprKind::AddrOf(inner) => self.record_reached_slot(inner),
            HirExprKind::Call(_) | HirExprKind::Await(_) => {
                for arg in self.local_origins.arguments_named_by(expr) {
                    self.record_reached_slot(arg);
                }
            }
            // Parity with `collect_alloc_ids`: a slot read through a
            // value-position block's tail is recorded.
            HirExprKind::Block(b) => {
                if let Some(tail) = &b.result {
                    self.record_reached_slot(tail);
                }
            }
            _ => {}
        }
    }

    /// Record a reassignment `target = rhs` to a local slot for the frame-escape
    /// reconciliation: the heap allocs the RHS materialises and any alias source
    /// local (`q = p`).
    pub(super) fn record_local_reassign(&mut self, target: LocalId, rhs: &HirExpr) {
        let mut allocs = HashSet::new();
        Self::collect_alloc_ids(&mut allocs, rhs, self.local_origins);
        for a in allocs {
            self.reassigns.push((target, ReassignSource::Origin(a)));
        }
        let named = self
            .local_origins
            .arguments_named_by(rhs.peel_transparent());
        let sources = iter::once(rhs).chain(named);
        for src in sources.filter_map(HirExpr::peel_to_local) {
            self.reassigns.push((target, ReassignSource::Alias(src)));
        }
    }

    /// Place a value that becomes an element / field / payload of an aggregate:
    /// if an alloc container is being built, tie the child to it (it lives as
    /// long as the container); otherwise the aggregate sits in a value position
    /// that may flow out, so the child frame-escapes.
    pub(super) fn place_child(&mut self, child: &HirExpr) {
        match self.alloc_stack.last().copied() {
            Some(parent) => self.add_alloc_dep(parent, child),
            None => self.mark_frame(child, EscapeRoute::InAnAggregateValue),
        }
    }

    /// Route one argument of a `new Class(..)` allocation. An `own` constructor
    /// parameter retains the argument: the new object frees it with
    /// `libc::free` (its destructor, or the constructor itself), so the
    /// argument must stay heap-resident — tying it to the container's (possibly
    /// arena) lifetime would let the arena reset reclaim a block the destructor
    /// also frees.
    ///
    /// A `borrow` / inline argument is tied to the container. A
    /// function-valued argument escapes whatever the ownership says: the object
    /// may store the closure and call it after this frame is gone.
    pub(super) fn place_ctor_arg(&mut self, container: HirNodeId, arg: ConstructorArgument<'_>) {
        if arg.retains() || matches!(arg.value.ty, HirType::Function(_)) {
            self.mark_frame(arg.value, EscapeRoute::KeptByTheObjectBuilt);
        } else {
            self.add_alloc_dep(container, arg.value);
        }
    }

    /// Tie `child`'s allocs to `parent`: they escape if `parent` does.
    fn add_alloc_dep(&mut self, parent: HirNodeId, child: &HirExpr) {
        let mut children = HashSet::new();
        Self::collect_alloc_ids(&mut children, child, self.local_origins);
        self.held_by_alloc
            .entry(parent)
            .or_default()
            .extend(children);
    }

    /// Tie `child`'s allocs to `local`'s origin: they escape if it does.
    pub(super) fn add_local_dep(&mut self, local: LocalId, child: &HirExpr) {
        let mut children = HashSet::new();
        Self::collect_alloc_ids(&mut children, child, self.local_origins);
        self.held_by_local
            .entry(local)
            .or_default()
            .extend(children);
    }
}
