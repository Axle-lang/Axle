//! `LocalId` → originating-alloc map shared by the stack and arena
//! escape passes.
//!
//! A `let` binding's init expression can reach an alloc through a
//! chain of `Cast`, `Local` (re-bind), `Field` / `SafeField`, `Index`,
//! or `Deref` projections. Walking that chain back to its alloc node
//! at every query site would duplicate the recursion across both
//! passes ; the [`OriginMap`] does it once and answers in O(depth).
//!
//! The two passes ask different questions :
//!
//! - **Stack promotion** runs before any allocation kind has been
//!   rewritten, so only `HeapAlloc` shapes count as origins. Inits
//!   that already produce a `StackAlloc` (impossible at this stage)
//!   or `ArenaAlloc` would not appear and the variant filter is
//!   harmless.
//! - **Arena promotion** runs after the stack pass, so any of the
//!   four alloc kinds is a valid origin.
//!
//! Both peelings share the same projection set ; the only difference
//! is the alloc-variant filter, captured by [`OriginVariants`].
//!
//! The map is keyed by `LocalId.0` for direct array-like access and
//! cheap re-querying when the caller already has a `Local` read in
//! hand.

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use std::collections::{HashMap, HashSet};

/// Which `HirExprKind::*Alloc` variants count as origin nodes for
/// the consuming pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::hir_passes) enum OriginVariants {
    /// Stack promotion pass — only `HeapAlloc` is a recognisable
    /// origin; at this stage no other allocation variant has been
    /// introduced into the HIR.
    HeapOnly,
    /// Arena promotion pass — every allocation variant counts as an
    /// origin (some `HeapAlloc`s have already been rewritten by the
    /// stack pass).
    AllFour,
}

/// Per-block `LocalId.0` → alloc-`HirNodeId` map.
///
/// Build once with [`OriginMap::build`] ; query as many times as
/// needed through [`OriginMap::resolve`].
pub(in crate::hir_passes) struct OriginMap {
    origins: HashMap<u32, HirNodeId>,
    /// `LocalId.0`s that are the target of a later `Assign` / `Compound` /
    /// `IncDec` reassignment anywhere in the block. A `VariableDecl` records
    /// a binding's origin, but a subsequent `p = <other>` makes the binding
    /// point somewhere the `let`-init origin can no longer vouch for. This
    /// map is flow-insensitive, so a reassigned local's origin is *untrusted*
    /// rather than repointed: a caller wanting the "provably still the fresh
    /// origin" fact reads [`Self::local_is_reassigned`] and treats a hit as
    /// disqualifying. Kept separate from `origins` on purpose — the escape
    /// passes need `resolve` / `lookup_local` to keep returning the origin at
    /// *every* use of a local, even one later reassigned after a move
    /// (`consume(p); p = new U();`): the first use must still escape the
    /// original alloc, so removing its origin would drop it onto the stack
    /// and let the callee dangle. Only the fresh-return proof wants the
    /// stricter reading.
    reassigned: HashSet<u32>,
    variants: OriginVariants,
}

impl OriginMap {
    /// Walk `block` and record the origin of every `VariableDecl`
    /// whose init resolves to a recognised alloc node.
    pub(in crate::hir_passes) fn build(block: &HirBlock, variants: OriginVariants) -> Self {
        let mut m = OriginMap {
            origins: HashMap::new(),
            reassigned: HashSet::new(),
            variants,
        };
        m.visit_block(block);
        m
    }

    /// Direct accessor for callers that already hold a `Local(id)`.
    /// Returns the alloc `HirNodeId` the binding ultimately points
    /// at, or `None` when the binding was initialised from a value
    /// expression that does not lead back to an alloc.
    pub(in crate::hir_passes) fn lookup_local(&self, local_id: u32) -> Option<HirNodeId> {
        self.origins.get(&local_id).copied()
    }

    /// `true` when `local_id` was recorded as pointing at a known
    /// alloc origin.
    pub(in crate::hir_passes) fn contains_local(&self, local_id: u32) -> bool {
        self.origins.contains_key(&local_id)
    }

    /// `true` when `local_id` is the target of any `Assign` / `Compound` /
    /// `IncDec` in the block, so its `let`-init origin no longer proves the
    /// binding still holds that fresh allocation. A caller that needs the
    /// "provably still the fresh origin" fact — the fresh-owned-return proof —
    /// treats a hit as disqualifying (conservative: a leak, never a
    /// double-free). The escape passes deliberately ignore this and keep
    /// reading the origin at every use (see the field doc on `reassigned`).
    pub(in crate::hir_passes) fn local_is_reassigned(&self, local_id: u32) -> bool {
        self.reassigned.contains(&local_id)
    }

    /// Iterator over every `(local_id, origin)` pair the map carries.
    /// The arena frame-escape fixpoint uses this to propagate
    /// container escape through local-receiver writes.
    pub(in crate::hir_passes) fn iter_locals(&self) -> impl Iterator<Item = (u32, HirNodeId)> + '_ {
        self.origins.iter().map(|(id, origin)| (*id, *origin))
    }

    /// Resolve `expr` to the alloc `HirNodeId` that ultimately
    /// materialised the value, peeling `Cast` / `Local` /
    /// `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` chains.
    /// Returns `None` when the chain bottoms out on a value
    /// expression with no recognisable alloc origin.
    pub(in crate::hir_passes) fn resolve(&self, expr: &HirExpr) -> Option<HirNodeId> {
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => Some(expr.id),
            // A `let f = <closure>` binds a closure whose heap env escape is
            // tracked exactly like a `HeapAlloc` origin, so a later
            // `return f` reaches the closure node through the binding.
            HirExprKind::Closure(_) => Some(expr.id),
            HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
                if matches!(self.variants, OriginVariants::AllFour) =>
            {
                Some(expr.id)
            }
            HirExprKind::Cast(c) => self.resolve(&c.expr),
            HirExprKind::Local(id) => self.origins.get(&id.0).copied(),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => self.resolve(&f.receiver),
            HirExprKind::Index(i) => self.resolve(&i.receiver),
            HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => self.resolve(inner),
            // A value-position block yields its tail `result`; peel to it so a
            // `let x = { …; new T() }` binding maps to the tail alloc's
            // origin. Without this, the arena frame-escape refinement (which
            // stops conservatively marking every nested block tail) would lose
            // track of a block-produced alloc that later escapes through `x`.
            HirExprKind::Block(b) => b.result.as_deref().and_then(|r| self.resolve(r)),
            _ => None,
        }
    }
}

impl HirVisit for OriginMap {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            if let Some(init) = &v.init {
                if let Some(origin) = self.resolve(init) {
                    self.origins.insert(v.local.0, origin);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A reassignment to a bare local slot (`p = …`, `p += …`, `p++`)
        // makes its `let`-init origin untrustworthy — record the slot so
        // `local_is_reassigned` can disqualify it from the fresh-return
        // proof. Only a `Local` target repoints the binding itself; a
        // `Field` / `Index` / `Deref` write mutates through the binding and
        // leaves what the local points at unchanged, so it does not count.
        let target = match &expr.kind {
            HirExprKind::Assign(a) => Some(&a.target),
            HirExprKind::Compound(c) => Some(&c.target),
            HirExprKind::IncDec(d) => Some(&d.target),
            _ => None,
        };
        if let Some(HirLValue::Local(id)) = target {
            self.reassigned.insert(id.0);
        }
        walk_hir_expr(self, expr);
    }
}
