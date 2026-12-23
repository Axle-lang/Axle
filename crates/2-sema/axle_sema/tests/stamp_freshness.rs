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
//! | `tail_position` | every `Tail` is the direct value of a `return` passing only scalars or its own read-only parameters | a `tail` qualifier on a call a rewrite moved out of return position |
//! | `read_only_arg_sources` | every stamped position still names the read-only parameter its argument reads whole | a callee reading another binding's storage, where the argument was replaced under the stamp |
//!
//! Each compares in the one direction that miscompiles; a stale answer the
//! other way only keeps a memset, a missing `nofree` or a plain call. Each
//! sweep carries a floor, so a corpus that never exercised the fact cannot
//! pass it vacuously.

mod support;

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::{ReadOnlyArgSource, TailPosition};

use axle_hir::expr::{ArgumentReach, HirExpr, HirExprKind, NodeEffect};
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

/// An oracle for the tail calls that shares nothing with the stamp's own
/// derivation: it reads the shape of each argument of a call stamped `Tail`,
/// where the sweep above asks the predicate the pass asks. An argument that is
/// not a by-value scalar must be the bare read of a read-only parameter of the
/// function, whatever the stamp on it says.
struct TailArgumentShapes<'a> {
    function: &'a HirFunction,
    /// The `Tail` calls with an argument that is neither of the two shapes.
    offenders: Vec<HirNodeId>,
    /// The `Tail` arguments that are a read-only parameter passed on.
    forwarded: usize,
}

impl HirVisit for TailArgumentShapes<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if call.effect.tail_position == TailPosition::Tail {
                for argument in &call.args {
                    let forwards_a_parameter = matches!(
                        argument.kind,
                        HirExprKind::Param(param) if self.function.takes_read_only_address(param)
                    );
                    self.forwarded += usize::from(forwards_a_parameter);
                    if !argument.ty.is_by_value_scalar() && !forwards_a_parameter {
                        self.offenders.push(expr.id);
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// A tail call passes a read-only parameter on only when the argument is that
/// parameter's own read, asked of the argument's shape and not of the stamp.
#[test]
fn test_every_tail_call_argument_is_a_scalar_or_a_bare_read_only_parameter() {
    let mut forwarded = 0;
    let mut disagreements = Vec::new();
    for (name, program) in corpus() {
        for f in program.iter_user_functions() {
            let mut shapes = TailArgumentShapes {
                function: f,
                offenders: Vec::new(),
                forwarded: 0,
            };
            walk_hir_block(&mut shapes, &f.body);
            forwarded += shapes.forwarded;
            for call in shapes.offenders {
                disagreements.push(format!("  {name}: `{}` call {call:?}", f.name));
            }
        }
    }
    assert!(
        forwarded > 0,
        "no corpus tail call forwards a read-only parameter, so this sweep compared nothing"
    );
    assert!(
        disagreements.is_empty(),
        "a call stamped `Tail` passes an argument that is neither a scalar nor a read-only parameter read bare:\n{}",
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
            | HirStmtKind::LeaveTry(_)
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

/// The ids of the calls of a body stamped `Tail`, in `function`.
struct TailCalls<'a> {
    function: &'a HirFunction,
    /// The calls stamped `Tail`.
    calls: HashSet<HirNodeId>,
    /// The calls that are the direct value of a `return` and pass only
    /// by-value scalars or a read-only parameter of the function passed on.
    returned_without_frame_pointers: HashSet<HirNodeId>,
}

impl<'a> TailCalls<'a> {
    fn of(function: &'a HirFunction) -> Self {
        Self {
            function,
            calls: HashSet::new(),
            returned_without_frame_pointers: HashSet::new(),
        }
    }
}

impl HirVisit for TailCalls<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            if let HirExprKind::Call(call) = &value.kind {
                let leaves_nothing = call
                    .argument_reaches(|param| self.function.takes_read_only_address(param))
                    .all(|reach| reach != ArgumentReach::ThisFrame);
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

/// Every call position stamped as forwarding a read-only parameter still holds,
/// in the body codegen receives, an argument that reads exactly that parameter.
/// Codegen degrades a stamp that fails this to a fresh copy, so a disagreement
/// costs a store and not a miscompile: the sweep says where a rewrite made the
/// stamp useless.
#[test]
fn test_every_forwarding_stamp_still_names_the_parameter_its_argument_reads() {
    let mut stamped = 0;
    let mut disagreements = Vec::new();
    for (name, program) in corpus() {
        for f in program.iter_user_functions() {
            let mut calls = ForwardingStamps::default();
            walk_hir_block(&mut calls, &f.body);
            stamped += calls.stamped;
            for call in calls.stale {
                disagreements.push(format!("  {name}: `{}` call {call:?}", f.name));
            }
        }
    }
    assert!(
        stamped > 0,
        "no corpus call is stamped as forwarding, so this sweep compared nothing"
    );
    assert!(
        disagreements.is_empty(),
        "a call is stamped to forward a parameter its argument does not read:\n{}",
        disagreements.join("\n")
    );
}

/// The forwarding stamps of a body, and the calls whose stamp does not hold.
#[derive(Default)]
struct ForwardingStamps {
    stamped: usize,
    stale: Vec<HirNodeId>,
}

impl HirVisit for ForwardingStamps {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            for (index, argument) in call.args.iter().enumerate() {
                let stamp = call.effect.read_only_arg_source(index);
                if stamp == ReadOnlyArgSource::FreshCopy {
                    continue;
                }
                self.stamped += 1;
                if argument.checked_read_only_source(stamp, |_| true) != stamp {
                    self.stale.push(expr.id);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}
