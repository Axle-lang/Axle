//! `EscapeCollector` — read-only `HirVisit` walk that records every
//! `HeapAlloc` `HirNodeId` whose owning value can outlive its
//! declaring scope. The set is consumed by
//! [`super::promoter::StackPromoter`] to decide which allocations
//! stay heap-resident vs. get rewritten to `StackAlloc`.

use super::{OriginMap, OriginVariants};
use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind, HirType,
};
use std::collections::{HashMap, HashSet};

/// Run a read-only escape walk on `block` and return the set of
/// `HirNodeId`s of `HeapAlloc` nodes that escape.
pub(super) fn collect_escaped_block(
    block: &HirBlock,
    facts: &OwnershipFacts,
) -> HashSet<HirNodeId> {
    let local_origins = OriginMap::build(block, OriginVariants::HeapOnly);
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        escaped_locals: HashSet::new(),
        reassigns: Vec::new(),
        loop_depth: 0,
        decl_loop_depth: HashMap::new(),
        facts,
        local_origins: &local_origins,
    };
    collector.visit_block(block);
    collector.seal();
    collector.escaped
}

/// What a reassignment `target = rhs` may store into `target`. Recorded
/// during the walk and reconciled in [`EscapeCollector::seal`] once the
/// set of escaping local slots is known.
enum ReassignSource {
    /// The RHS resolves to this `HeapAlloc` origin node.
    Origin(HirNodeId),
    /// The RHS is an alias of another local (`q = p`) — escape flows
    /// transitively from `target` to this source local.
    Alias(u32),
}

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    /// Local slots observed in an escaping read position. A heap value
    /// later reassigned into one of these escapes too — see [`Self::seal`].
    escaped_locals: HashSet<u32>,
    /// `(target_local, source)` for every reassignment to a local.
    reassigns: Vec<(u32, ReassignSource)>,
    /// Number of loop statements enclosing the node being visited. `0`
    /// means the walk is in straight-line frame scope, where every slot
    /// is written at most once per frame and no slot can be reused
    /// across iterations.
    loop_depth: u32,
    /// Local slot → the `loop_depth` its declaration sits at. A slot
    /// written at a *deeper* depth than it was declared at is written
    /// from inside a loop it outlives — see [`Self::outlives_iteration`].
    decl_loop_depth: HashMap<u32, u32>,
    facts: &'a OwnershipFacts,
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
                if let Some(origin) = self.local_origins.lookup_local(id.0) {
                    self.escaped.insert(origin);
                }
                self.escaped_locals.insert(id.0);
            }
            HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
            _ => {}
        }
    }

    /// Record a reassignment `target = rhs` to a local slot. The RHS's
    /// heap origin (or its alias source local) is remembered so `seal`
    /// can let escape flow from an escaping `target` back to the alloc it
    /// holds — the path `local_origins` cannot see because it only maps
    /// `VariableDecl` inits, never later `Assign`s.
    fn record_local_reassign(&mut self, target: &HirLValue, rhs: &HirExpr) {
        // A write to a slot that outlives the iteration performing it
        // publishes the value to the NEXT iteration, so the allocation
        // must survive its own iteration — see
        // [`Self::outlives_iteration`] for why stack promotion cannot.
        if self.outlives_iteration(target) {
            self.mark_if_heap(rhs);
        }
        let Some(target_local) = target.as_local() else {
            return;
        };
        if let Some(src) = reassign_source(rhs) {
            self.reassigns.push((target_local.0, src));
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
                .get(&id.0)
                .is_none_or(|depth| *depth < self.loop_depth),
            _ => false,
        }
    }

    /// Pin `local`'s declaring loop depth. The first record wins: a
    /// slot is declared once, and the C-style `for` init is pinned at
    /// the enclosing depth before the descent revisits it inside the
    /// loop (see [`HirVisit::visit_stmt`]).
    fn record_decl_scope(&mut self, local: u32) {
        self.decl_loop_depth.entry(local).or_insert(self.loop_depth);
    }

    /// Reconcile reassignments against the escaping-slot set, to a
    /// fixpoint: if a target slot escapes, every alloc reassigned into it
    /// escapes, and escape propagates transitively through alias chains
    /// (`q = p; r = q; return r`). The maps are tiny (one entry per
    /// reassignment), so the worst case is `O(reassigns²)`.
    fn seal(&mut self) {
        // Move the reassignment list out so the fixpoint can mutate
        // `escaped` / `escaped_locals` without aliasing the borrow.
        let reassigns = std::mem::take(&mut self.reassigns);
        loop {
            let mut changed = false;
            for (target, src) in &reassigns {
                if !self.escaped_locals.contains(target) {
                    continue;
                }
                match src {
                    ReassignSource::Origin(node) => {
                        changed |= self.escaped.insert(*node);
                    }
                    ReassignSource::Alias(src_local) => {
                        if self.escaped_locals.insert(*src_local) {
                            changed = true;
                        }
                        // The alias source's own `let`-origin escapes too.
                        if let Some(origin) = self.local_origins.lookup_local(*src_local) {
                            changed |= self.escaped.insert(origin);
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
}

/// Classify the RHS of `target = rhs` for reassignment escape tracking:
/// a directly-materialised `HeapAlloc` (peeling `Cast`), an alias of
/// another local, or a value reaching a known `let`-origin. Returns
/// `None` for any RHS that carries no heap value to track.
fn reassign_source(rhs: &HirExpr) -> Option<ReassignSource> {
    match &rhs.kind {
        HirExprKind::HeapAlloc(_) => Some(ReassignSource::Origin(rhs.id)),
        HirExprKind::Closure(_) => Some(ReassignSource::Origin(rhs.id)),
        HirExprKind::Cast(c) => reassign_source(&c.expr),
        HirExprKind::AddrOf(inner) => reassign_source(inner),
        HirExprKind::Local(id) => Some(ReassignSource::Alias(id.0)),
        _ => None,
    }
}

impl<'a> HirVisit for EscapeCollector<'a> {
    fn visit_block(&mut self, block: &HirBlock) {
        // The block's tail expression acts like a return value — an
        // escape point for whatever `HeapAlloc` materialises there.
        if let Some(result) = &block.result {
            self.mark_if_heap(result);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) => self.mark_if_heap(e),
            HirStmtKind::Throw(t) => self.mark_if_heap(&t.value),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.mark_if_heap(a);
                }
            }
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    // Ownership transferred to the try-with-resources machinery.
                    self.mark_if_heap(&r.init);
                }
            }
            // The slot is born here: pin the loop depth it lives at, so a
            // later write can tell an iteration-local slot from one the
            // loop merely reuses (`outlives_iteration`).
            HirStmtKind::VariableDecl(v) => self.record_decl_scope(v.local.0),
            // A `for (let i = …; …; …)` init declares its binding in the
            // loop's OWN scope — one slot for the whole loop. The descent
            // below reaches that init only after `loop_depth` was bumped,
            // which would misread the binding as iteration-local, so pin
            // it at the enclosing depth first (`record_decl_scope` keeps
            // the first record).
            HirStmtKind::ForLoop(f) => {
                if let Some(init) = &f.init {
                    if let HirStmtKind::VariableDecl(v) = &init.kind {
                        self.record_decl_scope(v.local.0);
                    }
                }
            }
            // No stack-escape decision at this statement: none of these move a
            // heap value into a position that outlives the frame (control flow
            // descends via `walk_hir_stmt` below; cleanup/drop statements act on
            // values already classified). Enumerated (not `_`) so a NEW
            // `HirStmtKind` that could escape a heap value breaks this match and
            // forces a conscious safe/unsafe decision — the compile-time guard
            // against recurrence of the use-after-return blind spot.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(None)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error => {}
        }
        // Every slot the descent below meets is one loop deeper, and every
        // slot written there against a shallower declaration is reused
        // across iterations.
        let opens_loop = matches!(
            stmt.kind,
            HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
        );
        if opens_loop {
            self.loop_depth += 1;
        }
        walk_hir_stmt(self, stmt);
        if opens_loop {
            self.loop_depth = self.loop_depth.saturating_sub(1);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Each branch of a conditional-by-value form (`match` arms, `if` /
        // ternary branches, `??` operands) becomes the expression's value, so a
        // `HeapAlloc` materialised there escapes wherever the conditional does.
        // Routed through the single `for_each_conditional_branch` classifier so
        // a new such variant cannot silently reintroduce the unsound
        // stack-promotion blind spot (an alloc returned via a `match` arm).
        if let Some(cf) = expr.as_control_flow() {
            cf.for_each_branch(|b| self.mark_if_heap(b));
        }
        match &expr.kind {
            HirExprKind::Call(c) => {
                // Only mark args the callee keeps (an `own` param) —
                // Borrowed / Mutable params can't outlive the call, so a
                // `HeapAlloc` passed there is free to live on the caller's
                // stack. An unknown target (Constructor / Builtin / Vector
                // / Lambda / Import — no `HirParameter` list) conservatively
                // keeps every arg. An `async` callee keeps every arg too:
                // the argument is moved into a heap coroutine frame that
                // outlives the call site, so its borrow/mut convention does
                // not bound its lifetime here. (Lambda bodies are not walked
                // here; arena promotion is already disabled inside them, so
                // the worst case is a heap alloc that could have been
                // arena — never a use-after-free.)
                for (i, arg) in c.args.iter().enumerate() {
                    // A retained (`own` / async-framed) argument, OR one moved
                    // into an owned container slot (`container_move ==
                    // Consumes`, stamped for a `string` / owned-class element
                    // move-in), lives on past this frame — inside the callee's
                    // frame or the container. A stack-promoted `new T()` there
                    // would alias one frame slot across every store (the whole
                    // container ends up pointing at a single reused stack
                    // object), so it must stay heap-resident.
                    if self.facts.retains_arg_async(&c.target, i)
                        || self.facts.moves_into_container(&c.target, i)
                    {
                        self.mark_if_heap(arg);
                    }
                    // A closure passed into any call may be stored by the
                    // callee past this frame — a relation this pass cannot
                    // see. Conservatively escape every function-value
                    // argument so its heap environment is never wrongly
                    // stack-promoted (at worst a leak, never a dangle).
                    if matches!(arg.ty, HirType::Function(_)) {
                        self.mark_if_heap(arg);
                    }
                }
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                for arg in &a.args {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::ArenaAlloc(a) => {
                for arg in &a.args {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.mark_if_heap(&f.value);
                }
            }
            // A payload moved into an enum is owned by the enum value and
            // freed by its `DropEnumPayload`. A stack-promoted operand would
            // make that free corrupt the frame, so it must stay heap-resident.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
                for x in xs {
                    self.mark_if_heap(x);
                }
            }
            // A heap array literal stores each element into a heap buffer that
            // outlives the current frame — the elements escape into it exactly
            // as an `ArrayInit`'s do.
            HirExprKind::HeapArrayInit { elements, .. } => {
                for x in elements {
                    self.mark_if_heap(x);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                self.mark_if_heap(value);
            }
            // Writes through any non-local storage (Field, Index, Deref)
            // can outlive the current frame: the heap value gets attached
            // to a structure / array / pointer the caller may keep. Only
            // direct writes to `Local` / `Param` slots stay scoped, since
            // those are tracked separately via `local_origins`.
            HirExprKind::Assign(a)
                if !matches!(
                    a.target,
                    HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error
                ) =>
            {
                self.mark_if_heap(&a.value);
            }
            HirExprKind::Compound(c)
                if !matches!(
                    c.target,
                    HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error
                ) =>
            {
                self.mark_if_heap(&c.value);
            }
            // A *reassignment* to a local (`q = p` / `q = new T()`) is the
            // one escape path `local_origins` cannot see: that map records
            // a binding's heap origin only at its `VariableDecl`, never at
            // a later `Assign`. So a heap value laundered through a
            // reassignable local and *then* escaped (`let p = new T();
            // q = p; return q;`) would have its backing alloc wrongly
            // stack-promoted, and the escaped pointer would dangle. The
            // reassignment is recorded here (target slot + the heap origin
            // it may now hold) and reconciled after the walk in
            // [`EscapeCollector::seal`]: if any read marked the target slot
            // as escaping, every alloc reassigned into it escapes too.
            HirExprKind::Assign(a) => self.record_local_reassign(&a.target, &a.value),
            HirExprKind::Compound(c) => self.record_local_reassign(&c.target, &c.value),
            HirExprKind::ShareOwned(inner) => {
                // `Shared::wrap(own x)` memcpy's the operand into a
                // fresh refcounted slot and then `free`s its original
                // buffer (see `axle_codegen::…::alloc::transitions`).
                // A stack-promoted source would make that `free` corrupt
                // the frame, so the operand must stay heap-resident.
                self.mark_if_heap(inner);
            }
            HirExprKind::Spawn(inner) => {
                // The spawned expression and — when the target is a
                // direct call — each of its arguments escape: the
                // thunk captures them past the current frame.
                self.mark_if_heap(inner);
                if let HirExprKind::Call(call) = &inner.kind {
                    for arg in &call.args {
                        self.mark_if_heap(arg);
                    }
                }
            }
            // No stack-escape decision at this node: leaves / reads carry no
            // allocation; operators and casts flow operands through
            // `walk_hir_expr` below; the conditional-value forms already had
            // every branch `mark_if_heap`'d by the `as_control_flow` classifier
            // above; refcount / shared-weak transitions and concurrency reads
            // operate on already-heap (refcounted / handle) values that are
            // never stack-promoted. Enumerated (not `_`) so a NEW `HirExprKind`
            // that could smuggle a heap pointer into an escaping position breaks
            // this match and forces a conscious safe/unsafe decision — the
            // compile-time guard against recurrence of the use-after-return
            // blind spot (mirror of `escape/arena/escape.rs`).
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            // The `Closure` node was already escape-classified by
            // `mark_if_heap` at every escape position above (and via
            // `local_origins` for a `let`-bound one); its captures are
            // scalars copied into the env, so descending carries no further
            // heap-escape decision. `EnvCapture` only appears in a hoisted
            // body, never a creating frame.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}
