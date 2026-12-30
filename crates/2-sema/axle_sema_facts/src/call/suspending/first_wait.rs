//! Where a body first waits, and because of what: the answer a reader wants when
//! told that a function waits.
//!
//! The walk follows evaluation order, so an argument that waits comes before the
//! call it is handed to. A `spawn`'s own call runs on the task's frame and is no
//! wait of this one; its arguments are.
//!
//! Entry: one function and the suspension fact. Exit: its first wait, or `None`
//! when its own body shows none (a native, a body that does not wait).

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::verdict::{SuspensionKind, UnawaitableCall};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr_on_frame, walk_hir_stmt, HirVisit};

use crate::call::from_hir::TraitPolicy;

use super::{SiteWait, SuspendingFrames};

/// The first wait of a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstWait {
    /// What the author wrote there: the callee's name for a call, else the whole
    /// expression or statement.
    pub site: Span,
    pub cause: WaitCause,
}

/// What a site waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitCause {
    /// An `await`.
    Await,
    /// The entry of a `synchronized` block.
    Monitor,
    /// A call to this function, which waits.
    Calls(FunctionId),
    /// A call through a trait, one of whose declarers waits.
    CallsThroughATrait {
        trait_id: TypeId,
        method_index: TraitMethodIndex,
    },
    /// The construction of a value whose constructor waits.
    Constructs,
    /// The release of a value whose destructor waits.
    Releases,
}

impl SuspendingFrames {
    /// The first wait of `f`'s own body.
    pub fn first_wait(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        f: &HirFunction,
    ) -> Option<FirstWait> {
        let mut search = Search {
            frames: self,
            program,
            traits,
            first: None,
        };
        search.visit_block(&f.body);
        search.first
    }
}

struct Search<'a> {
    frames: &'a SuspendingFrames,
    program: &'a HirProgram,
    traits: TraitPolicy<'a>,
    first: Option<FirstWait>,
}

impl Search<'_> {
    /// Keep a wait at `site` unless an earlier one is already kept.
    fn note(&mut self, site: Span, cause: Option<WaitCause>) {
        self.first = self
            .first
            .or_else(|| cause.map(|cause| FirstWait { site, cause }));
    }

    fn statement_cause(&self, stmt: &HirStmt) -> Option<WaitCause> {
        match stmt.suspension_point() {
            SuspensionKind::LeavesFrame => Some(WaitCause::Monitor),
            SuspensionKind::OwnsItsOwnFrame | SuspensionKind::DoesNotSuspend => {
                match self.frames.waits.statement_wait(self.program, stmt) {
                    SiteWait::Nothing => None,
                    SiteWait::Machine(_)
                    | SiteWait::Twin(_)
                    | SiteWait::NeedsAStack(_)
                    | SiteWait::Unawaitable(_) => Some(WaitCause::Releases),
                }
            }
        }
    }

    fn expression_cause(&self, expr: &HirExpr) -> Option<WaitCause> {
        if expr.suspension_point() == SuspensionKind::LeavesFrame {
            return Some(WaitCause::Await);
        }
        let wait = self.frames.expression_wait(self.program, self.traits, expr);
        match (wait, &expr.kind) {
            (SiteWait::Nothing, _) => None,
            (SiteWait::Unawaitable(UnawaitableCall::Constructor), _) => Some(WaitCause::Constructs),
            (SiteWait::Unawaitable(UnawaitableCall::Teardown), _) => Some(WaitCause::Releases),
            (_, HirExprKind::Call(call)) => self.call_cause(call),
            _ => None,
        }
    }

    fn call_cause(&self, call: &HirCallExpr) -> Option<WaitCause> {
        match &call.target {
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => Some(WaitCause::CallsThroughATrait {
                trait_id: *trait_id,
                method_index: *method_index,
            }),
            HirCallTarget::Constructor(_) => Some(WaitCause::Constructs),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => self
                .program
                .resolve_call_fid(&call.target)
                .map(|callee| self.callee_cause(callee)),
        }
    }

    /// A shared dispatcher stands for the trait method the author called.
    fn callee_cause(&self, callee: FunctionId) -> WaitCause {
        match self.program.slot_dispatched_by(callee) {
            Some(slot) => WaitCause::CallsThroughATrait {
                trait_id: slot.slot_trait,
                method_index: slot.method_index,
            },
            None => WaitCause::Calls(callee),
        }
    }
}

