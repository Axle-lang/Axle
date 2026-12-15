//! **Invariant**: the stamps concluded before the analyses-phase rewrites still
//! agree with the bodies codegen receives.
//!
//! `ctor_init`, `nofree` and `tail_call` run ahead of `fault_lower`,
//! `accessor_coalesce`, `narrowing_roundtrip` and the later rewrites, each of
//! which declares it destroys no fact. The declaration is a claim, and each
//! sweep below holds one fact to it over the whole corpus:
//!
//! | Fact | Agreement | A disagreement costs |
//! |---|---|---|
//! | `ctor_inits_all` | a constructor claiming every field written lets nothing out | the memset skipped on an unwind that leaves a field unwritten |
//! | `no_free` | the body holds no release and resets no arena | LLVM's `nofree` on a function that frees, and a load hoisted across the free |
//! | `tail_position` | every `Tail` is the direct value of a `return` passing only scalars | a `tail` qualifier on a call a rewrite moved out of return position |
//!
//! Each compares in the one direction that miscompiles; a stale answer the
//! other way only keeps a memset, a missing `nofree` or a plain call. Each
//! sweep carries a floor, so a corpus that never exercised the fact cannot
//! pass it vacuously.

mod support;

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::verdict::{ParamPassing, TailPosition};

use axle_hir::expr::{HirExpr, HirExprKind, NodeEffect};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

/// Every `compile_pass` sample that lowers, with its corpus-relative name.
fn corpus() -> Vec<(String, HirProgram)> {
    let meta = support::stdlib_metadata();
    support::collect_samples()
        .into_iter()
        .filter(|(name, _)| support::expect_pass(name) == Some(true))
        .map(|(name, path)| {
            let program = support::lowered_pass_sample(&name, &path, &meta);
            (name, program)
        })
        .collect()
}

#[test]
fn test_no_constructor_claims_every_field_written_while_it_may_raise() {
    let mut claims = 0;
    let mut raising_ctors = 0;
    let mut disagreements = Vec::new();
    for (name, program) in corpus() {
        for f in program.iter_user_functions().filter(|f| f.is_constructor()) {
            claims += usize::from(f.ctor_inits_all);
            raising_ctors += usize::from(f.may_throw());
            if f.ctor_inits_all && f.may_throw() {
                disagreements.push(format!("  {name}: `{}`", f.name));
            }
        }
    }
    assert!(
        claims > 0 && raising_ctors > 0,
        "the corpus holds {claims} constructors claiming every field and {raising_ctors} \
         that may raise; with either at zero this sweep compares nothing"
    );
    assert!(
        disagreements.is_empty(),
        "a constructor that may raise is stamped as writing every field, so its \
         pre-construction memset is skipped:\n{}",
        disagreements.join("\n")
    );
}

#[test]
fn test_no_free_function_releases_nothing_in_its_final_body() {
    let mut proven = 0;
    let mut disagreements = Vec::new();
    for (name, program) in corpus() {
        for f in program.iter_user_functions() {
            if !program.purity.get(&f.id).is_some_and(|p| p.no_free) {
                continue;
            }
            proven += 1;
            let mut releases = Releases::default();
            walk_hir_block(&mut releases, &f.body);
            if f.uses_arena || releases.found {
                disagreements.push(format!("  {name}: `{}`", f.name));
            }
        }
    }
    assert!(
        proven > 0,
        "no corpus function is stamped `no_free`, so this sweep compared nothing"
    );
    assert!(
        disagreements.is_empty(),
        "a function stamped `no_free` releases in the body codegen receives:\n{}",
        disagreements.join("\n")
    );
}

/// Every call stamped `Tail` is, in the body codegen receives, the direct
/// value of a `return` and passes only by-value scalars or the function's own
/// read-only parameters passed on: the shape `tail_call` recognises. Asked of
/// the final bodies, so a rewrite that moved a stamped call out of return
/// position, or handed it a pointer into the frame, shows here.
#[test]
fn test_every_tail_call_is_returned_with_arguments_that_leave_nothing_in_the_frame() {
    let mut stamped = 0;
    let mut disagreements = Vec::new();
    for (name, program) in corpus() {
        for f in program.iter_user_functions() {
            let mut tails = TailCalls::of(f);
            walk_hir_block(&mut tails, &f.body);
            stamped += tails.calls.len();
            for call in tails
                .calls
                .difference(&tails.returned_without_frame_pointers)
            {
                disagreements.push(format!("  {name}: `{}` call {call:?}", f.name));
            }
        }
    }
    assert!(
        stamped > 0,
        "no corpus call is stamped `Tail`, so this sweep compared nothing"
    );
    assert!(
        disagreements.is_empty(),
        "a call reaches codegen stamped `Tail` outside a `return f(..)` whose arguments leave nothing in the frame:\n{}",
        disagreements.join("\n")
    );
}

/// Whether a body releases anything itself: a teardown statement, or a node
/// whose effect is a release.
#[derive(Default)]
struct Releases {
    found: bool,
}

impl HirVisit for Releases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // The teardowns `nofree` reads as frees. Every variant is named, so a
        // new statement kind breaks this build until it is classified here too.
        match &stmt.kind {
            HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. } => self.found = true,
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind.effect(), NodeEffect::Release) {
            self.found = true;
        }
        walk_hir_expr(self, expr);
    }
}

/// The ids of the calls of a body stamped `Tail`, in a function whose
/// read-only parameters are `read_only_params`.
struct TailCalls {
    /// The calls stamped `Tail`.
    calls: HashSet<HirNodeId>,
    /// The calls that are the direct value of a `return` and pass only
    /// by-value scalars or a read-only parameter of the function passed on.
    returned_without_frame_pointers: HashSet<HirNodeId>,
    read_only_params: HashSet<ParamId>,
}

impl TailCalls {
    fn of(function: &HirFunction) -> Self {
        Self {
            calls: HashSet::new(),
            returned_without_frame_pointers: HashSet::new(),
            read_only_params: function
                .params
                .iter()
                .filter(|p| p.passing == ParamPassing::ByReadOnlyAddress)
                .map(|p| p.id)
                .collect(),
        }
    }
}

impl HirVisit for TailCalls {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            if let HirExprKind::Call(call) = &value.kind {
                let leaves_nothing = call.args.iter().enumerate().all(|(index, a)| {
                    let source = call.effect.read_only_arg_source(index);
                    a.ty.is_by_value_scalar()
                        || a.is_forwarded_as(source, |param| self.read_only_params.contains(&param))
                });
                if leaves_nothing {
                    self.returned_without_frame_pointers.insert(value.id);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if call.effect.tail_position == TailPosition::Tail {
                self.calls.insert(expr.id);
            }
        }
        walk_hir_expr(self, expr);
    }
}
