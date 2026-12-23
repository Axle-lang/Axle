//! Whether a function's own native frame reaches a suspension — the fact
//! `async_check` turns into E0767.
//!
//! A plain function whose body awaits is a **stackful-task body**: it drives the event
//! loop from the frame it was called on. Called from an `async fn`, the two would share
//! one stack with no suspend point between them — and transitively so, through every
//! call on that frame. The fact is a least fixpoint over the caller edges: [`derive`]
//! builds the graph, the `seed` walk names the bodies that park in their own right, and
//! the kernel's [`propagate`](axle_sema_kernel::dataflow::propagate) walks it.
//!
//! A destructor or a handle's native release that a compiler-inserted teardown runs
//! (`StackDtor`, `DropOwnedObject`, `CloseStdlibHandle`, a `RefcountDec`) is a call
//! on the frame that holds the cleanup, and an edge of this graph like any other.
//! The fact is only complete on a program whose teardown statements are inserted,
//! which is why the E0767 check runs after `drop_insertion`.
//!
//! # Which way "conservative" runs
//!
//! The fact gates a **rejection**, and the two ways to be wrong are two sets.
//! [`FrameSuspension`] is an ordinary caller's reading: a callee by value or an import
//! answers `DoesNotSuspend`, since refusing every function-value call rejects good
//! programs (a stdlib function is named, and carries its `@wait(parks)`). [`FrameReach`],
//! read for an `async fn` body, refuses there instead: whether such a body leaves the
//! frame cannot be decided.
//!
//! Entry: a lowered `HirProgram`, read-only. Exit: the answer, and the program unchanged.

mod call_wait;
mod derive;
mod form;
mod seed;
pub mod shape;
#[cfg(test)]
mod suspend_form_tests;

pub use call_wait::{owns_a_machine, twin_of, CallWait};
pub use derive::{derive, derive_with_known_parks};

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::{FrameForm, StackReason};

use axle_hir::expr::{HirCallExpr, HirExpr};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmt;

use crate::call::edge::CallEdge;
use crate::call::from_hir::{shares_caller_frame, EdgeSemantics, TraitPolicy};
use crate::call::resolve::{
    resolve_alloc, resolve_cleanup_expr, resolve_cleanup_stmt, resolve_target, CtorIndex, DtorIndex,
};
use crate::call::trait_rows::TraitRows;

/// Whether a function's own frame reaches a suspension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSuspension {
    /// The function, or something it calls on its own frame, awaits.
    Suspends,
    /// Nothing on this function's own frame awaits.
    DoesNotSuspend,
}

/// What reaching one call site from an `async fn` body's own frame lands on.
///
/// The question E0767 asks of a site. More than two answers: a frame holding a
/// call the compiler cannot name is as dangerous to share as one that awaits,
/// because undecidable is not a proof that it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameReach {
    /// Nothing on the reached frame leaves it, and every call under it names a
    /// body this program can read.
    Clean,
    /// An `await` on the reached frame, or on one under it.
    Suspends,
    /// The site's target is one this program cannot follow — a function value,
    /// or an imported body. Any body at all can sit behind it.
    UnnameableTarget,
    /// A body this program names, whose own frame holds a call it cannot
    /// follow. The `FunctionId` is that body, so the diagnostic can name it.
    UnnameableFrame(FunctionId),
}

/// The program's suspending frames, and the frames it cannot vouch for.
#[derive(Debug)]
pub struct SuspendingFrames {
    suspends: HashSet<FunctionId>,
    unnameable: HashSet<FunctionId>,
    /// The suspending plain frames that cannot be a machine, each with the
    /// first reason found.
    needs_stack: HashMap<FunctionId, StackReason>,
    /// The class → constructor index the graph resolved through, so the
    /// per-site readers resolve a constructor by the very same one.
    ctors: CtorIndex,
    /// The class → destructor index, for the per-site reading of a teardown.
    dtors: DtorIndex,
}

impl SuspendingFrames {
    /// Whether `fid`'s own frame reaches a suspension.
    ///
    /// Total: an id this program does not hold — a native declaring no wait —
    /// is [`FrameSuspension::DoesNotSuspend`].
    pub fn frame_suspension(&self, fid: FunctionId) -> FrameSuspension {
        if self.suspends.contains(&fid) {
            FrameSuspension::Suspends
        } else {
            FrameSuspension::DoesNotSuspend
        }
    }

