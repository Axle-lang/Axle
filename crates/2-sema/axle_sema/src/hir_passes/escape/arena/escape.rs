//! Frame-escape collection — the read-only walker that decides which
//! `HirNodeId` allocations end up in `collect_frame_escape`'s set.
//!
//! Allocations in that set must stay on the heap; everything else can
//! be safely promoted to arena by the rewriter in `promote.rs`.
//!
//! # Where this walk deliberately differs from the stack walk
//!
//! It shares the escape *rules* and the reassignment fixpoint
//! ([`crate::hir_passes::escape::seal`]) with the stack stage
//! (`super::super::collector`), because a rule held by only one of them is a
//! hole in the other. Three differences remain, and each is a difference in
//! the question, not an omission:
//!
//! - **`Closure` is not an escape root here.** The stack stage treats a
//!   closure node like an allocation because it downgrades an escaping
//!   closure's heap environment to a stack one. `promote.rs` rewrites
//!   `HeapAlloc` only, so a closure environment is never arena-promoted and
//!   there is nothing here for its escape to protect.
//! - **`outlives_iteration` has no counterpart here.** It exists because
//!   stack promotion gives a whole loop ONE reused entry-block alloca, so a
//!   value published to the next iteration would be overwritten. An arena
//!   bump-allocates, so each iteration's `new` already lands at its own
//!   address and the rule would forbid nothing real.
//! - **Only the function body's tail auto-escapes** ([`FrameWalker`]'s
//!   `is_fn_body_tail`), where the stack stage marks every block tail. A
//!   nested block's value is peeled by the enclosing escape position instead,
//!   which is strictly more precise; the stack stage's blanket marking is the
//!   safe side of the same question and costs it promotions, never soundness.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirArraySegment, HirType};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow;

use super::frame_util::{alias_source_local, is_heap_owned_object};
use crate::hir_passes::escape::seal::{seal, ReassignSource, SealPlan};
use crate::hir_passes::escape::{OriginMap, OriginVariants};

pub(super) struct FrameWalker<'a> {
    /// Allocs that directly appear in a frame-escape position.
    direct: HashSet<HirNodeId>,
    /// `parent_alloc → [child_alloc]` — child stored inside parent's
    /// constructor args / struct field / array element. If parent
    /// frame-escapes, so does child (fixpoint propagation).
    held_by_alloc: HashMap<HirNodeId, Vec<HirNodeId>>,
    /// `local_id → [child_alloc]` — child stored into local's field
    /// / indexed slot. If the local's origin alloc frame-escapes,
    /// so does child.
    held_by_local: HashMap<u32, Vec<HirNodeId>>,
    /// Local slots read in a frame-escape position. A value
    /// *reassigned* into one of these (`q = p` / `q = new T()`, which
    /// `local_origins` cannot see — it maps only `VariableDecl` inits)
    /// escapes too. Reconciled by the shared
    /// [`seal`](crate::hir_passes::escape::seal::seal).
    escaped_local_slots: HashSet<u32>,
    /// `(target_local, source)` for every reassignment to a local slot —
    /// the allocations its RHS materialises and any alias source local.
    reassigns: Vec<(u32, ReassignSource)>,
    local_origins: &'a OriginMap,
    facts: &'a OwnershipFacts,
    /// Stack of currently visited alloc nodes — top is the parent
    /// container for any struct/array/tuple init child.
    alloc_stack: Vec<HirNodeId>,
    /// `true` until the outermost (function-body) block's tail has been
    /// processed. Only that tail is a genuine implicit return that must
    /// frame-escape its value; a *nested* block's tail is either a
    /// value-position `Block` expression (whose escape is decided by the
    /// context it flows into — the enclosing `mark_frame` / origin peel that
    /// now descends through `Block`) or a discarded statement-block tail. So
    /// [`Self::visit_block`] marks the tail for the function body only,
    /// letting a nested block's alloc be arena-promoted when the binding it
    /// feeds does not itself escape.
    is_fn_body_tail: bool,
}

