//! A local rebound after its declaration: the edge from the slot back to what
//! it was handed, and the tier its declaration keeps with its stores.
//!
//! Entry: one `target = rhs` the walk meets. Exit: the reassignment edges
//! [`crate::hir_passes::memory::escape::seal`] closes over, and the values the
//! store keeps off the stack.

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::EscapeCollector;
use crate::hir_passes::memory::escape::peel_escape_receiver;
use crate::hir_passes::memory::escape::seal::ReassignSource;

impl EscapeCollector<'_> {
    /// Record a reassignment `target = rhs` to a local slot. The RHS's
    /// heap origin (or its alias source local) is remembered so
    /// [`super::seal::seal`] can let escape flow from an escaping `target`
    /// back to the alloc it holds — the path `local_origins` cannot see
    /// because it only maps `VariableDecl` inits, never later `Assign`s.
    pub(super) fn record_local_reassign(&mut self, target: &HirLValue, rhs: &HirExpr) {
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
        for source in reassign_sources(rhs, self.facts) {
            self.reassigns.push((target_local, source));
        }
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
        let stores_allocation = reassign_sources(rhs, self.facts)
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
fn reassign_sources(rhs: &HirExpr, facts: &OwnershipFacts) -> Vec<ReassignSource> {
    let mut sources = Vec::new();
    if !rhs.is_counted_projection() {
        collect_reassign_sources(rhs, facts, &mut sources);
    }
    sources
}

/// The walk under [`reassign_sources`]: receivers are peeled to their
/// container without being asked about their own count; each conditional arm
/// is asked about its own.
fn collect_reassign_sources(
    rhs: &HirExpr,
    facts: &OwnershipFacts,
    sources: &mut Vec<ReassignSource>,
) {
    if let Some(recv) = peel_escape_receiver(rhs) {
        return collect_reassign_sources(recv, facts, sources);
    }
    match &rhs.kind {
        HirExprKind::HeapAlloc(_) | HirExprKind::Closure(_) => {
            sources.push(ReassignSource::Origin(rhs.id));
        }
        HirExprKind::Cast(c) => collect_reassign_sources(&c.expr, facts, sources),
        HirExprKind::AddrOf(inner) => collect_reassign_sources(inner, facts, sources),
        HirExprKind::Block(b) => {
            if let Some(tail) = b.result.as_deref() {
                collect_reassign_sources(tail, facts, sources);
            }
        }
        HirExprKind::Local(id) => sources.push(ReassignSource::Alias(*id)),
        HirExprKind::Call(_) | HirExprKind::Await(_) => {
            if let Some(result) = rhs.produced_by_call() {
                for arg in facts.arguments_named_by_result(result.call, result.read_at) {
                    collect_reassign_sources(arg, facts, sources);
                }
            }
        }
        HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_) => {
            if let Some(cf) = rhs.as_control_flow() {
                cf.for_each_branch(|arm| {
                    if !arm.is_counted_projection() {
                        collect_reassign_sources(arm, facts, sources);
                    }
                });
            }
        }
        // Neither names an allocation nor yields one a later read could
        // reach through this slot. Enumerated, so a new kind that yields a
        // heap value is decided here.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => {}
    }
}
