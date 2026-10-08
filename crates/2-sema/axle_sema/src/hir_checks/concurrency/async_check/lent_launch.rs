//! A task launched with a value its frame still owns, whose handle leaves the
//! frame (**E0769**).
//!
//! A launch that cannot take an argument over — the frame still names it, or
//! the target may hand back a value naming it (`fn child(h : Holder) : Node {
//! return h.n; }`) — leaves it [`ArgHandover::Lent`]: the frame keeps it and
//! owns it. That is sound only while the frame is still there to await the
//! handle first. A handle that leaves — returned, stored outside the frame's
//! locals, put in a struct, handed to a callee that keeps it — is awaited after
//! the frame is gone, while the task may still read what the frame owns.
//!
//! The fact read here is the launch's handover stamp, not a release statement.
//! `drop_insertion` withholds a lent argument's release while a handle that may
//! name it escapes the frame — so an abandoned handle leaks rather than frees
//! under a live task — which is precisely the shape this check exists for.
//! Keying on a release statement therefore silenced the refusal on every
//! leaving handle; reading [`ArgHandover::Lent`] reads the fact itself.
//!
//! Entry: one user function after the escape pass (its launches carry their
//! handover). Exit: one E0769 per leaving site and lent local. Read-only.
//!
//! Which way it errs: a lent local whose handle leaves is refused even when the
//! frame may not own it — the handles are traced flow-insensitively — so the
//! failure is a rejected program, never a dangling read. A handle reached
//! through a field is not refused.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    naming, ArgHandover, HirCallExpr, HirExpr, HirExprKind, HirFunction, HirSpawn, HirStmt,
    HirStmtKind, LocalId, SpawnRuntime,
};

use axle_hir_facts::ownership::reclaim::can_carry_storage;
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;
use axle_hir_facts::place::root::{root_binding_of_expr, RootBinding};

use crate::error::SemanticError;
use crate::hir_checks::exceptions::handle_origins::{carries_handle, HandleOrigins, LaunchOrigins};

/// Refuse every handle of `f` that leaves the frame while its task borrows a
/// local the frame keeps.
pub(super) fn run(ownership: &OwnershipFacts, errors: &mut Vec<SemanticError>, f: &HirFunction) {
    let launches = LentLaunches;
    let origins = HandleOrigins::traced(&launches, f);
    let mut leaving = LeavingHandles {
        launches: &launches,
        origins: &origins,
        ownership,
        f,
        errors,
    };
    leaving.visit_block(&f.body);
    // The tail is the function's value, so it leaves like a `return`.
    if carries_handle(&f.return_type) {
        if let Some(tail) = &f.body.result {
            leaving.leaving(tail);
        }
    }
}

/// What a task launch stands for here: the locals it borrows, read off the
/// launch's handover stamp.
struct LentLaunches;

impl LaunchOrigins for LentLaunches {
    type Origin = LocalId;

    fn of_spawn(&self, spawn: &HirSpawn, out: &mut HashSet<LocalId>) {
        if !matches!(spawn.runtime, SpawnRuntime::Task) {
            return;
        }
        for (index, arg) in spawn.launch_args().iter().enumerate() {
            if !matches!(spawn.arg_handover(index), ArgHandover::Lent)
                || !can_carry_storage(&arg.ty)
            {
                continue;
            }
            if let Some(RootBinding::Local(id)) = root_binding_of_expr(peel_transparent(arg)) {
                out.insert(LocalId::new(id));
            }
        }
    }

    /// An `async fn` call's arguments carry no handover to read.
    fn of_future_call(&self, _call: &HirCallExpr, _out: &mut HashSet<LocalId>) {}
}

/// Finds where a traced handle leaves the frame and refuses it.
struct LeavingHandles<'a> {
    launches: &'a LentLaunches,
    origins: &'a HandleOrigins<LocalId>,
    ownership: &'a OwnershipFacts,
    f: &'a HirFunction,
    errors: &'a mut Vec<SemanticError>,
}

