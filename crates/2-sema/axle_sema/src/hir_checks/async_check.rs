//! Structural gates on `async fn` bodies (and their callers) — the
//! restrictions the MVP coroutine state machine cannot express.
//!
//! Runs as a blocking check (after `DoubleAwait`); the async-lowering
//! transform that rewrites the bodies relies on every rule here
//! having already rejected the unsupported shapes:
//!
//! * **E0721** — `await` inside a loop: the flat loop+dispatch
//!   machine cannot re-enter the middle of a structured loop without
//!   goto / full CFG conversion.
//! * **E0722** — `await` inside `defer` / `synchronized`, a `try`
//!   carrying a `finally`, or a `try`-with-resources: these fire
//!   cleanup at scope exit, and a suspension *is* an exit, so the
//!   protected scope would replay at every suspend. A bare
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
//!   `.join()`, `.timeout(...)`): the machine would be a single state,
//!   i.e. a plain function paying frame + handle overhead for nothing —
//!   drop the `async`.

use axle_common::abi::fn_name::MAIN;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType};

use crate::error::SemanticError;

/// Whether a `spawn` result / `await` result type can ride the uniform
/// `i64` task/future handle ABI. Mirrors the cases the codegen
/// `thunk::widen_value_to_i64` ↔ `await_op::narrow_i64_to_hir_type`
/// round-trip handles: integer / float scalars, heap / borrow / arena /
/// string pointers, stdlib handle classes, and boxable composites
/// (tuple / user struct / fixed-size array). Everything else (raw
/// `Ptr`, SIMD `Vec`, first-class `Function`, `Range`, `Nullable`,
/// nested `Task` / `Future`, unresolved `TypeParam`) has no defined
/// transport and is rejected with E0729.
///
/// This predicate is the sema gate for the codegen widen/narrow set: any
/// type it admits must round-trip through
/// `axle_codegen::hir_codegen::concurrency::thunk::widen_value_to_i64` and
/// `…::await_op::narrow_i64_to_hir_type`. A reviewer adding a portable
/// type on the codegen side must extend this match in lock-step, or the
/// program is E0729-clean yet miscompiles on the `into_int_value` narrow.
pub(crate) fn handle_type_is_portable(ty: &HirType) -> bool {
    match ty {
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::Tuple(_)
        | HirType::Array { .. } => true,
        // A user class rides the handle ABI either as a boxed composite
        // (plain class instance) or as a raw i64 (stdlib handle class);
        // both round-trip.
        HirType::User(_) => true,
        // Raw pointers, SIMD vectors, function values, ranges, nullable
        // wrappers, nested handles, and unresolved type parameters have
        // no defined i64 transport.
        HirType::Ptr(_)
        | HirType::Vec { .. }
        | HirType::Function(_)
        | HirType::Range(_)
        | HirType::Nullable(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}

/// Walk the program and push an error per violated async rule.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    super::harness::for_each_user_function(program, errors, |f, errors| {
        // E0729 (spawn/await of a non-portable handle type) can appear in ANY
        // body; the body-shape rules only apply to async bodies.
        let mut v = AsyncRules {
            program,
            errors,
            in_async_body: f.is_async,
            loop_depth: 0,
            protected: None,
            has_suspension: false,
        };
        if f.is_async && f.name == MAIN {
            v.errors.push(SemanticError::async_main(f.span));
        }
        // The single body walk gates the async rules and records whether a
        // suspension was seen (`has_suspension`).
        walk_hir_block(&mut v, &f.body);
        // E0723 (async main) is the primary diagnosis for `async fn main`;
        // don't also fire E0726 (no suspension) on the same function.
        if f.is_async && f.name != MAIN && !v.has_suspension {
            v.errors.push(SemanticError::async_without_await(f.span));
        }
    });
}

struct AsyncRules<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
    in_async_body: bool,
    loop_depth: u32,
    /// The innermost protected construct's display name, when inside
    /// one (`defer` / `try` / `synchronized`).
    protected: Option<&'static str>,
    /// Set the first time an `await` / `.timeout(ms)` suspension is seen
    /// in an async body — so the E0726 "no suspension" verdict is reached
    /// in this single walk rather than a separate pre-scan of the body.
    has_suspension: bool,
}

