//! Structural gates on `async fn` bodies (and their callers) — the
//! restrictions the coroutine state machine cannot express.
//!
//! Runs as a blocking check (after `DoubleAwait` and `drop_insertion`, whose
//! synthesized cleanups the async rules see); the async-lowering
//! transform that rewrites the bodies relies on every rule here
//! having already rejected the unsupported shapes:
//!
//! * **E0721** — `await` inside a loop: the flat loop+dispatch
//!   machine cannot re-enter the middle of a structured loop without
//!   goto / full CFG conversion.
//! * **E0722** — `await` inside `defer` / `synchronized`, or a `try`
//!   carrying a `finally`: these fire cleanup at scope exit, and a
//!   suspension *is* an exit, so the protected scope would replay at
//!   every suspend. A `try (r : T = …)` resource's close is a `defer`,
//!   so it is gated through that spelling; an `await` in the resource
//!   *body* is an ordinary block await and is not. A bare
//!   `try`/`catch` (no `finally`) is **not** gated: the resume
//!   function re-establishes the catch dispatch block on every entry,
//!   so an `await` consumed inside the `try` routes its throw to the
//!   catch within the same invocation (see
//!   `transforms/async-exceptions.md`).
//! * **E0723** — `async fn main`: the process entry point cannot be
//!   a lazily-pumped coroutine.
//! * **E0725** — arena allocation in an async body: the arena resets
//!   at every function exit, and a suspension IS an exit — an
//!   arena-backed value would dangle across the await.
//! * **E0726** — an `async fn` with no suspension point (`await`,
//!   `.timeout(...)`): the machine would be a single state,
//!   i.e. a plain function paying frame + handle overhead for nothing —
//!   drop the `async`.
//! * **E0729** — a `spawn` or `await` result whose type has no defined
//!   transport across the uniform `i64` handle ABI the thunk widens
//!   into. The set is [`HirType::is_handle_portable`]'s, which codegen's
//!   widen / narrow round-trip reads too.
//! * **E0767** — an `async fn` body reaches an ordinary function whose own
//!   frame suspends, by any number of direct calls (a constructor run by
//!   `new T(args)` included): the shapes E0721 / E0722 refuse inline, since
//!   the callee's frame and the machine would share one stack. The fact is
//!   the callee body's (`axle_hir_facts::call::suspending`); a `spawn`'s
//!   target, of any shape, is exempt — it runs on the task's own frame. A
//!   target the program cannot name, or a callee whose frame holds one, is
//!   refused too: whether it leaves the stack cannot be decided. A destructor
//!   or handle release that `drop_insertion` runs at a scope exit counts as a
//!   call on that frame, which is why this check follows it.
//! * **E0769** — in any body, a task's handle leaves the frame, or dies with it
//!   unread on some path out, while the task borrows a local the frame keeps
//!   (`lent_launch`, read off the launch's `ArgHandover::Lent` stamp, or, for a
//!   direct `async fn` call, off the caller's own release predicate).
//!
//! The walker itself lives in `async_rules`, the diagnostic's subject in
//! `async_callee_name`, the teardown rule in `async_cleanup`; this module derives the shared facts and wires the
//! walks.

mod async_callee_name;
mod async_cleanup;
mod async_rules;
mod lent_launch;

use std::collections::HashMap;

use axle_hir::{FunctionId, HirProgram, TypeId};

use axle_hir_facts::call::from_hir::TraitPolicy;
use axle_hir_facts::call::suspending::{self, SuspendingFrames};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::graph::cfg::CfgError;

use crate::error::SemanticError;
use crate::hir_analyses::trait_dispatch_rows::build_by_trait;
use crate::hir_checks::harness;

