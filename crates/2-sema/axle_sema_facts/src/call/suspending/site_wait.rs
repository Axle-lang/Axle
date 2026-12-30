//! What one site of a plain body does with a wait, read the way a state
//! machine would cut it: nothing, an `await` of the callee's machine, an
//! `await` of a parking native's twin, or a wait no `await` can stand in for.
//!
//! The one classification `stack_needs` and the machine clone share: the first
//! decides that a body can be cut, the second cuts it. A site the two read
//! differently would be a machine with a native frame under its resume.
//!
//! Entry: a site of a body, and the suspension fact. Exit: its answer; the
//! program is unchanged.

use axle_common::abi::suspend_form;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{HirFunctionKind, UnawaitableCall};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::HirStmt;

use crate::call::edge::CallEdge;
use crate::call::from_hir::TraitPolicy;
use crate::call::released::ReleasedBodies;
use crate::call::resolve::{resolve_alloc, resolve_target};

use super::waits::FrameWaits;
use super::SuspendingFrames;

/// What a site does with a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteWait {
    /// Nothing the site reaches waits on this frame.
    Nothing,
    /// The site calls this function by name, and its frame waits: a machine
    /// awaits the callee's own machine in its place.
    Machine(FunctionId),
    /// The site calls a parking native: a machine awaits this twin, with the
    /// same arguments.
    Twin(FunctionId),
    /// The site calls this body, which keeps a stack of its own; its caller
    /// keeps one too.
    NeedsAStack(FunctionId),
    /// The site reaches a wait through a call no `await` can stand in for.
    Unawaitable(UnawaitableCall),
}

impl SuspendingFrames {
    /// What the expression `expr` does with a wait, on the frame it runs on.
    pub fn expression_wait(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        expr: &HirExpr,
    ) -> SiteWait {
        match self.waits.expression_wait(program, traits, expr) {
            SiteWait::Machine(callee) if self.needs_stack.contains_key(&callee) => {
                SiteWait::NeedsAStack(callee)
            }
            wait @ (SiteWait::Nothing
            | SiteWait::Machine(_)
            | SiteWait::Twin(_)
            | SiteWait::NeedsAStack(_)
            | SiteWait::Unawaitable(_)) => wait,
        }
    }
}

impl FrameWaits {
    /// What `expr` does with a wait, before any callee is known to keep a stack:
    /// one that does reads as a [`SiteWait::Machine`].
    ///
    /// An allocation runs a constructor and a `Shared<T>` release may run a
    /// destructor, so a wait behind either has no `await` to become.
    pub(super) fn expression_wait(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        expr: &HirExpr,
    ) -> SiteWait {
        if let HirExprKind::Call(call) = &expr.kind {
            return match self.call_suspends(program, traits, call) {
                true => self.waiting_call(program, call),
                false => SiteWait::Nothing,
            };
        }
        let constructor = resolve_alloc(program, &self.ctors, expr).and_then(|edge| edge.callee());
        let destructor = self.released(program).of_expr(&expr.kind);
        match (constructor, destructor) {
            (Some(fid), _) if self.suspends(fid) => {
                SiteWait::Unawaitable(UnawaitableCall::Constructor)
            }
            (_, Some(fid)) if self.suspends(fid) => {
                SiteWait::Unawaitable(UnawaitableCall::Teardown)
            }
            (Some(_) | None, Some(_) | None) => SiteWait::Nothing,
        }
    }

    /// What the teardown statement `stmt` does with a wait: a destructor that
    /// waits has no `await` to become.
    pub(super) fn statement_wait(&self, program: &HirProgram, stmt: &HirStmt) -> SiteWait {
        let released = self.released(program).of_stmt(&stmt.kind);
        match released.into_iter().any(|fid| self.suspends(fid)) {
            true => SiteWait::Unawaitable(UnawaitableCall::Teardown),
            false => SiteWait::Nothing,
        }
    }