impl<'a> FrameWalker<'a> {
    /// Insert every alloc-id reachable from `expr` into `set`,
    /// peeling `Cast` / `AddrOf` / `Local` → origin. Used by both
    /// the "direct frame escape" path and the dependency-edge
    /// builders.
    fn collect_alloc_ids(set: &mut HashSet<HirNodeId>, expr: &HirExpr, origins: &OriginMap) {
        // Field/element read: peel to the container (see `peel_escape_receiver`).
        if let Some(recv) = super::super::peel_escape_receiver(expr) {
            return Self::collect_alloc_ids(set, recv, origins);
        }
        match &expr.kind {
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                set.insert(expr.id);
            }
            HirExprKind::Cast(c) => Self::collect_alloc_ids(set, &c.expr, origins),
            HirExprKind::AddrOf(inner) => Self::collect_alloc_ids(set, inner, origins),
            HirExprKind::Local(id) => {
                if let Some(origin) = origins.lookup_local(id.0) {
                    set.insert(origin);
                }
            }
            // A value-position block flows its tail `result` outward; peel to
            // it so an alloc produced as a block's value escapes with the
            // block (`return { …; new T() }`, a match arm that is a block, …).
            // This is what keeps the `is_fn_body_tail` refinement sound: the
            // nested-block tail is no longer auto-marked in `visit_block`, so
            // every value-out path that reaches a block must peel it here.
            HirExprKind::Block(b) => {
                if let Some(tail) = &b.result {
                    Self::collect_alloc_ids(set, tail, origins);
                }
            }
            _ => {}
        }
    }

    fn mark_frame(&mut self, expr: &HirExpr) {
        Self::collect_alloc_ids(&mut self.direct, expr, self.local_origins);
        // A local read in an escaping position: record the slot so a
        // value reassigned into it (untracked by `local_origins`) is
        // reconciled to frame-escape by the shared seal.
        self.record_escaped_slot(expr);
    }

    /// Record the local slot of an escaping read (peeling `Cast` /
    /// `AddrOf`), so reassignment-laundered values into it escape too.
    fn record_escaped_slot(&mut self, expr: &HirExpr) {
        // Field/element read: peel to the container slot.
        if let Some(recv) = super::super::peel_escape_receiver(expr) {
            return self.record_escaped_slot(recv);
        }
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.escaped_local_slots.insert(id.0);
            }
            HirExprKind::Cast(c) => self.record_escaped_slot(&c.expr),
            HirExprKind::AddrOf(inner) => self.record_escaped_slot(inner),
            // Peel a value-position block to its tail so a slot read through
            // a block's value is recorded (parity with `collect_alloc_ids`).
            HirExprKind::Block(b) => {
                if let Some(tail) = &b.result {
                    self.record_escaped_slot(tail);
                }
            }
            _ => {}
        }
    }

    /// Record a reassignment `target = rhs` to a local slot for the
    /// frame-escape reconciliation. Captures both the heap allocs the
    /// RHS materialises and any alias source local (`q = p`).
    fn record_local_reassign(&mut self, target: u32, rhs: &HirExpr) {
        let mut allocs = HashSet::new();
        Self::collect_alloc_ids(&mut allocs, rhs, self.local_origins);
        for a in allocs {
            self.reassigns.push((target, ReassignSource::Origin(a)));
        }
        if let Some(src) = alias_source_local(rhs) {
            self.reassigns.push((target, ReassignSource::Alias(src)));
        }
    }

    /// Place a value that becomes an element / field / payload of an
    /// aggregate: if an alloc container is currently being built, tie the
    /// child to it (lives as long as the container); otherwise the
    /// aggregate is in a value position that may flow out, so the child
    /// frame-escapes. Shared by every aggregate-init arm.
    fn place_child(&mut self, child: &HirExpr) {
        if let Some(&parent) = self.alloc_stack.last() {
            self.add_alloc_dep(parent, child);
        } else {
            self.mark_frame(child);
        }
    }

    /// Route one argument of a `new Class(..)` allocation. An `own`
    /// constructor parameter retains the argument: the new object frees it
    /// with `libc::free` (its destructor, or the constructor itself), so
    /// the argument must stay heap-resident — tying it to the container's
    /// (possibly arena) lifetime would let the arena reset reclaim a block
    /// the destructor also frees (double free). A `borrow` / inline
    /// argument is tied to the container. Mirror of the plain-call path.
    fn place_ctor_arg(&mut self, container: HirNodeId, class: u32, i: usize, arg: &HirExpr) {
        // A function-valued argument is escaped whatever the constructor's
        // ownership says: the object may store the closure and call it after
        // this frame is gone, a relation neither escape walk can see. Same
        // rule the stack stage applies in `collector::mark_retained_ctor_args`
        // — escaping it costs an allocation tier, not escaping one that is
        // stored is a call through a reset arena.
        if self.facts.ctor_retains_arg(class, i) || matches!(arg.ty, HirType::Function(_)) {
            self.mark_frame(arg);
        } else {
            self.add_alloc_dep(container, arg);
        }
    }

    fn add_alloc_dep(&mut self, parent: HirNodeId, child: &HirExpr) {
        let mut tmp = HashSet::new();
        Self::collect_alloc_ids(&mut tmp, child, self.local_origins);
        let entry = self.held_by_alloc.entry(parent).or_default();
        for id in tmp {
            entry.push(id);
        }
    }

    fn add_local_dep(&mut self, local: u32, child: &HirExpr) {
        let mut tmp = HashSet::new();
        Self::collect_alloc_ids(&mut tmp, child, self.local_origins);
        let entry = self.held_by_local.entry(local).or_default();
        for id in tmp {
            entry.push(id);
        }
    }

    fn handle_assign(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Error => {
                // No real slot to track.
            }
            HirLValue::Local(id) => {
                // A `let`-init rebind is tracked via `local_origins`,
                // but a *reassignment* (`q = p` / `q = new T()`) is not —
                // that map records only `VariableDecl` inits. Record the
                // reassignment so the shared seal can frame-escape the
                // laundered value if the slot turns out to escape; without
                // it an arena-promoted alloc reached only through `q` would
                // be reset under a still-live caller pointer.
                self.record_local_reassign(id.0, value);
            }
            HirLValue::Param(_) | HirLValue::Deref(_) => {
                // Param storage outlives the frame; Deref might point
                // at a global / heap region the caller can read.
                self.mark_frame(value);
            }
            HirLValue::Field { receiver, .. } => {
                match &receiver.kind {
                    // Local-receiver with a known origin alloc: the write
                    // lifecycle is tied to that alloc's escape status (handled
                    // by the fixpoint) — EXCEPT a `HeapOwned<class>` object
                    // stored into a field is reclaimed by the container's
                    // synthesised destructor via `libc::free`. An arena pointer
                    // can't be individually freed, so such a value stays
                    // heap-resident: force a frame escape for it. (The owned
                    // children of a *non-escaping* inlined container are
                    // stack-promoted upstream by [`super::super::owned_stack`]
                    // and are already `StackAlloc` here, so this arm no longer
                    // needs a guard lift — an owned child that reaches it
                    // belongs to a container that escaped.)
                    HirExprKind::Local(id) if self.local_origins.contains_local(id.0) => {
                        if is_heap_owned_object(&value.ty) {
                            self.mark_frame(value);
                        } else {
                            self.add_local_dep(id.0, value);
                        }
                    }
                    // Local with no recorded origin (parameter
                    // alias, untracked re-bind, etc.) → cannot prove
                    // the receiver is frame-local. Conservative frame
                    // escape so `arr[i] = new T()` never silently
                    // promotes a still-reachable allocation.
                    HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::Deref(_) => {
                        self.mark_frame(value)
                    }
                    _ => self.mark_frame(value),
                }
            }
            // An indexed store (`arr[i] = value`) carries no owned-field
            // guard lift — an array element reclaimed by the container's
            // element teardown is not the single-assignment owned-field
            // shape the arena promotion tracks. A `HeapOwned<class>`
            // element stays heap-resident; anything else ties to the
            // (local-origin) container, else frame-escapes.
            HirLValue::Index { receiver, .. } => match &receiver.kind {
                HirExprKind::Local(id) if self.local_origins.contains_local(id.0) => {
                    if is_heap_owned_object(&value.ty) {
                        self.mark_frame(value);
                    } else {
                        self.add_local_dep(id.0, value);
                    }
                }
                _ => self.mark_frame(value),
            },
        }
    }
}

