//! Concurrency restriction on capturing closures (**E0734**).
//!
//! A capturing closure ([`HirExprKind::Closure`]) owns an environment
//! allocated in — and released by — its creating frame. Letting one cross
//! a `spawn` (a new thread reads the environment past the frame) or live
//! inside an `async` body (the coroutine frame suspends and resumes across
//! the environment's scope-exit teardown) could leave the environment
//! dangling. Both are rejected conservatively rather than risk a
//! use-after-free: any function value that may carry an environment is
//! refused inside a `spawn` subtree or an `async` body.
//!
//! A value carries no environment when it is a bare `FnValue` (a named
//! function, or a lambda that captures nothing — hoisted to one), or a local
//! every write of which stores such a value. Everything else of a function
//! type may: a literal `Closure`, a parameter, a call result, a field read,
//! a local written from any of them.
//!
//! A launch hands its operands to the task whole, so a class, struct, tuple
//! or array operand that may hold a function value anywhere inside it is
//! refused too: the closure would cross inside the value.
//!
//! Read-only: it walks the lowered HIR and only appends diagnostics. The
//! per-lambda capture-set restrictions (by-value scalars or a co-owned
//! `Shared<T>`, no `self`, no nested capture, no writes — E0700 / E0731 /
//! E0733) are enforced earlier, at lambda lowering; this pass owns only the
//! concurrency gate.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirSpawn, HirStmt, HirStmtKind,
    HirType, LocalId,
};

use super::type_reach::TypeReach;
use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty;

/// Run the capturing-closure concurrency check on every user function.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        check_function(program, f, errors);
    });
}

fn check_function(program: &HirProgram, f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let env_free_locals = env_free_locals(f);
    let mut walk = ClosureConcurrencyWalk {
        program,
        env_free_locals: &env_free_locals,
        in_async_fn: f.is_async,
        spawn_depth: 0,
        errors,
    };
    walk.visit_block(&f.body);
}

/// What one write stores into a function-typed local.
#[derive(Debug, Clone, Copy)]
enum StoredValue {
    /// A bare function value — no environment.
    BareFunction,
    /// Whatever the named local holds.
    CopyOf(LocalId),
    /// Anything else of a function type: may carry an environment.
    MayCarryEnvironment,
}

fn stored_value(e: &HirExpr) -> StoredValue {
    if let HirExprKind::FnValue(_) = e.kind {
        return StoredValue::BareFunction;
    }
    if let HirExprKind::Local(id) = e.kind {
        return StoredValue::CopyOf(id);
    }
    StoredValue::MayCarryEnvironment
}

/// Records every write into a local, and which locals a `let` declares —
/// a local bound some other way (a `for … of` element, a pattern) has writes
/// this walk does not see, so it is never counted environment-free.
#[derive(Default)]
struct LocalWrites {
    declared: HashSet<LocalId>,
    writes: HashMap<LocalId, Vec<StoredValue>>,
}

