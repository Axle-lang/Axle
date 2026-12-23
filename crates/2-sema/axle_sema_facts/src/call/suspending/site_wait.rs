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

use axle_common::abi::suspend_form::{self, NativeWait, SuspendForm};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{HirFunctionKind, UnawaitableCall};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::HirStmt;

use crate::call::edge::CallEdge;
use crate::call::from_hir::TraitPolicy;
use crate::call::resolve::{
    resolve_alloc, resolve_cleanup_expr, resolve_cleanup_stmt, resolve_target,
};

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
    ///
    /// An allocation runs a constructor and a `Shared<T>` release may run a
    /// destructor, so a wait behind either has no `await` to become.
    pub fn expression_wait(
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
        let destructor = resolve_cleanup_expr(&self.dtors, &expr.kind);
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
    pub fn statement_wait(&self, stmt: &HirStmt) -> SiteWait {
        match resolve_cleanup_stmt(&self.dtors, &stmt.kind) {
            Some(fid) if self.suspends(fid) => SiteWait::Unawaitable(UnawaitableCall::Teardown),
            Some(_) | None => SiteWait::Nothing,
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
            Some(f) if self.needs_stack.contains_key(&f.id) => SiteWait::NeedsAStack(f.id),
            Some(f) if can_be_cut(program, f) => SiteWait::Machine(f.id),
            Some(_) | None => SiteWait::Unawaitable(match (&call.target, callee) {
                (HirCallTarget::Constructor(_), _) => UnawaitableCall::Constructor,
                (HirCallTarget::TraitMethod { .. }, _) => UnawaitableCall::TraitSlot,
                (HirCallTarget::Function(_) | HirCallTarget::Method { .. }, Some(_)) => {
                    UnawaitableCall::BorrowsCallersValue
                }
                (
                    HirCallTarget::Function(_)
                    | HirCallTarget::Method { .. }
                    | HirCallTarget::Builtin(_)
                    | HirCallTarget::VectorBuiltin { .. }
                    | HirCallTarget::Indirect(_)
                    | HirCallTarget::Import(_),
                    _,
                ) => UnawaitableCall::UnresolvedBody,
            }),
        }
    }
}

/// Whether a machine cut out of `f` could be awaited where `f` is called.
///
/// A constructor and a destructor run without a call to await. A value type's
/// method and a `mut` struct parameter take the address of a value the calling
/// frame holds, which a machine's segment does not keep.
pub fn can_be_cut(program: &HirProgram, f: &HirFunction) -> bool {
    let is_named_by_a_call = match f.kind {
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => true,
        HirFunctionKind::Method { class, .. } => {
            matches!(program.type_def(class), HirTypeDef::Class { .. })
        }
        HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => false,
    };
    let writes_a_callers_struct = f
        .params
        .iter()
        .any(|p| program.writes_callers_struct(p.ownership, &p.ty));
    is_named_by_a_call && !writes_a_callers_struct
}

/// The twin a machine awaits in place of the parking native `f`, when the
/// suspend-form table names one and this program carries it.
pub fn twin_of(program: &HirProgram, f: &HirFunction) -> Option<FunctionId> {
    match suspend_form::native_wait(&f.name)? {
        NativeWait::Form(SuspendForm::AwaitTwin(twin)) => program.native_named(twin),
        NativeWait::Lacks(_) => None,
    }
}