impl HirVisit for AsyncRules<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {
                self.loop_depth += 1;
                walk_hir_stmt(self, stmt);
                self.loop_depth -= 1;
            }
            // A bare `try`/`catch` is suspension-safe: the resume
            // function re-establishes the catch dispatch block on every
            // entry, so an `await` consumed inside the try routes its
            // throw to the catch within the same invocation. A `finally`
            // (and a `try`-with-resources, whose implicit `close()` is a
            // finally) must replay on the suspend/resume edges — not yet
            // modelled — so those stay gated.
            HirStmtKind::TryCatch(tc) if tc.finally_block.is_none() => {
                walk_hir_stmt(self, stmt);
            }
            HirStmtKind::TryCatch(_) => self.scoped("try/finally", stmt),
            HirStmtKind::TryResources(_) => self.scoped("try-with-resources", stmt),
            HirStmtKind::Synchronized(_) => self.scoped("synchronized", stmt),
            HirStmtKind::Defer(_) => self.scoped("defer", stmt),
            // Not a loop and not a suspend-protected scope: plain descent.
            // Enumerated (not `_`) so a NEW loop-bearing statement (missing a
            // `loop_depth` bump → an inner `await` wrongly un-gated) or a NEW
            // cleanup-bearing scope (missing `scoped()` → cleanup not replayed
            // on the suspend edge) breaks the build and forces a decision.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.in_async_body {
            match &expr.kind {
                // A prefetch reads no value, writes nothing, allocates nothing and
                // runs no user code: there is nothing here to note. Its address
                // expression is reached by the descent like any other child.
                HirExprKind::Prefetch(_) => {}
                // `.timeout(ms)` (`AwaitTimeout`) is a suspension just like
                // `await`: the flat loop+dispatch machine cannot re-enter a
                // structured loop, and a protected scope would replay its
                // cleanup at the suspend. Gate both the same way.
                HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
                    // The body suspends at least once — E0726 will not fire.
                    self.has_suspension = true;
                    if self.loop_depth > 0 {
                        self.errors
                            .push(SemanticError::async_await_in_loop(expr.span));
                    }
                    if let Some(ctx) = self.protected {
                        self.errors
                            .push(SemanticError::async_await_in_protected(ctx, expr.span));
                    }
                }
                HirExprKind::ArenaAlloc(_) => {
                    self.errors
                        .push(SemanticError::async_arena_alloc(expr.span));
                }
                // Not a suspension point and not an arena alloc: no async gate
                // here. Enumerated (not `_`) so a NEW await-like suspension
                // form, or a NEW per-frame arena allocation, cannot reach an
                // async body ungated — which would miscompile the flat
                // state-machine coroutine.
                HirExprKind::IntLiteral(_)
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
                | HirExprKind::AsyncBlock(_)
                | HirExprKind::TaskIsAlive(_)
                | HirExprKind::FutureIsDone(_)
                | HirExprKind::CoroCreate(_)
                | HirExprKind::JoinCreate(_)
                | HirExprKind::Lambda(_)
                | HirExprKind::FnValue(_)
                | HirExprKind::Closure(_)
                | HirExprKind::EnvCapture(_)
                | HirExprKind::Call(_)
                | HirExprKind::HeapAlloc(_)
                | HirExprKind::StackAlloc(_)
                | HirExprKind::SharedAlloc(_)
                | HirExprKind::StructInit(_)
                | HirExprKind::EnumCtor { .. }
                | HirExprKind::ArrayInit(_)
                | HirExprKind::HeapArrayInit { .. }
                | HirExprKind::ArrayConcat { .. }
                | HirExprKind::TupleInit(_)
                | HirExprKind::ArrayRepeat { .. }
                | HirExprKind::Assign(_)
                | HirExprKind::Compound(_)
                | HirExprKind::Spawn(_)
                | HirExprKind::RefcountInc { .. }
                | HirExprKind::RefcountDec { .. }
                | HirExprKind::ShareOwned(_)
                | HirExprKind::Error => {}
            }
        }
        if let HirExprKind::Spawn(inner) = &expr.kind {
            // `spawn asyncFn()` is allowed: the spawned worker thread drives
            // the coroutine on its own event loop (thread-per-core). The
            // async-lowering `CallSites` walker rewrites the inner async call
            // to `CoroCreate` (it descends into `Spawn`), and codegen's spawn
            // thunk emits `coro_create + axle_coro_await` for it — see
            // `hir_codegen::concurrency::{spawn,thunk}`. The only guard that
            // stays is E0729: the spawn thunk widens the target's result to
            // the uniform i64 handle ABI, and a non-portable result type has
            // no defined round-trip. The value that rides the `Task` handle is
            // the resolved result: for a spawned `async fn` the worker DRIVES
            // the coroutine, so gate the future's `T` (peel one `Future<T>`
            // layer), not the `Future` wrapper. A sync spawn's `inner.ty` is
            // already `T`.
            let result_ty = match &inner.ty {
                HirType::Future(t) => t.as_ref(),
                other => other,
            };
            if !handle_type_is_portable(result_ty) {
                let found = crate::pretty::pretty_type(&self.program.types, result_ty);
                self.errors.push(SemanticError::handle_type_not_portable(
                    "spawn", &found, expr.span,
                ));
            }
        }
        // `await` / `.timeout(ms)` narrow the i64 handle back to the
        // result type; gate the same portable set as `spawn`.
        if matches!(
            &expr.kind,
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_)
        ) && !handle_type_is_portable(&expr.ty)
        {
            let found = crate::pretty::pretty_type(&self.program.types, &expr.ty);
            self.errors.push(SemanticError::handle_type_not_portable(
                "await", &found, expr.span,
            ));
        }
        walk_hir_expr(self, expr);
    }
}

