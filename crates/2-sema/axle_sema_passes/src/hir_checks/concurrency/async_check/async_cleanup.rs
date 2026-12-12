//! E0767 for the teardown `drop_insertion` leaves in an `async fn` body: a
//! destructor or a handle's release runs at a scope exit on the machine's own
//! stack, and no call in the source names it.
//!
//! Entry: one teardown statement or `Shared<T>` release inside an `async fn`
//! body, the program and the shared [`SuspendingFrames`] fact. Exit: at most one
//! error pushed per site and subject — a value released on several exits of one
//! scope shares the diagnostic. The program is read-only throughout.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_facts::call::suspending::{FrameReach, SuspendingFrames};

use axle_hir::pretty;

use super::async_callee_name::function_display_name;
use crate::error::SemanticError;

/// Refuse `stmt` when it is a teardown whose destructor's frame suspends, or
/// holds a call the program cannot name.
pub(super) fn refuse_statement(
    program: &HirProgram,
    frames: &SuspendingFrames,
    stmt: &HirStmt,
    errors: &mut Vec<SemanticError>,
) {
    let reach = frames.statement_cleanup_reach(program, stmt);
    if reach != FrameReach::Clean {
        let subject = statement_subject(program, &stmt.kind);
        refuse(program, reach, &subject, stmt.span, errors);
    }
}

/// Refuse a `Shared<T>` release of `class` when the destructor it may run
/// suspends, or holds a call the program cannot name.
pub(super) fn refuse_release(
    program: &HirProgram,
    frames: &SuspendingFrames,
    release: &HirExpr,
    class: TypeId,
    errors: &mut Vec<SemanticError>,
) {
    let reach = frames.expression_cleanup_reach(program, release);
    if reach != FrameReach::Clean {
        let subject = program.type_def(class).name();
        refuse(program, reach, subject, release.span, errors);
    }
}

/// What a teardown statement releases, for the diagnostic: the class whose
/// destructor it runs, or the type of the handle it closes.
fn statement_subject(program: &HirProgram, kind: &HirStmtKind) -> String {
    if let HirStmtKind::StackDtor { class, .. }
    | HirStmtKind::DropOwnedObject {
        class_id: Some(class),
        ..
    } = kind
    {
        return program.type_def(*class).name().to_string();
    }
    if let HirStmtKind::DropTraitObject { trait_id, .. } = kind {
        return program.type_def(*trait_id).name().to_string();
    }
    if let HirStmtKind::CloseStdlibHandle { handle, .. } = kind {
        return pretty::pretty_type(&program.types, &handle.ty);
    }
    String::from("a value")
}

/// Turn one non-clean reach into its E0767, unless the same one is already filed.
fn refuse(
    program: &HirProgram,
    reach: FrameReach,
    subject: &str,
    span: Span,
    errors: &mut Vec<SemanticError>,
) {
    let error = match reach {
        FrameReach::Clean => return,
        FrameReach::Suspends => SemanticError::async_destructor_suspends(subject, span),
        // A teardown always names its class or handle, so never this variant.
        FrameReach::UnnameableTarget => return,
        FrameReach::UnnameableFrame(fid) => match function_display_name(program, fid) {
            Some(name) => {
                SemanticError::async_call_to_a_frame_holding_an_unnameable_call(name, span)
            }
            None => SemanticError::async_call_through_an_unnameable_target(span),
        },
    };
    let already = errors
        .iter()
        .any(|e| e.code == error.code && e.span == error.span && e.message == error.message);
    if !already {
        errors.push(error);
    }
}