impl LeavingHandles<'_> {
    /// `value` leaves the frame: refuse every borrowed local its handles reach.
    fn leaving(&mut self, value: &HirExpr) {
        if !carries_handle(&value.ty) {
            return;
        }
        let mut borrowed: Vec<LocalId> = self
            .origins
            .reached(self.launches, value)
            .into_iter()
            .collect();
        borrowed.sort();
        for local in borrowed {
            let name = self.local_name(local);
            self.errors
                .push(SemanticError::task_borrows_a_value_its_frame_frees(
                    &name, value.span,
                ));
        }
    }

    fn local_name(&self, local: LocalId) -> String {
        self.f
            .locals
            .iter()
            .find(|l| l.id == local)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| naming::fallback_local_label(local.0))
    }

    /// The arguments a callee keeps past its return — an `async` callee keeps
    /// every one in its frame.
    fn kept_call_args(&mut self, call: &HirCallExpr) {
        for (index, arg) in call.args.iter().enumerate() {
            if self.ownership.retains_arg_async(&call.target, index) {
                self.leaving(arg);
            }
        }
    }

    /// The arguments a constructor keeps; a class with no constructor to read
    /// keeps them all.
    fn kept_ctor_args(&mut self, alloc: &HirExpr) {
        let class = alloc.allocation_ctor_type();
        for (index, arg) in alloc.allocation_args().unwrap_or(&[]).iter().enumerate() {
            let kept = match class {
                Some(class) => self.ownership.ctor_retains_arg(class.0, index),
                None => true,
            };
            if kept {
                self.leaving(arg);
            }
        }
    }
}

impl HirVisit for LeavingHandles<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.leaving(value);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(call) => self.kept_call_args(call),
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.kept_ctor_args(expr),
            HirExprKind::Assign(a) => {
                if a.target.local_root().is_none() {
                    self.leaving(&a.value);
                }
            }
            // A struct's fields are read back through field reads, which no
            // origin follows.
            HirExprKind::StructInit(s) => {
                for field in &s.fields {
                    self.leaving(&field.value);
                }
            }
            // Kept in the frame, consumed, or holding no handle of its own: the
            // origins follow what reaches a local through them.
            HirExprKind::Prefetch(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    // The constructor takes `n` `own`: a class-typed value parked in a field is
    // a transfer (E0513 refuses a bare borrow), and the sample corpus states
    // the same. The handover under test is `child`'s borrowed parameter.
    const HOLDER: &str = "class Node {\n\
                              pub(file) v : i32;\n\
                              constructor(v : i32) { self.v = v; }\n\
                          }\n\
                          class Holder {\n\
                              pub(file) n : Node;\n\
                              constructor(own n : Node) { self.n = n; }\n\
                          }\n\
                          fn makeHolder(v : i32) : Holder { return new Holder(new Node(v)); }\n\
                          fn child(h : Holder) : Node { return h.n; }\n";

    fn e0769_count(body: &str) -> usize {
        let (_hir, errors) = analyze_code_recovering(&format!("{HOLDER}{body}"));
        errors.iter().filter(|e| e.code == ErrorCode::E0769).count()
    }

    /// The task reads `h` through the value it hands back, the frame frees `h`
    /// at its exit, and the handle is awaited by the caller after that.
    #[test]
    fn test_lent_launch_returned_handle_emits_e0769() {
        let body = "fn start() : Future<Node> {\n\
                        let h : Holder = makeHolder(1);\n\
                        return spawn child(h);\n\
                    }\n\
                    fn main() : i32 { let n : Node = await start(); return n.v - 1; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// The handle is parked in a frame local and then returned: the frame
    /// still frees `h` at its exit, and the handle leaves through the local.
    #[test]
    fn test_lent_launch_handle_returned_through_a_local_emits_e0769() {
        let body = "fn start() : Future<Node> {\n\
                        let h : Holder = makeHolder(4);\n\
                        let f : Future<Node> = spawn child(h);\n\
                        return f;\n\
                    }\n\
                    fn main() : i32 { let n : Node = await start(); return n.v - 4; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// Through a local and into an array the caller holds: the handle leaves
    /// just the same.
    #[test]
    fn test_lent_launch_handle_stored_in_a_callers_array_emits_e0769() {
        let body = "fn park(fs : Future<Node>[]) {\n\
                        let h : Holder = makeHolder(2);\n\
                        let f : Future<Node> = spawn child(h);\n\
                        fs[0] = f;\n\
                    }\n\
                    fn main() : i32 { return 0; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// Awaited before the frame exits, the task is done with `h` when the
    /// frame frees it.
    #[test]
    fn test_lent_launch_awaited_in_its_frame_is_clean() {
        let body = "fn here() : i32 {\n\
                        let h : Holder = makeHolder(3);\n\
                        let f : Future<Node> = spawn child(h);\n\
                        let n : Node = await f;\n\
                        return n.v;\n\
                    }\n\
                    fn main() : i32 { return here() - 3; }\n";
        assert_eq!(e0769_count(body), 0);
    }
}