    /// What `fid`'s own frame needs in order to wait, read on its natural body.
    ///
    /// A frame that reaches a call it cannot name needs a stack even when
    /// nothing on it is known to suspend: the body behind the call may wait.
    /// Total: an id this program does not hold runs to completion, as
    /// [`frame_suspension`](Self::frame_suspension) answers for it. An `async
    /// fn` is a machine by construction and outside the fact: the answer for
    /// one describes its body as a caller's frame, so a reader asks
    /// `is_async` first.
    pub fn frame_form(&self, fid: FunctionId) -> FrameForm {
        match (self.needs_stack.get(&fid), self.frame_suspension(fid)) {
            (Some(&reason), _) => FrameForm::NeedsStack(reason),
            (None, FrameSuspension::Suspends) => FrameForm::Machine,
            (None, FrameSuspension::DoesNotSuspend) => FrameForm::RunsToCompletion,
        }
    }

    /// Whether `fid`'s own frame holds — or reaches, on the same frame — a call
    /// this program cannot name.
    ///
    /// Not folded into [`frame_suspension`](Self::frame_suspension): an
    /// ordinary caller keeps calling through a function value. Filtered by
    /// [`shares_caller_frame`], so an `async fn` callee answers `false`.
    pub fn frame_reaches_unnameable(&self, program: &HirProgram, fid: FunctionId) -> bool {
        shares_caller_frame(program, EdgeSemantics::CallerFrameOnly, fid)
            && self.unnameable.contains(&fid)
    }

    /// Whether a call to `fid` may let another task run before it returns: its
    /// own frame reaches a suspension, or a call this program cannot name.
    /// The question a fact proven before the call asks of it, since another
    /// task may store while this one is parked.
    pub fn lets_another_task_run(&self, program: &HirProgram, fid: FunctionId) -> bool {
        self.frame_suspension(fid) == FrameSuspension::Suspends
            || self.frame_reaches_unnameable(program, fid)
    }

    /// What reaching `call` from an `async fn` body's own frame lands on.
    ///
    /// The per-site reading of both sets, matching the graph's. A target this
    /// program cannot follow is [`FrameReach::UnnameableTarget`]: a gate that
    /// cannot compute refuses.
    pub fn frame_reach(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        call: &HirCallExpr,
    ) -> FrameReach {
        match self.site_bodies(program, traits, call) {
            SiteBodies::Unnameable => FrameReach::UnnameableTarget,
            SiteBodies::NoBody => FrameReach::Clean,
            SiteBodies::Bodies(bodies) => self.verdict(program, &bodies),
        }
    }

    /// What an allocation site reaches on the caller's frame.
    ///
    /// `new T(args)` runs its constructor from an **allocation, not a call**,
    /// which a reader of [`HirCallExpr`] alone misses.
    pub fn allocation_frame_reach(&self, program: &HirProgram, expr: &HirExpr) -> FrameReach {
        // No ctor registered: a stdlib handle's `_new` shim sits under its
        // mangled symbol, and an ordinary class without one has nothing to run.
        resolve_alloc(program, &self.ctors, expr)
            .and_then(CallEdge::callee)
            .map_or(FrameReach::Clean, |fid| self.verdict(program, &[fid]))
    }

    /// What a compiler-inserted teardown statement reaches on the frame that
    /// executes it.
    ///
    /// `new T(args)` has its constructor visible at the allocation; the
    /// destructor, by contrast, runs at a scope exit no source token marks, and
    /// only the class names it. A statement that runs no body is
    /// [`FrameReach::Clean`].
    pub fn statement_cleanup_reach(&self, program: &HirProgram, stmt: &HirStmt) -> FrameReach {
        resolve_cleanup_stmt(&self.dtors, &stmt.kind)
            .map_or(FrameReach::Clean, |fid| self.verdict(program, &[fid]))
    }