/// Walk the program and push an error per violated async rule.
///
/// A suspension graph that cannot be built is a compiler bug, never a
/// verdict: E0767 is then undecidable, so every `async fn` — the only bodies
/// that ask it — carries the internal error at its own span, and every other
/// rule still runs, since none of them reads the graph.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Derived once for every body walk; the rows are built, not read, since
    // `program.trait_dispatch_rows` is assigned after this check.
    let rows = build_by_trait(program);
    let derived = suspending::derive(program, TraitPolicy::Expand(&rows));
    check_under(program, errors, &rows, derived);
}

/// [`check`] once the suspension fact has been derived, or has failed to be.
///
/// Apart from the derivation so a test can hand it a failed one: no real
/// program makes the graph unbuildable.
fn check_under(
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
    rows: &HashMap<TypeId, Vec<Vec<FunctionId>>>,
    derived: Result<SuspendingFrames, CfgError>,
) {
    let (frames, unbuildable) = match derived {
        Ok(frames) => (Some(frames), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let ownership = OwnershipFacts::build(program);
    let launches = lent_launch::LaunchFacts::build(program, &ownership);
    harness::for_each_user_function(program, errors, |f, errors| {
        if let Some(detail) = unbuildable.as_deref().filter(|_| f.is_async) {
            errors.push(SemanticError::suspension_graph_unbuildable(detail, f.span));
        }
        async_rules::run(program, errors, frames.as_ref(), rows, f);
        lent_launch::run(&launches, errors, f);
    });
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArenaId, FunctionId, HirAllocStrategy, HirAwait, HirBlock, HirExpr, HirExprKind,
        HirFunction, HirNodeId, HirSpawn, HirStmt, HirStmtKind, HirType, HirWhileStmt, LocalId,
        TypeId,
    };
    use axle_hir_facts::call::suspending::FrameSuspension;

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn await_expr() -> HirExpr {
        let future = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(future),
                unwind: Default::default(),
            }),
        )
    }

    fn async_fn_with(stmts: Vec<HirStmt>) -> HirProgram {
        let mut p = HirProgram::new();
        p.functions.push(HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            is_async: true,
            body: HirBlock {
                stmts,
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        p
    }

    #[test]
    fn test_async_check_await_in_loop_emits_e0721() {
        let body = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: HirBlock {
                    stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
                    result: None,
                    span: sp(),
                },
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.iter().any(|e| e.code == ErrorCode::E0721));
    }

    /// With no suspension graph, `check`'s own failure branch reports the
    /// internal error once per `async fn`, at that function's span, and nowhere
    /// else; E0767 goes unasked and nothing else does — the body rules read no
    /// graph, so they still refuse what they refuse.
    #[test]
    fn test_async_check_unbuildable_graph_reports_each_async_fn_and_keeps_the_body_rules() {
        let body = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                body: HirBlock {
                    stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
                    result: None,
                    span: sp(),
                },
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )];
        let mut p = async_fn_with(body);
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "plain".to_string(),
            span: Span::new(5, 9),
            ..Default::default()
        });
        let unbuildable = Err(CfgError::EdgeNodeOutOfRange {
            node: 9,
            node_count: 2,
        });
        let mut errors = Vec::new();
        check_under(&p, &mut errors, &HashMap::new(), unbuildable);
        let mut found = codes(&errors);
        found.sort_by_key(|code| format!("{code:?}"));
        assert_eq!(
            found,
            vec![ErrorCode::E0001, ErrorCode::E0721],
            "{errors:?}"
        );
        let internal = errors
            .iter()
            .find(|e| e.code == ErrorCode::E0001)
            .expect("the async fn carries the internal error");
        assert_eq!(internal.span, sp(), "at the async fn's own span");
    }

    #[test]
    fn test_async_check_top_level_await_is_clean() {
        let body = vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "unexpected: {:?}", errors);
    }

    /// A bare `try`/`catch` around an `await` is lifted: the resume
    /// function re-establishes the catch block on every entry, so the
    /// throw routes to the catch within one invocation.
    #[test]
    fn test_async_check_await_in_bare_try_is_clean() {
        use axle_hir::{HirCatchClause, HirTryCatchStmt};
        let try_body = HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
            result: None,
            span: sp(),
        };
        let catch = HirCatchClause {
            exception_types: vec![HirType::User(TypeId::new(1))],
            variable: LocalId::new(1),
            variable_name: "e".to_string(),
            body: HirBlock {
                stmts: vec![],
                result: None,
                span: sp(),
            },
            span: sp(),
            frame_field: None,
            binding_owned: false,
        };
        let body = vec![HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block: try_body,
                catches: vec![catch],
                finally_block: None,
                rethrow: Default::default(),
            }),
            sp(),
        )];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0722),
            "bare try/catch must not gate await: {:?}",
            errors
        );
    }

    /// A `try` carrying a `finally` stays gated — the finally would
    /// have to replay on the suspend/resume edges.
    #[test]
    fn test_async_check_await_in_try_finally_emits_e0722() {
        use axle_hir::HirTryCatchStmt;
        let try_body = HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
            result: None,
            span: sp(),
        };
        let body = vec![HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block: try_body,
                catches: vec![],
                finally_block: Some(HirBlock {
                    stmts: vec![],
                    result: None,
                    span: sp(),
                }),
                rethrow: Default::default(),
            }),
            sp(),
        )];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0722),
            "try/finally around await must gate: {:?}",
            errors
        );
    }

    #[test]
    fn test_async_check_async_main_emits_e0723() {
        let mut p = async_fn_with(vec![]);
        p.functions[0].name = "main".to_string();
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.iter().any(|e| e.code == ErrorCode::E0723));
    }

    /// `spawn async_fn()` is ALLOWED: the spawned task drives the coroutine on
    /// its own carrier's event loop, on the task's own stack. async-lowering
    /// rewrites the inner async call to `CoroCreate` and codegen emits the
    /// `coro_create + await` thunk — so no async gate fires here. Only E0729
    /// (portability of the widened result) still applies; the `i32` result
    /// below is portable, so the program is clean.
    #[test]
    fn test_async_check_spawn_async_fn_is_allowed() {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let mut p = HirProgram::new();
        // The async target, at function index 0.
        let async_fid = p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "task".into(),
            is_async: true,
            body: HirBlock {
                stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        // A *sync* caller that spawns it.
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(async_fid),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "caller".into(),
            is_async: false,
            body: HirBlock {
                stmts: vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0724),
            "spawn of an async fn is allowed — E0724 must not fire: {errors:?}"
        );
        assert!(
            errors.is_empty(),
            "a portable-result spawn of async is fully clean: {errors:?}"
        );
    }

    /// Arena allocation inside an `async fn` body fires E0725 — the
    /// arena resets at every exit and a suspension is an exit.
    #[test]
    fn test_async_check_arena_alloc_in_async_emits_e0725() {
        let arena = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::ArenaRef(Box::new(HirType::User(TypeId::new(1))), ArenaId::new(0)),
            HirExprKind::ArenaAlloc(axle_hir::HirArenaAllocation {
                ty: TypeId::new(1),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
            }),
        );
        // Keep a real suspension so E0726 (no-await) does not also fire.
        let body = vec![
            HirStmt::new(HirStmtKind::Expression(arena), sp()),
            HirStmt::new(HirStmtKind::Expression(await_expr()), sp()),
        ];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0725),
            "arena alloc in an async body must emit E0725: {:?}",
            errors
        );
    }

    /// An `async fn` with no suspension point fires E0726 — a one-state
    /// machine is a plain function paying coroutine overhead for nothing.
    #[test]
    fn test_async_check_async_without_await_emits_e0726() {
        let p = async_fn_with(vec![]);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0726),
            "async fn with no await must emit E0726: {:?}",
            errors
        );
    }

    /// A plain (non-`async`) function whose body awaits: the shape the
    /// inline gates forbid and that `spawn` exists to reach.
    fn suspending_helper(p: &mut HirProgram) -> FunctionId {
        p.push_function(HirFunction {
            name: "helper".to_string(),
            body: HirBlock {
                stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        })
    }

    fn call_to(callee: FunctionId) -> HirExpr {
        use axle_hir::{HirCallExpr, HirCallTarget};
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(callee),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A call whose target is a function **value**: the callee expression is
    /// whatever sits in a function-typed place, and no body is named by it.
    /// The callee's own type is not read by the verdict, so `Unit` is the
    /// placeholder the sibling scans in this crate already use.
    fn call_through_a_function_value() -> HirExpr {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let callee = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Local(LocalId::new(7)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(callee)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn spawn_of(call: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        )
    }

    /// A one-statement function pushed under `name`.
    fn fn_body_expr(p: &mut HirProgram, name: &str, is_async: bool, expr: HirExpr) {
        p.push_function(HirFunction {
            name: name.to_string(),
            is_async,
            body: HirBlock {
                stmts: vec![HirStmt::new(HirStmtKind::Expression(expr), sp())],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
    }

    fn codes(errors: &[crate::error::SemanticError]) -> Vec<ErrorCode> {
        errors.iter().map(|e| e.code).collect()
    }

    /// The bypass this gate closes: an `async fn` body reaching an
    /// await-ing plain function by a direct call puts the callee's native
    /// frame inside the machine, which is the inline shape E0721 / E0722
    /// exist to refuse.
    #[test]
    fn test_async_check_direct_call_to_suspending_plain_fn_emits_e0767() {
        let mut p = HirProgram::new();
        let helper = suspending_helper(&mut p);
        fn_body_expr(&mut p, "outer", true, call_to(helper));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0767),
            "an async body calling an await-ing plain fn must gate: {:?}",
            codes(&errors)
        );
    }

    /// `spawn` is the legal way to reach such a function: the spawned task
    /// owns the callee's frame, so nothing of this body's machine shares
    /// it. The corpus shape is `spawn acceptOne(srv)`.
    #[test]
    fn test_async_check_async_body_spawning_suspending_plain_fn_is_clean() {
        let mut p = HirProgram::new();
        let helper = suspending_helper(&mut p);
        fn_body_expr(&mut p, "outer", true, spawn_of(call_to(helper)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0767),
            "a spawned await-ing plain fn is not a direct call: {:?}",
            codes(&errors)
        );
    }

    /// Transitive: `outer` (async) calls `mid`, which has no `await` of its own
    /// but calls the await-ing `helper` from the machine's stack.
    #[test]
    fn test_async_check_two_hop_direct_call_emits_e0767() {
        let mut p = HirProgram::new();
        let helper = suspending_helper(&mut p);
        fn_body_expr(&mut p, "mid", false, call_to(helper));
        let mid = FunctionId::new(1);
        fn_body_expr(&mut p, "outer", true, call_to(mid));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0767),
            "an async body reaching an await-ing fn two calls out must gate: {:?}",
            codes(&errors)
        );
    }

    /// A call through a function value names no readable body, so only the
    /// `async fn` body refuses it; an ordinary frame keeps making it.
    #[test]
    fn test_async_check_call_through_a_function_value_emits_e0767() {
        let body = vec![
            HirStmt::new(HirStmtKind::Expression(await_expr()), sp()),
            HirStmt::new(
                HirStmtKind::Return(Some(call_through_a_function_value())),
                sp(),
            ),
        ];
        let p = async_fn_with(body);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        let refused: Vec<&crate::error::SemanticError> = errors
            .iter()
            .filter(|e| e.code == ErrorCode::E0767)
            .collect();
        assert_eq!(
            refused.len(),
            1,
            "one call through a function value earns exactly one E0767: {:?}",
            codes(&errors)
        );
        assert!(
            refused[0]
                .message
                .contains("not a body the compiler can name"),
            "the refusal says the target cannot be named, not that it \
             suspends: {}",
            refused[0].message
        );
    }

    /// One call out: a named callee whose frame calls through a function value
    /// is refused, and the diagnostic names that callee.
    #[test]
    fn test_async_check_call_to_a_frame_holding_a_function_value_emits_e0767() {
        let mut p = HirProgram::new();
        fn_body_expr(&mut p, "apply", false, call_through_a_function_value());
        let apply = FunctionId::new(0);
        p.push_function(HirFunction {
            name: "outer".into(),
            is_async: true,
            body: HirBlock {
                stmts: vec![
                    HirStmt::new(HirStmtKind::Expression(await_expr()), sp()),
                    HirStmt::new(HirStmtKind::Return(Some(call_to(apply))), sp()),
                ],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        check(&p, &mut errors);
        let refused: Vec<&crate::error::SemanticError> = errors
            .iter()
            .filter(|e| e.code == ErrorCode::E0767)
            .collect();
        assert_eq!(
            refused.len(),
            1,
            "the callee holding the unnameable site earns one E0767: {:?}",
            codes(&errors)
        );
        assert!(
            refused[0]
                .message
                .contains("`apply` runs a call the compiler cannot name"),
            "the refusal names the callee, not the site behind it: {}",
            refused[0].message
        );
    }

    /// The same chain reached through `spawn` is legal at every depth: the
    /// task owns the frame it runs on.
    #[test]
    fn test_async_check_spawned_suspending_callee_is_clean() {
        let mut p = HirProgram::new();
        let helper = suspending_helper(&mut p);
        fn_body_expr(&mut p, "mid", false, call_to(helper));
        let mid = FunctionId::new(1);
        fn_body_expr(&mut p, "outer", true, spawn_of(call_to(mid)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0767),
            "a spawned chain runs on the task's own frame, at any depth: {:?}",
            codes(&errors)
        );
    }

    /// A **synchronous** caller — `main`, or any plain function — drives the
    /// event loop from its own frame, so calling an await-ing function is legal.
    #[test]
    fn test_async_check_sync_caller_of_suspending_plain_fn_is_clean() {
        let mut p = HirProgram::new();
        let helper = suspending_helper(&mut p);
        fn_body_expr(&mut p, "oneRound", false, call_to(helper));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0767),
            "a synchronous caller of an await-ing fn is not gated: {:?}",
            codes(&errors)
        );
    }

    /// The exemption is the spawned *target*, not its whole sub-tree: an
    /// argument is a call this body makes, and stays gated.
    #[test]
    fn test_async_check_suspending_call_in_spawn_argument_emits_e0767() {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let mut p = HirProgram::new();
        let helper = suspending_helper(&mut p);
        let outer_helper = suspending_helper(&mut p);
        let inner = call_to(helper);
        let target = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(outer_helper),
                args: vec![inner],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        fn_body_expr(&mut p, "outer", true, spawn_of(target));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0767),
            "a suspending call in a spawn's arguments is this body's own: {:?}",
            codes(&errors)
        );
    }

    /// Build a `caller` fn whose body spawns a call returning `ret_ty`.
    fn spawn_returning(ret_ty: HirType) -> HirProgram {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let mut p = HirProgram::new();
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ret_ty.clone(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(7)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(ret_ty)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "caller".into(),
            is_async: false,
            body: HirBlock {
                stmts: vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        p
    }

    /// `spawn fn() : i32` — a scalar result rides the i64 handle ABI, so
    /// the portability gate stays silent.
    #[test]
    fn test_async_check_spawn_scalar_return_is_clean() {
        let p = spawn_returning(HirType::I32);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0729),
            "a scalar spawn return must not gate: {:?}",
            errors
        );
    }

    /// `spawn fn() : char` — a Unicode codepoint zero-extends into the
    /// i64 handle, so it is portable too (regression for the codegen
    /// `Char` widen/narrow arms).
    #[test]
    fn test_async_check_spawn_char_return_is_clean() {
        let p = spawn_returning(HirType::Char);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0729),
            "a char spawn return must not gate: {:?}",
            errors
        );
    }

    /// `spawn fn() : Range<i32>` — a range has no defined i64 round-trip,
    /// so the portability gate fires E0729.
    #[test]
    fn test_async_check_spawn_range_return_emits_e0729() {
        let p = spawn_returning(HirType::Range(Box::new(HirType::I32)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0729),
            "a non-portable spawn return must emit E0729: {:?}",
            errors
        );
    }

    /// A `Future` handed to `spawn` — as the argument itself, or in a field of
    /// the `Shared` object the argument is — would be consumed through another
    /// carrier's table. Both launches are refused at their operand; the plain
    /// scalar launch beside them is not.
    #[test]
    fn test_async_check_future_handed_to_a_launch_emits_e0729() {
        let (_hir, errors) = analyze_code_recovering(
            "fn id(i : i32) : i32 { return i; }\n\
             fn waiter(f : Future<i32>) : i32 { return await f; }\n\
             class Holder {\n\
                 pub(file) f : Future<i32>;\n\
                 pub(file) ready : i32;\n\
                 constructor() { self.ready = 0; }\n\
             }\n\
             fn reads(h : Shared<Holder>) : i32 { return h.ready; }\n\
             fn main() : i32 {\n\
                 let mut f : Future<i32> = spawn id(1);\n\
                 let g : Future<i32> = spawn waiter(f);\n\
                 let mut h : Shared<Holder> = new shared Holder();\n\
                 h.f = spawn id(2);\n\
                 let r : Future<i32> = spawn reads(h);\n\
                 return await g + await r;\n\
             }\n",
        );
        assert_eq!(
            errors.iter().filter(|e| e.code == ErrorCode::E0729).count(),
            2,
            "{:?}",
            codes(&errors)
        );
    }

    /// Build a `caller` fn whose body launches, through `Thread::run`, a call
    /// typed `call_ty` — a launch whose fate construction seeds as discarded.
    fn thread_launching(call_ty: HirType) -> HirProgram {
        use axle_hir::{HirCallExpr, HirCallTarget, SpawnRuntime};
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            call_ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(7)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let launch = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Spawn(HirSpawn::launch(Box::new(call), SpawnRuntime::OsThread)),
        );
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "caller".into(),
            body: HirBlock {
                stmts: vec![HirStmt::new(HirStmtKind::Expression(launch), sp())],
                result: None,
                span: sp(),
            },
            span: sp(),
            ..Default::default()
        });
        p
    }

    /// A synchronous `Thread` entry's result is released on the worker and
    /// crosses no slot, so a type with no transport is admitted.
    #[test]
    fn test_async_check_thread_entry_range_result_is_clean() {
        let p = thread_launching(HirType::Range(Box::new(HirType::I32)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0729),
            "a discarded synchronous result crosses no slot: {:?}",
            codes(&errors)
        );
    }

    /// An `async fn` entry's result crosses the coroutine's own handle before
    /// the worker reads it, so a discarded launch of one is still gated.
    #[test]
    fn test_async_check_thread_coroutine_entry_range_result_emits_e0729() {
        let range = HirType::Range(Box::new(HirType::I32));
        let p = thread_launching(HirType::Future(Box::new(range)));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0729),
            "a coroutine entry's result rides its handle: {:?}",
            codes(&errors)
        );
    }

    /// `new T()` runs its constructor from an **allocation, not a call**, so an
    /// awaiting constructor puts its frame on the machine's stack. Both halves
    /// are asserted — the fact (the ctor suspends) and the site (the gate fires
    /// on the allocation) — since either alone reads as a proof.
    #[test]
    fn test_async_check_allocating_a_class_whose_ctor_awaits_emits_e0767() {
        let (hir, errors) = analyze_code_recovering(
            "use std::concurrent::Async;\n\
             class Worker {\n\
                 constructor() {\n\
                     await Async::sleep(1);\n\
                 }\n\
             }\n\
             async fn outer() : i32 {\n\
                 await Async::sleep(1);\n\
                 let w = new Worker();\n\
                 return 0;\n\
             }\n",
        );
        let ctor = hir
            .functions
            .iter()
            .find(|f| f.name.ends_with(&axle_hir::naming::ctor_of("Worker")))
            .map(|f| f.id)
            .expect("the fixture declares `Worker`'s constructor");
        let frames =
            suspending::derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(ctor),
            FrameSuspension::Suspends,
            "a constructor whose body awaits leaves its own frame"
        );
        assert_eq!(
            errors.iter().filter(|e| e.code == ErrorCode::E0767).count(),
            1,
            "the allocation site is a call the machine makes: {:?}",
            codes(&errors)
        );
    }

    /// The same constructor **through a `spawn`** runs on the task's stack: the
    /// exemption is the spawned *position*, not the target's shape. The
    /// derivation half holds the exemption **transitive** — a filed ctor edge
    /// would mark the spawner's frame suspending and refuse its callers.
    #[test]
    fn test_async_check_spawning_a_class_whose_ctor_awaits_emits_nothing() {
        let (hir, errors) = analyze_code_recovering(
            "use std::concurrent::Async;\n\
             class Worker {\n\
                 constructor() {\n\
                     await Async::sleep(1);\n\
                 }\n\
             }\n\
             async fn outer() : i32 {\n\
                 let mut f = spawn new Worker();\n\
                 await Async::sleep(1);\n\
                 return 0;\n\
             }\n",
        );
        let ctor = hir
            .functions
            .iter()
            .find(|f| f.name.ends_with(&axle_hir::naming::ctor_of("Worker")))
            .map(|f| f.id)
            .expect("the fixture declares `Worker`'s constructor");
        let outer = hir
            .functions
            .iter()
            .find(|f| f.name == "outer")
            .map(|f| f.id)
            .expect("the fixture declares `outer`");
        let frames =
            suspending::derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(ctor),
            FrameSuspension::Suspends,
            "a constructor whose body awaits leaves its own frame"
        );
        assert_eq!(
            frames.frame_suspension(outer),
            FrameSuspension::DoesNotSuspend,
            "the spawned constructor runs on the task's frame, not the spawner's"
        );
        assert_eq!(
            errors.iter().filter(|e| e.code == ErrorCode::E0767).count(),
            0,
            "the spawned allocation is the exempt target, whatever its shape: {:?}",
            codes(&errors)
        );
    }

    /// The graph and the per-site reader have to answer the same question.
    ///
    /// A call to an `async fn` is no edge; a reader skipping that filter would
    /// refuse `await b()` too — the shape E0767's hint prescribes — and count
    /// one too many. `b` is the one defect (it awaits, so no E0726 either).
    #[test]
    fn test_async_check_async_callee_in_the_chain_emits_one_e0767() {
        let (_hir, errors) = analyze_code_recovering(
            "use std::concurrent::Async;\n\
             fn helper() : i32 {\n\
                 await Async::sleep(1);\n\
                 return 1;\n\
             }\n\
             async fn b() : i32 {\n\
                 await Async::sleep(1);\n\
                 return helper();\n\
             }\n\
             async fn a() : i32 {\n\
                 return await b();\n\
             }\n",
        );
        let e0767: Vec<_> = errors
            .iter()
            .filter(|e| e.code == ErrorCode::E0767)
            .collect();
        assert_eq!(
            e0767.len(),
            1,
            "`a`'s call to the async `b` mints a machine, not a shared frame: {:?}",
            codes(&errors)
        );
        assert!(
            e0767[0].message.contains("helper"),
            "the one rejection is `b`'s own call: {}",
            e0767[0].message
        );
    }

    /// A class whose `drop()` parks, as an `async fn` local.
    const PARKING_DESTRUCTOR: &str = "use std::concurrent::Async;\n\
         class Guard {\n\
             pub(file) n : i32;\n\
             constructor() { self.n = 0; }\n\
             drop() { sleep(1); }\n\
         }\n";

    /// The destructor is inserted at the scope exit, so no call in the source
    /// names it: the graph has to read the teardown statement. Both halves are
    /// asserted — the class destructor's frame parks (the fact), and the
    /// `async fn` holding the teardown is refused (the site).
    #[test]
    fn test_async_check_stack_local_with_a_parking_destructor_emits_e0767() {
        let (hir, errors) = analyze_code_recovering(&format!(
            "{PARKING_DESTRUCTOR}\
             async fn f() : i32 {{\n\
                 let g : Guard = new Guard();\n\
                 await Async::sleep(1);\n\
                 return g.n;\n\
             }}\n"
        ));
        let dtor = hir
            .functions
            .iter()
            .find(|f| f.name == axle_hir::naming::dtor_of("Guard"))
            .map(|f| f.id)
            .expect("the fixture declares `Guard`'s destructor");
        let frames =
            suspending::derive(&hir, TraitPolicy::Opaque).expect("the test graph is well formed");
        assert_eq!(
            frames.frame_suspension(dtor),
            FrameSuspension::Suspends,
            "a destructor whose body parks leaves its own frame"
        );
        let refused: Vec<_> = errors
            .iter()
            .filter(|e| e.code == ErrorCode::E0767)
            .collect();
        assert!(
            !refused.is_empty(),
            "the scope exit is a call the machine makes: {:?}",
            codes(&errors)
        );
        assert!(
            refused[0].message.contains("`Guard`"),
            "the refusal names the dropped class: {}",
            refused[0].message
        );
    }

    /// A `Shared<T>` release runs the destructor when it is the last reference.
    #[test]
    fn test_async_check_shared_release_with_a_parking_destructor_emits_e0767() {
        let (_hir, errors) = analyze_code_recovering(&format!(
            "{PARKING_DESTRUCTOR}\
             async fn f() : i32 {{\n\
                 let g : Shared<Guard> = new shared Guard();\n\
                 await Async::sleep(1);\n\
                 return g.n;\n\
             }}\n"
        ));
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0767),
            "the release site is a call the machine makes: {:?}",
            codes(&errors)
        );
    }

    /// The teardown sits in a plain function: its frame parks, and the
    /// `async fn` calling it shares that frame.
    #[test]
    fn test_async_check_call_to_a_plain_fn_holding_a_parking_teardown_emits_e0767() {
        let (_hir, errors) = analyze_code_recovering(&format!(
            "{PARKING_DESTRUCTOR}\
             fn scoped() : i32 {{\n\
                 let g : Guard = new Guard();\n\
                 return g.n;\n\
             }}\n\
             async fn f() : i32 {{\n\
                 await Async::sleep(1);\n\
                 return scoped();\n\
             }}\n"
        ));
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0767),
            "a plain frame whose cleanup parks is a parking frame: {:?}",
            codes(&errors)
        );
    }

    /// The same teardown in a plain function that nothing async reaches is
    /// legal: an ordinary frame drives the event loop from its own stack.
    #[test]
    fn test_async_check_parking_destructor_in_a_plain_fn_is_clean() {
        let (_hir, errors) = analyze_code_recovering(&format!(
            "{PARKING_DESTRUCTOR}\
             fn scoped() : i32 {{\n\
                 let g : Guard = new Guard();\n\
                 return g.n;\n\
             }}\n\
             fn main() : i32 {{ return scoped(); }}\n"
        ));
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0767),
            "only an `async fn` body is gated: {:?}",
            codes(&errors)
        );
    }
}