impl AsyncRules<'_> {
    /// Walk `stmt` with `protected` set to `ctx`, restoring the
    /// previous (outer) protected context afterwards.
    fn scoped(&mut self, ctx: &'static str, stmt: &HirStmt) {
        let prev = self.protected;
        self.protected = Some(ctx);
        walk_hir_stmt(self, stmt);
        self.protected = prev;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAwait, HirBlock, HirFunction, HirStmt, HirType, HirWhileStmt, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn await_expr() -> HirExpr {
        let fut = HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(fut),
                runtime: axle_hir::AwaitRuntime::Coro,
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
                    axle_hir::HirNodeId::new(0),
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
        use axle_hir::{HirCatchClause, HirTryCatchStmt, LocalId};
        let try_body = HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(await_expr()), sp())],
            result: None,
            span: sp(),
        };
        let catch = HirCatchClause {
            exception_types: vec![HirType::User(axle_hir::TypeId::new(1))],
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

    /// `spawn async_fn()` is ALLOWED (thread-per-core): the spawned worker
    /// drives the coroutine on its own event loop. async-lowering rewrites
    /// the inner async call to `CoroCreate` and codegen emits the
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
            axle_hir::HirNodeId::new(0),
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
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Spawn(Box::new(call)),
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
            "spawn of an async fn is allowed — E0724 is retired: {errors:?}"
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
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::ArenaRef(
                Box::new(HirType::User(axle_hir::TypeId::new(1))),
                axle_hir::ArenaId::new(0),
            ),
            HirExprKind::ArenaAlloc(axle_hir::HirArenaAllocation {
                ty: axle_hir::TypeId::new(1),
                args: vec![],
                arena: axle_hir::ArenaId::new(0),
                strategy: axle_hir::HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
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

    /// Build a `caller` fn whose body spawns a call returning `ret_ty`.
    fn spawn_returning(ret_ty: HirType) -> HirProgram {
        use axle_hir::{HirCallExpr, HirCallTarget};
        let mut p = HirProgram::new();
        let call = HirExpr::new(
            axle_hir::HirNodeId::new(0),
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
            axle_hir::HirNodeId::new(0),
            sp(),
            HirType::Task(Box::new(ret_ty)),
            HirExprKind::Spawn(Box::new(call)),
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

    /// The portability predicate is the SSOT shared by the codegen
    /// `widen_value_to_i64` ↔ `narrow_i64_to_hir_type` round-trip: a
    /// scalar / pointer / composite is portable, a SIMD vector / raw
    /// pointer / function value is not.
    #[test]
    fn test_handle_type_is_portable_matches_round_trip_set() {
        for ty in [
            HirType::I32,
            HirType::I64,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
            HirType::String,
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::Tuple(vec![HirType::I32, HirType::I32].into()),
        ] {
            assert!(handle_type_is_portable(&ty), "{ty:?} must be portable");
        }
        for ty in [
            HirType::Ptr(None),
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
            HirType::Range(Box::new(HirType::I32)),
            HirType::Nullable(Box::new(HirType::I32)),
        ] {
            assert!(!handle_type_is_portable(&ty), "{ty:?} must NOT be portable");
        }
    }
}
