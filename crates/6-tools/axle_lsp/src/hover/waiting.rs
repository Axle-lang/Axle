//! What a hover says of a wait: whether calling a function lets other tasks run,
//! because of what, and whether the task a `spawn` starts keeps a stack.
//!
//! The source marks no function as waiting, so the editor is where an author
//! learns it. Every answer is sema's own fact
//! ([`axle_sema_facts::call::suspending`]), put into words.
//!
//! # What is never said
//!
//! A function that does not wait gets no line: over a program with errors, a wait
//! may hide behind a call that did not resolve.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::verdict::{
    FrameForm, ProtectedScope, ShapeBlocker, StackReason, UnawaitableCall,
};

use axle_hir::expr::{HirExprKind, HirSpawn};
use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending::{
    cut_refusal, derive, twin_of, FirstWait, SuspendingFrames, WaitCause,
};
use axle_sema_facts::call::trait_rows::TraitRows;

use super::hover_docs::DocCtx;
use super::render;

/// Which functions of one program wait.
#[derive(Debug)]
pub(crate) struct WaitFacts {
    rows: TraitRows,
    frames: SuspendingFrames,
}

impl WaitFacts {
    /// `None` when the call graph of a broken program cannot be built.
    pub(crate) fn of(program: &HirProgram) -> Option<Self> {
        let rows = TraitRows::of(program);
        let frames = derive(program, TraitPolicy::Expand(&rows)).ok()?;
        Some(Self { rows, frames })
    }

    fn first_wait(&self, program: &HirProgram, function: &HirFunction) -> Option<FirstWait> {
        self.frames
            .first_wait(program, TraitPolicy::Expand(&self.rows), function)
    }
}

impl DocCtx<'_> {
    /// Whether a call to `function` waits, and because of what.
    pub(super) fn wait_section(&self, function: &HirFunction) -> Option<String> {
        let facts = self.analysis.wait_facts()?;
        if facts.frames.suspends(function.id) {
            return Some(match facts.first_wait(self.hir(), function) {
                Some(wait) => format!(
                    "**Waits** · {}. Other tasks run meanwhile.",
                    self.cause_in_words(wait)
                ),
                None => "**Waits** · other tasks run until it returns.".to_string(),
            });
        }
        facts
            .frames
            .lets_another_task_run(function.id)
            .then(|| "**May wait** · calls a function it only knows as a value.".to_string())
    }

    fn cause_in_words(&self, wait: FirstWait) -> String {
        let cause = match wait.cause {
            WaitCause::Await => "awaits a task".to_string(),
            WaitCause::Monitor => "enters a `synchronized` block".to_string(),
            WaitCause::Calls(callee) => format!("calls `{}`", self.called_name(callee, wait)),
            WaitCause::CallsThroughATrait {
                trait_id,
                method_index,
            } => match self.trait_method_name(trait_id, method_index) {
                Some(method) => format!("calls `{method}`, which waits in one of its types"),
                None => "calls a trait method that waits".to_string(),
            },
            WaitCause::Constructs => "builds a value whose constructor waits".to_string(),
            WaitCause::Releases => "releases a value whose destructor waits".to_string(),
        };
        match self.line_of(wait.site) {
            Some(line) => format!("{cause} (line {line})"),
            None => cause,
        }
    }

    /// The callee as the author wrote it at the site, so a library function does
    /// not show the symbol it links to.
    fn called_name(&self, callee: FunctionId, wait: FirstWait) -> String {
        self.text_at(wait.site)
            .map(str::to_string)
            .unwrap_or_else(|| self.function_name(callee))
    }

    fn trait_method_name(
        &self,
        trait_id: TypeId,
        method_index: TraitMethodIndex,
    ) -> Option<String> {
        let method = self.hir().trait_method_at(trait_id, method_index)?;
        let owner = render::render_type_id(self.hir(), trait_id);
        Some(format!("{owner}.{}", method.name))
    }

    /// The line of `site` as an editor numbers it.
    fn line_of(&self, site: Span) -> Option<u32> {
        let range = self.report.source_map.span_to_lsp_range(site)?;
        Some(range.start.line + 1)
    }

    /// Whether the task `spawn` starts keeps a stack while it waits.
    pub(super) fn launch_section(&self, spawn: &HirSpawn) -> Option<String> {
        if !spawn.runtime.is_pooled() {
            return None;
        }
        let program = self.hir();
        let HirExprKind::Call(call) = &spawn.call.kind else {
            return None;
        };
        let launched = program.try_function(program.resolve_call_fid(&call.target)?)?;
        if launched.is_native && twin_of(program, launched).is_some() {
            return Some("**No stack** · the task is only a wait, no code runs.".to_string());
        }
        let form = self.analysis.wait_facts()?.frames.frame_form(launched.id);
        match (form, cut_refusal(program, launched)) {
            (FrameForm::RunsToCompletion, _) => self
                .report
                .is_clean()
                .then(|| "**Runs on a stack** to its end · it never waits.".to_string()),
            (FrameForm::NeedsStack(reason), _) => Some(self.keeps_a_stack(reason)),
            (FrameForm::Machine, Some(refusal)) => {
                Some(self.keeps_a_stack(StackReason::WaitsThroughAnUnawaitableCall(refusal)))
            }
            (FrameForm::Machine, None) => Some(
                "**No stack while it waits** · only its variables are kept. A wait inside a \
                 `catch` or a `match` guard is the exception, and keeps one."
                    .to_string(),
            ),
        }
    }

    fn keeps_a_stack(&self, reason: StackReason) -> String {
        format!(
            "**Keeps a stack** while it waits · {}.",
            self.reason_in_words(reason)
        )
    }

    fn reason_in_words(&self, reason: StackReason) -> String {
        match reason {
            StackReason::ParksWithoutASuspendForm => {
                "it is a native wait with no other form".to_string()
            }
            StackReason::UntransformableShape(ShapeBlocker::AwaitInProtectedScope(scope)) => {
                format!("it waits inside {}", scope_in_words(scope))
            }
            StackReason::UntransformableShape(ShapeBlocker::ParksOnAMonitor) => {
                "it enters a `synchronized` block".to_string()
            }
            StackReason::ReachesAnUnnameableCall => {
                "it calls a function it only knows as a value".to_string()
            }
            StackReason::CallsABodyThatNeedsAStack(callee) => {
                format!("it calls `{}`, which keeps one", self.function_name(callee))
            }
            StackReason::WaitsThroughAnUnawaitableCall(call) => {
                format!("it waits through {}", unawaitable_in_words(call))
            }
        }
    }
}

fn scope_in_words(scope: ProtectedScope) -> &'static str {
    match scope {
        ProtectedScope::TryFinally => "a `try` that has a `finally`",
        ProtectedScope::Synchronized => "a `synchronized` block",
        ProtectedScope::Defer => "a `defer`",
    }
}

fn unawaitable_in_words(call: UnawaitableCall) -> &'static str {
    match call {
        UnawaitableCall::BorrowsCallersValue => {
            "a call that works in place on a struct of its caller"
        }
        UnawaitableCall::ResultCrossesNoHandle => "a call that returns a nullable or a function",
        UnawaitableCall::TraitSlot => "a trait method",
        UnawaitableCall::Constructor => "a constructor",
        UnawaitableCall::Teardown => "a destructor",
        UnawaitableCall::UnresolvedBody => "a call that names no single function",
    }
}