impl HirVisit for Search<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if self.first.is_none() {
            walk_hir_block(self, block);
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.first.is_some() {
            return;
        }
        self.note(stmt.span, self.statement_cause(stmt));
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.first.is_some() {
            return;
        }
        walk_hir_expr_on_frame(self, expr);
        let site = match &expr.kind {
            HirExprKind::Call(call) => call.callee_span,
            _ => expr.span,
        };
        self.note(site, self.expression_cause(expr));
    }
}

#[cfg(test)]
mod tests {
    use crate::call::suspending::derive;
    use crate::call::trait_rows::TraitRows;
    use crate::test_support::analyze_code;

    use super::*;

    const PROGRAM: &str = "fn nap() : i32 { sleep(1); return 1; }\n\
        fn add(a : i32, b : i32) : i32 { return a + b; }\n\
        fn waits_in_an_argument() : i32 { return add(1, nap()); }\n\
        fn awaits() : i32 { let f : Future<i32> = spawn nap(); return await f; }\n\
        fn launches() : i32 { let f : Future<i32> = spawn nap(); return 0; }\n\
        class Door { pub(file) n : i32; Door() { self.n = 1; } }\n\
        fn enters(d : Door) : i32 { synchronized (d) { return d.n; } }\n\
        trait Rests { fn rest(self) : i32; }\n\
        class Cat : Rests { pub(file) n : i32; Cat() { self.n = 1; } pub fn rest(self) : i32 { sleep(1); return self.n; } }\n\
        fn through_a_trait(r : Rests) : i32 { return r.rest(); }\n\
        fn pure() : i32 { return add(1, 2); }\n\
        class Slow { pub(file) n : i32; Slow() { sleep(1); self.n = 1; } }\n\
        fn builds() : i32 { let s = new Slow(); return s.n; }\n\
        class Last { pub(file) n : i32; Last() { self.n = 1; } drop() { sleep(1); } }\n\
        fn releases() : i32 { let l = share new Last(); return l.n; }\n\
        fn main() : i32 { return 0; }\n";

    /// The first wait of `name`, and the program it was read on.
    fn first_wait_of(name: &str) -> (HirProgram, Option<FirstWait>) {
        let program = analyze_code(PROGRAM).expect("the guard program must compile");
        let rows = TraitRows::of(&program);
        let traits = TraitPolicy::Expand(&rows);
        let frames = derive(&program, traits).expect("the test graph is well formed");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the guard program declares it");
        let first = frames.first_wait(&program, traits, f);
        (program, first)
    }

    fn callee_named(name: &str) -> String {
        match first_wait_of(name) {
            (
                program,
                Some(FirstWait {
                    cause: WaitCause::Calls(fid),
                    ..
                }),
            ) => program.function(fid).name.clone(),
            (_, other) => panic!("not a call: {other:?}"),
        }
    }

    /// The call that receives the waited value does not wait itself.
    #[test]
    fn test_first_wait_in_an_argument_names_the_inner_call() {
        assert_eq!(callee_named("waits_in_an_argument"), "nap");
    }

    /// The parking native is named, not the form a task awaits in its place.
    #[test]
    fn test_first_wait_on_a_native_names_what_the_author_called() {
        assert_eq!(callee_named("nap"), "sleep");
    }

    #[test]
    fn test_first_wait_an_await_a_monitor_and_a_trait_are_told_apart() {
        let cause = |name| first_wait_of(name).1.map(|wait| wait.cause);
        assert_eq!(cause("awaits"), Some(WaitCause::Await));
        assert_eq!(cause("enters"), Some(WaitCause::Monitor));
        assert_eq!(cause("builds"), Some(WaitCause::Constructs));
        assert_eq!(cause("releases"), Some(WaitCause::Releases));
        assert!(matches!(
            cause("through_a_trait"),
            Some(WaitCause::CallsThroughATrait { .. })
        ));
    }

    #[test]
    fn test_first_wait_a_launch_and_a_pure_body_have_none() {
        assert_eq!(first_wait_of("launches").1, None);
        assert_eq!(first_wait_of("pure").1, None);
    }
}