    /// What a compiler-inserted `Shared<T>` release reaches on the frame that
    /// executes it: the class destructor, were this the last reference.
    pub fn expression_cleanup_reach(&self, program: &HirProgram, expr: &HirExpr) -> FrameReach {
        resolve_cleanup_expr(&self.dtors, &expr.kind)
            .map_or(FrameReach::Clean, |fid| self.verdict(program, &[fid]))
    }

    /// The worst answer any of `bodies` gives, on the caller's frame.
    ///
    /// `Suspends` wins over `UnnameableFrame`: its diagnostic says what is
    /// wrong rather than what cannot be decided.
    fn verdict(&self, program: &HirProgram, bodies: &[FunctionId]) -> FrameReach {
        if bodies
            .iter()
            .any(|&fid| self.reached_frame_suspension(program, fid) == FrameSuspension::Suspends)
        {
            return FrameReach::Suspends;
        }
        match bodies
            .iter()
            .copied()
            .find(|&fid| self.frame_reaches_unnameable(program, fid))
        {
            Some(fid) => FrameReach::UnnameableFrame(fid),
            None => FrameReach::Clean,
        }
    }

    /// The verdict for one named callee, read **the way the graph reads it**.
    ///
    /// Differs from [`frame_suspension`](Self::frame_suspension) exactly on an
    /// `async fn` callee, whose suspension belongs to the call site's `await`;
    /// filtered through [`shares_caller_frame`], as [`derive`](super::derive)
    /// builds the graph.
    fn reached_frame_suspension(&self, program: &HirProgram, fid: FunctionId) -> FrameSuspension {
        if shares_caller_frame(program, EdgeSemantics::CallerFrameOnly, fid) {
            self.frame_suspension(fid)
        } else {
            FrameSuspension::DoesNotSuspend
        }
    }

    /// The bodies one call site can enter, classified by
    /// [`resolve_target`] — the one resolution the graph build files its
    /// edges through, so the per-site reading cannot drift from the graph's.
    ///
    /// `traits` is the caller's, not the derivation's: a slot expands only
    /// when the caller holds the dispatch rows, and a caller that holds none
    /// gets no body.
    fn site_bodies(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        call: &HirCallExpr,
    ) -> SiteBodies {
        let edge = resolve_target(program, &self.ctors, &call.target);
        if let Some(fid) = edge.callee() {
            return SiteBodies::Bodies(vec![fid]);
        }
        if edge.is_unnameable_frame() {
            return SiteBodies::Unnameable;
        }
        match (edge, traits) {
            (
                CallEdge::TraitSlot {
                    trait_id,
                    method_index,
                },
                TraitPolicy::Expand(rows),
            ) => slot_bodies(rows, trait_id, method_index),
            // A builtin is lowered inline, a named target the index misses or
            // a class with no constructor registered runs no body this reader
            // follows, and a slot the caller holds no rows for reaches none.
            (
                CallEdge::Body(_)
                | CallEdge::Ctor(_)
                | CallEdge::UnresolvedBody
                | CallEdge::UnresolvedCtor { .. }
                | CallEdge::TraitSlot { .. }
                | CallEdge::Opaque { .. }
                | CallEdge::Intrinsic,
                _,
            ) => SiteBodies::NoBody,
        }
    }
}

/// Every body slot `method_index` of `trait_id` can enter, one per declarer
/// row — the closed set codegen's `switch` dispatches over.
fn slot_bodies(rows: &TraitRows, trait_id: TypeId, method_index: u32) -> SiteBodies {
    rows.rows_of(trait_id).map_or(SiteBodies::NoBody, |bodies| {
        SiteBodies::Bodies(
            bodies
                .iter()
                .filter_map(|row| row.get(method_index as usize).copied())
                .collect(),
        )
    })
}

/// What one call site names.
enum SiteBodies {
    /// The bodies the site can enter on the caller's own frame.
    Bodies(Vec<FunctionId>),
    /// The target is a function value, or an imported body: a body this
    /// program cannot name, so whether it leaves the frame cannot be decided.
    Unnameable,
    /// The site names no body this reader follows — a builtin, lowered inline;
    /// a class with no constructor registered; a vtable slot the caller's rows
    /// do not fill, since a slot's reach is the closed set its rows name.
    NoBody,
}