    fn released<'a>(&'a self, program: &'a HirProgram) -> ReleasedBodies<'a> {
        ReleasedBodies {
            program,
            destructors: &self.dtors,
        }
    }

    /// Whether `call` runs a body that waits on the caller's frame. Resolved as
    /// the graph resolves its edges, so the two cannot drift.
    fn call_suspends(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        call: &HirCallExpr,
    ) -> bool {
        let edge = resolve_target(program, &self.ctors, &call.target);
        match (edge, traits) {
            (CallEdge::Body(fid) | CallEdge::Ctor(fid), _) => self.suspends(fid),
            (
                CallEdge::TraitSlot {
                    trait_id,
                    method_index,
                },
                TraitPolicy::Expand(rows),
            ) => rows
                .bodies(trait_id, method_index)
                .is_some_and(|bodies| bodies.into_iter().any(|fid| self.suspends(fid))),
            (
                CallEdge::TraitSlot { .. }
                | CallEdge::UnresolvedBody
                | CallEdge::UnresolvedCtor { .. }
                | CallEdge::Opaque { .. }
                | CallEdge::Intrinsic,
                _,
            ) => false,
        }
    }

    /// What `call`, which reaches a wait, becomes in a machine.
    fn waiting_call(&self, program: &HirProgram, call: &HirCallExpr) -> SiteWait {
        let callee = program
            .resolve_call_fid(&call.target)
            .and_then(|fid| program.try_function(fid));
        match callee {
            Some(f) if f.is_native => match twin_of(program, f) {
                Some(twin) => SiteWait::Twin(twin),
                None => SiteWait::NeedsAStack(f.id),
            },
            Some(f) => match cut_refusal(program, f) {
                Some(refusal) => SiteWait::Unawaitable(refusal),
                None => SiteWait::Machine(f.id),
            },
            None => SiteWait::Unawaitable(match &call.target {
                HirCallTarget::Constructor(_) => UnawaitableCall::Constructor,
                HirCallTarget::TraitMethod { .. } => UnawaitableCall::TraitSlot,
                HirCallTarget::Function(_)
                | HirCallTarget::Method { .. }
                | HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Import(_) => UnawaitableCall::UnresolvedBody,
            }),
        }
    }
}

/// Why no machine cut out of `f` could be awaited where `f` is called; `None`
/// when one could.
///
/// A constructor and a destructor run without a call to await. A value type's
/// method and a `mut` parameter held by value take the address of a value the calling
/// frame holds, which a machine's segment does not keep. A result no handle slot
/// carries has no way back to the caller: written `spawn f()`, it is refused
/// (E0729), but a plain call in a launched function is not the author's `await`,
/// so its frame keeps a stack.
pub fn cut_refusal(program: &HirProgram, f: &HirFunction) -> Option<UnawaitableCall> {
    let is_a_value_method = match f.kind {
        HirFunctionKind::Constructor { .. } => return Some(UnawaitableCall::Constructor),
        HirFunctionKind::Destructor { .. } => return Some(UnawaitableCall::Teardown),
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => false,
        HirFunctionKind::Method { class, .. } => {
            !matches!(program.type_def(class), HirTypeDef::Class { .. })
        }
    };
    let writes_a_callers_value = f
        .params
        .iter()
        .any(|p| program.writes_callers_value(p.ownership, &p.ty));
    if is_a_value_method || writes_a_callers_value {
        return Some(UnawaitableCall::BorrowsCallersValue);
    }
    match f.return_type.is_handle_portable() {
        true => None,
        false => Some(UnawaitableCall::ResultCrossesNoHandle),
    }
}

/// The twin a machine awaits in place of the parking native `f`, when the
/// suspend-form table names one and this program carries it.
pub fn twin_of(program: &HirProgram, f: &HirFunction) -> Option<FunctionId> {
    program.native_named(suspend_form::twin_of(&f.name)?)
}