impl<'a> HirVisit for FrameWalker<'a> {
    fn visit_block(&mut self, block: &HirBlock) {
        // A block-tail expression is a frame escape only when the block IS the
        // function body (its tail is the implicit return). `visit_block` is
        // called for every nested block too, so only the *first* call — the
        // function body, reached directly from `collect_frame_escape` — marks
        // its tail; the `is_fn_body_tail` bit is consumed here. A nested
        // block's tail is not auto-marked: if it flows out as a value it is
        // peeled by the enclosing `mark_frame` / `collect_alloc_ids` `Block`
        // arm; if it is discarded (a statement block) it cannot escape. This
        // lets `let x = { …; new T() }` arena-promote the alloc when `x`
        // does not escape.
        if mem::replace(&mut self.is_fn_body_tail, false) {
            if let Some(tail) = &block.result {
                self.mark_frame(tail);
            }
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) => self.mark_frame(e),
            HirStmtKind::Throw(t) => self.mark_frame(&t.value),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.mark_frame(a);
                }
            }
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    self.mark_frame(&r.init);
                }
            }
            // No frame-escape decision at this statement (see the exhaustive
            // `visit_expr` arm below for the rationale). Enumerated (not `_`)
            // so a NEW `HirStmtKind` that could carry an arena pointer into an
            // escaping position breaks this match and forces a decision.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(None)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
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
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Each branch of a conditional-by-value form (`match` arms, `if` /
        // ternary branches, `??` operands) becomes the expression's value and
        // may flow anywhere the parent context expects; mark each as frame so
        // an arena alloc reaching one stays heap-resident. Same single
        // `for_each_conditional_branch` classifier the stack pass
        // (`escape/collector.rs`) uses, so the two never diverge.
        if let Some(cf) = expr.as_control_flow() {
            cf.for_each_branch(|b| self.mark_frame(b));
        }
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(c) => {
                // Frame-escape only the args the callee keeps (an `own`
                // param). An unknown target (Constructor / Builtin / Lambda
                // / Import — no ownership metadata) conservatively keeps
                // every arg, as does an `async` callee (its args move into a
                // heap coroutine frame outliving the call, so an arena
                // pointer reaching one dangles after the frame resets).
                // Resolution shared with the stack-escape pass, rule for
                // rule: an argument the callee *moves into a container* it
                // owns (`container_move == Consumes`) outlives this frame
                // inside that container, and a function-valued argument may
                // be stored and called after the frame is gone. Missing
                // either lets an arena pointer be read after the frame reset;
                // adding either costs at most an allocation tier.
                for (i, arg) in c.args.iter().enumerate() {
                    if self.facts.retains_arg_async(&c.target, i)
                        || self.facts.moves_into_container(&c.target, i)
                        || matches!(arg.ty, HirType::Function(_))
                    {
                        self.mark_frame(arg);
                    }
                }
                walk_hir_expr(self, expr);
                return;
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                self.alloc_stack.push(expr.id);
                for (i, arg) in a.args.iter().enumerate() {
                    self.place_ctor_arg(expr.id, a.ty.0, i, arg);
                }
                walk_hir_expr(self, expr);
                self.alloc_stack.pop();
                return;
            }
            HirExprKind::ArenaAlloc(a) => {
                self.alloc_stack.push(expr.id);
                for (i, arg) in a.args.iter().enumerate() {
                    self.place_ctor_arg(expr.id, a.ty.0, i, arg);
                }
                walk_hir_expr(self, expr);
                self.alloc_stack.pop();
                return;
            }
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.place_child(&f.value);
                }
            }
            // An enum payload is stored *by pointer* in the variant's
            // inline storage and freed by the enum's synthesised teardown
            // (`libc::free`), never by an arena reset. Parity with the stack
            // pass (`escape/collector.rs`): a returned / stored enum must
            // not carry a pointer into the reset arena. `place_child` ties
            // each payload to its container when one is being built, else
            // frame-escapes it.
            HirExprKind::EnumCtor { payload, .. } => {
                for p in payload {
                    self.place_child(p);
                }
            }
            HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
                for x in xs {
                    self.place_child(x);
                }
            }
            HirExprKind::HeapArrayInit { elements, .. } => {
                for x in elements {
                    self.place_child(x);
                }
            }
            HirExprKind::ArrayConcat { segments, .. } => {
                for seg in segments {
                    match seg {
                        HirArraySegment::One(e)
                        | HirArraySegment::Spread(e) => self.place_child(e),
                    }
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => self.place_child(value),
            HirExprKind::Assign(a) => self.handle_assign(&a.target, &a.value),
            HirExprKind::Compound(c) => self.handle_assign(&c.target, &c.value),
            HirExprKind::Spawn(inner) => {
                // The spawned expression — and, when it is a direct
                // call, every argument — crosses the thread boundary:
                // the thunk captures them past the current frame, so an
                // arena alloc that reaches a spawn arg must stay heap
                // (an arena is per-frame; another thread would read it
                // after the frame resets). Mirror of the STACK pass in
                // `escape/collector.rs`, which marks the same set.
                self.mark_frame(inner);
                if let HirExprKind::Call(call) = &inner.kind {
                    for arg in &call.args {
                        self.mark_frame(arg);
                    }
                }
            }
            HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
                // Refcount ops imply shared ownership across frames, so the
                // operand stays heap-resident. Arena promotion runs ahead of
                // refcount insertion (no such node exists yet); this arm is a
                // robustness guard should the pass order ever change.
                self.mark_frame(inner);
            }
            HirExprKind::ShareOwned(inner) => {
                // `Shared::wrap(own x)` frees the operand's buffer with
                // libc `free` (see `axle_codegen::…::alloc::transitions`).
                // An arena pointer cannot be individually freed, so the
                // operand must stay a real heap allocation.
                self.mark_frame(inner);
            }
            // No per-node frame-escape decision at this node: leaves and
            // reads carry no allocation; operators and casts flow their
            // operands through `walk_hir_expr` below; the conditional-value
            // forms (`Block`/`Ternary`/`Match`/`MatchType`/`NullCoalesce`)
            // already had every branch `mark_frame`d by the
            // `as_control_flow` classifier above; the remaining shared/weak
            // transitions and concurrency reads operate on already-heap
            // (refcounted / handle) values that are never arena-promoted.
            // Enumerated (not `_`) so a NEW `HirExprKind` that could smuggle
            // an arena pointer into an escaping position breaks this match
            // and forces a conscious safe/unsafe decision — the compile-time
            // guard against recurrence of the arena-promotion UAF class.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ArrayLen(_)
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
            | HirExprKind::AddrOf(_)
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
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            // A closure's captured scalars carry no arena pointer, and its
            // environment is stack/heap-managed (never arena); `EnvCapture`
            // only appears in a hoisted body.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Collect the set of `HirNodeId`s for allocs that escape the
/// **function**. Allocs whose only escape positions are scope-local
/// (held by a non-frame-escaping container) end up outside the set,
/// making them eligible for arena promotion.
pub(super) fn collect_frame_escape(block: &HirBlock, facts: &OwnershipFacts) -> HashSet<HirNodeId> {
    let local_origins = OriginMap::build(block, OriginVariants::AllFour);
    let mut w = FrameWalker {
        direct: HashSet::new(),
        held_by_alloc: HashMap::new(),
        held_by_local: HashMap::new(),
        escaped_local_slots: HashSet::new(),
        reassigns: Vec::new(),
        local_origins: &local_origins,
        facts,
        alloc_stack: Vec::new(),
        // The first `visit_block` call below is the function body; its tail is
        // the only genuine implicit-return escape (consumed by `visit_block`).
        is_fn_body_tail: true,
    };
    w.visit_block(block);
    let held_by_alloc = w.held_by_alloc;
    let held_by_local = w.held_by_local;
    // Reconcile reassignment-laundered values into the seed set before the
    // container-edge fixpoint propagates from them. The rule and the fixpoint
    // are the stack stage's, shared verbatim — the two stages guard the same
    // invariant and must not drift apart on it again.
    let direct = seal(SealPlan {
        escaped_locals: w.escaped_local_slots,
        escaped_allocs: w.direct,
        reassigns: &w.reassigns,
        origins: &local_origins,
    });

    // Fixpoint: frame-escape reaches through container edges. A frame node's
    // successors are the container children it holds directly (`held_by_alloc`)
    // plus — when it is the origin of a local — the children that local holds
    // (`held_by_local`). The least set reachable from the `direct` seeds is the
    // kernel worklist `propagate`; a reverse `origin → locals` index lets a node
    // resolve the second edge kind without re-scanning every local per round.
    let mut origin_to_locals: HashMap<HirNodeId, Vec<u32>> = HashMap::new();
    for (local, origin) in local_origins.iter_locals() {
        origin_to_locals.entry(origin).or_default().push(local);
    }
    dataflow::propagate(direct.iter().map(|n| n.0), |n| {
        let node = HirNodeId::from(n);
        let mut succ: Vec<u32> = Vec::new();
        if let Some(children) = held_by_alloc.get(&node) {
            succ.extend(children.iter().map(|c| c.0));
        }
        for local in origin_to_locals.get(&node).into_iter().flatten() {
            if let Some(children) = held_by_local.get(local) {
                succ.extend(children.iter().map(|c| c.0));
            }
        }
        succ
    })
    .into_iter()
    .map(HirNodeId::from)
    .collect()
}