impl HirVisit for LocalWrites {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            self.declared.insert(v.local);
            if let Some(init) = &v.init {
                self.writes
                    .entry(v.local)
                    .or_default()
                    .push(stored_value(init));
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = a.target {
                self.writes
                    .entry(id)
                    .or_default()
                    .push(stored_value(&a.value));
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The function-typed locals that never hold an environment: declared by a
/// `let`, and only ever written a bare function value or the value of
/// another such local. A greatest fixpoint — every candidate starts free and
/// loses the title on a write that may carry an environment, so a cycle of
/// copies with no other source stays free, which it is.
fn env_free_locals(f: &HirFunction) -> HashSet<LocalId> {
    let mut seen = LocalWrites::default();
    seen.visit_block(&f.body);
    let mut free: HashSet<LocalId> = f
        .locals
        .iter()
        .filter(|l| matches!(l.ty, HirType::Function(_)) && seen.declared.contains(&l.id))
        .map(|l| l.id)
        .collect();
    loop {
        let before = free.len();
        // `retain` cannot read the set it is shrinking: each round judges the
        // copies against the previous round's verdict.
        let snapshot = free.clone();
        free.retain(|id| {
            seen.writes.get(id).is_none_or(|stores| {
                stores.iter().all(|s| match s {
                    StoredValue::BareFunction => true,
                    StoredValue::CopyOf(src) => snapshot.contains(src),
                    StoredValue::MayCarryEnvironment => false,
                })
            })
        });
        if free.len() == before {
            return free;
        }
    }
}

struct ClosureConcurrencyWalk<'a> {
    program: &'a HirProgram,
    env_free_locals: &'a HashSet<LocalId>,
    /// Whether the enclosing function is `async` — any environment in it is
    /// conservatively rejected (it could be live across a suspension).
    in_async_fn: bool,
    /// Nesting depth of `spawn` subtrees currently being walked.
    spawn_depth: u32,
    errors: &'a mut Vec<SemanticError>,
}

impl ClosureConcurrencyWalk<'_> {
    /// A function value that may carry a captured environment — see the
    /// module doc for which ones do not.
    fn carries_environment(&self, expr: &HirExpr) -> bool {
        if !matches!(expr.ty, HirType::Function(_)) {
            return false;
        }
        let env_free = matches!(expr.kind, HirExprKind::FnValue(_))
            || matches!(&expr.kind, HirExprKind::Local(id) if self.env_free_locals.contains(id));
        !env_free
    }

    /// Refuse each operand a launch hands over that holds a function value
    /// inside an aggregate. A function-typed operand itself is the
    /// expression rule's, reached by the walk.
    fn refuse_aggregate_operands(&mut self, spawn: &HirSpawn) {
        for operand in spawn.launch_args() {
            if !matches!(operand.ty, HirType::Function(_))
                && TypeReach::over(self.program).holds_function_value(&operand.ty)
            {
                let found = pretty::pretty_type(&self.program.types, &operand.ty);
                self.errors
                    .push(SemanticError::function_value_in_launch_operand(
                        &found,
                        operand.span,
                    ));
            }
        }
    }
}

impl HirVisit for ClosureConcurrencyWalk<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            // Everything reachable from the spawned expression crosses the
            // thread boundary. Walking `spawn.call` here covers the whole
            // subtree, so return instead of falling through to a second walk.
            self.spawn_depth += 1;
            self.refuse_aggregate_operands(spawn);
            self.visit_expr(&spawn.call);
            self.spawn_depth -= 1;
            return;
        }
        if (self.in_async_fn || self.spawn_depth > 0) && self.carries_environment(expr) {
            self.errors
                .push(SemanticError::closure_in_concurrency(expr.span));
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        Capture, CaptureMode, CaptureSource, EnvTier, FnAbi, FunctionId, HirBlock, HirCallExpr,
        HirCallTarget, HirClosure, HirExpr, HirExprKind, HirFunction, HirLocal, HirNodeId,
        HirSpawn, HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId,
    };

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn fn_type() -> HirType {
        HirType::Function(axle_hir::FunctionSig {
            params: vec![],
            return_type: Box::new(HirType::I32),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        })
    }

    fn closure_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            fn_type(),
            HirExprKind::Closure(HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(0),
                captures: vec![Capture {
                    source: CaptureSource::Local(LocalId::new(0)),
                    ty: HirType::I32,
                    mode: CaptureMode::ByValueCopy,
                    refcount_on_capture: false,
                    nullability: Default::default(),
                }],
                env_tier: EnvTier::Heap,
            }),
        )
    }

    fn fn_value() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            fn_type(),
            HirExprKind::FnValue(FunctionId::new(0)),
        )
    }

    fn local_read(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            fn_type(),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `let g = <init>; g()` in a function whose `is_async` is `is_async`.
    fn calls_a_local_initialised_with(init: HirExpr, is_async: bool) -> HirFunction {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "g".into(),
                ty: fn_type(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(local_read(1))),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        HirFunction {
            name: "f".into(),
            is_async,
            locals: vec![HirLocal {
                id: LocalId::new(1),
                name: "g".into(),
                ty: fn_type(),
                span: sp(),
                ..Default::default()
            }],
            body: HirBlock::new(
                vec![decl, HirStmt::new(HirStmtKind::Expression(call), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        }
    }

    fn run(f: &HirFunction) -> Vec<SemanticError> {
        let program = HirProgram::new();
        let mut errors = Vec::new();
        check_function(&program, f, &mut errors);
        errors
    }

    #[test]
    fn test_closure_in_spawn_is_rejected() {
        // `spawn <closure>` — a capturing closure crossing the thread
        // boundary is rejected (E0734).
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I64,
            HirExprKind::Spawn(HirSpawn::task(Box::new(closure_expr()))),
        );
        let f = HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        assert_eq!(run(&f).len(), 1, "a spawned closure must be rejected");
    }

    #[test]
    fn test_closure_in_sync_fn_is_allowed() {
        // A capturing closure used entirely within a synchronous, non-spawn
        // context is fine.
        let f = HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(closure_expr()), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        assert!(run(&f).is_empty(), "a synchronous closure is allowed");
    }

    #[test]
    fn test_closure_in_async_fn_is_rejected() {
        // A capturing closure inside an `async` body could outlive a
        // suspension — rejected (E0734).
        let f = HirFunction {
            name: "f".into(),
            is_async: true,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(closure_expr()), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        assert_eq!(
            run(&f).len(),
            1,
            "a closure in an async fn must be rejected"
        );
    }

    /// `let g = five; g()` in an `async fn`: the local only ever holds a bare
    /// function value, so it carries no environment and nothing is refused.
    #[test]
    fn test_local_holding_a_bare_function_in_async_fn_is_allowed() {
        let f = calls_a_local_initialised_with(fn_value(), true);
        assert!(run(&f).is_empty(), "{:?}", run(&f));
    }

    /// The same local initialised with a capturing closure is refused at the
    /// closure and at the call through the local.
    #[test]
    fn test_local_holding_a_closure_in_async_fn_is_rejected() {
        let f = calls_a_local_initialised_with(closure_expr(), true);
        let errors = run(&f);
        assert!(!errors.is_empty());
        assert!(errors.iter().all(|e| e.code == ErrorCode::E0734));
    }

    /// From the front end: a lambda that captures nothing, and a named
    /// function, held in a local of an `async fn` and called before or after
    /// the suspension, are not capturing closures.
    #[test]
    fn test_non_capturing_function_values_in_async_fn_emit_no_e0734() {
        let (_hir, errors) = analyze_code_recovering(
            "use std::concurrent::Async;\n\
             fn five() : i32 { return 5; }\n\
             async fn f() : i32 {\n\
                 let g : () => i32 = () => 5;\n\
                 let h : () => i32 = five;\n\
                 await Async::sleep(1);\n\
                 return g() + h();\n\
             }\n\
             fn main() : i32 { return 0; }\n",
        );
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0734),
            "{:?}",
            errors
        );
    }

    /// From the front end: a capturing closure stored in a class field crosses
    /// `spawn` inside the object, and is refused at the operand.
    #[test]
    fn test_class_field_holding_a_closure_crossing_spawn_is_rejected() {
        let (_hir, errors) = analyze_code_recovering(
            "class FBox {\n\
                 pub(file) f : () => i32;\n\
                 constructor(f : () => i32) { self.f = f; }\n\
             }\n\
             fn apply(b : FBox) : i32 { let g = b.f; return g(); }\n\
             fn main() : i32 {\n\
                 let mut k : i32 = 3;\n\
                 let mut b : FBox = new FBox(() => k * 10);\n\
                 let mut t : Future<i32> = spawn apply(b);\n\
                 return await t - 30;\n\
             }\n",
        );
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0734),
            "{:?}",
            errors
        );
    }
}
