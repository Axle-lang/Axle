//! Concurrency restriction on capturing closures (**E0734**).
//!
//! A capturing closure ([`HirExprKind::Closure`]) owns an environment allocated
//! in, and released by, its creating frame. Crossing a `spawn` (a thread reads it
//! past the frame) or living inside an `async` body (the coroutine suspends across
//! the environment's scope-exit teardown) could leave it dangling, so any function
//! value that may carry an environment is refused inside a `spawn` subtree or an
//! `async` body.
//!
//! A value carries none when it is a bare `FnValue` (a named function, or a
//! lambda capturing nothing, hoisted to one) or a local every write of which
//! stores such a value. Anything else of a function type may: a literal
//! `Closure`, a parameter, a call result, a field read, a local written from them.
//!
//! A launch hands its operands over whole, so a class, struct, tuple or array
//! operand holding a function value anywhere inside is refused too.
//!
//! Read-only. The per-lambda capture-set restrictions (E0700 / E0731 / E0733) are
//! enforced at lambda lowering; this pass owns only the concurrency gate.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, HirSpawn};
use axle_hir::pretty;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::type_reach::TypeReach;
use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Run the capturing-closure concurrency check on every user function.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        check_function(program, f, BodyFrame::of(f), errors);
    });
}

/// Whether `f`, a plain function, would be refused were it an `async fn`: asked
/// before a machine is cut out of its body.
pub(crate) fn refuses_as_async(program: &HirProgram, f: &HirFunction) -> bool {
    let mut errors = Vec::new();
    check_function(program, f, BodyFrame::Suspends, &mut errors);
    !errors.is_empty()
}

/// What the frame a body runs on does at a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyFrame {
    /// The body is left and resumed: an environment in it may be live across
    /// the suspension.
    Suspends,
    /// The body stays on its stack, and so does what it built there.
    KeepsItsStack,
}

impl BodyFrame {
    /// The frame `f` is declared to run on.
    fn of(f: &HirFunction) -> Self {
        match f.is_async {
            true => Self::Suspends,
            false => Self::KeepsItsStack,
        }
    }
}

fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    frame: BodyFrame,
    errors: &mut Vec<SemanticError>,
) {
    let env_free_locals = env_free_locals(f);
    let mut walk = ClosureConcurrencyWalk {
        program,
        env_free_locals: &env_free_locals,
        frame,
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

impl StoredValue {
    /// What a write of `value` stores.
    fn of(value: &HirExpr) -> Self {
        if let HirExprKind::FnValue(_) = value.kind {
            return Self::BareFunction;
        }
        if let HirExprKind::Local(id) = value.kind {
            return Self::CopyOf(id);
        }
        Self::MayCarryEnvironment
    }
}

/// Every write into a local, and which locals a `let` declares; a local bound
/// otherwise (a `for … of` element, a pattern) has unseen writes and is never
/// counted environment-free.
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
                    .push(StoredValue::of(init));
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
                    .push(StoredValue::of(&a.value));
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The function-typed locals that never hold an environment: `let`-declared and
/// only written a bare function value or another such local. A greatest fixpoint,
/// so a cycle of copies with no other source stays free, correctly.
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
        // `retain` cannot read the set it shrinks: judge against the previous round.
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
    frame: BodyFrame,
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

    /// Refuse each launch operand holding a function value inside an aggregate;
    /// a function-typed operand itself is the expression rule's.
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
            // Walking `spawn.call` covers the whole subtree that crosses the thread boundary.
            self.spawn_depth += 1;
            self.refuse_aggregate_operands(spawn);
            self.visit_expr(&spawn.call);
            self.spawn_depth -= 1;
            return;
        }
        let leaves_its_frame = self.frame == BodyFrame::Suspends || self.spawn_depth > 0;
        if leaves_its_frame && self.carries_environment(expr) {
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
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::{FnAbi, HirType};

    use axle_hir::expr::{
        Capture, CaptureMode, CaptureSource, EnvTier, HirCallExpr, HirCallTarget, HirClosure,
        HirExpr, HirExprKind, HirSpawn,
    };
    use axle_hir::program::{HirFunction, HirLocal};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn fn_type() -> HirType {
        HirType::Function(axle_hir_core::ty::FunctionSig {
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
        check_function(&program, f, BodyFrame::of(f), &mut errors);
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
                 var k : i32 = 3;\n\
                 var b : FBox = new FBox(() => k * 10);\n\
                 var t : Future<i32> = spawn apply(b);\n\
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

/// Source-level refusals of capturing closures at a launch or in an `async`
/// body, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const CAPTURING_LAMBDA_SPAWNED: &str = r#"
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    var k : i32 = 3;
    let t : Future<i32> = spawn run(() => k * 10);
    return await t - 30;
}
"#;

    /// The closure is created outside the launch and only reaches it through a
    /// local, so the environment is still the one the launch would carry.
    const CAPTURING_LOCAL_SPAWNED: &str = r#"
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    var k : i32 = 3;
    let g : () => i32 = () => k * 10;
    let t : Future<i32> = spawn run(g);
    return await t - 30;
}
"#;

    const BARE_FUNCTION_LOCAL_SPAWNED: &str = r#"
fn five() : i32 { return 5; }
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    let g : () => i32 = five;
    let t : Future<i32> = spawn run(g);
    return await t - 5;
}
"#;

    const CAPTURING_LOCAL_IN_ASYNC_BODY: &str = r#"
use std::concurrent::Async;
async fn f() : i32 {
    let k : i32 = 3;
    let g : () => i32 = () => k;
    await Async::sleep(1);
    return 0;
}
fn main() : i32 { return 0; }
"#;

    #[test]
    fn test_closure_capture_capturing_lambda_passed_into_spawn_is_e0734() {
        assert_eq!(refusals(CAPTURING_LAMBDA_SPAWNED), vec![ErrorCode::E0734]);
    }

    #[test]
    fn test_closure_capture_capturing_local_passed_into_spawn_is_e0734() {
        assert_eq!(refusals(CAPTURING_LOCAL_SPAWNED), vec![ErrorCode::E0734]);
    }

    #[test]
    fn test_closure_capture_bare_function_local_passed_into_spawn_is_accepted() {
        assert!(
            accepts(BARE_FUNCTION_LOCAL_SPAWNED),
            "{:?}",
            refusals(BARE_FUNCTION_LOCAL_SPAWNED)
        );
    }

    #[test]
    fn test_closure_capture_capturing_local_in_async_body_is_e0734() {
        assert_eq!(
            refusals(CAPTURING_LOCAL_IN_ASYNC_BODY),
            vec![ErrorCode::E0734]
        );
    }

    /// A parameter may hold a capturing closure its caller built, so launching it
    /// is refused like a closure built here.
    #[test]
    fn test_closure_capture_parameter_passed_into_spawn_is_e0734() {
        const PARAMETER_SPAWNED: &str = r#"
fn run(f : () => i32) : i32 { return f(); }
fn outer(g : () => i32) : i32 {
    let t : Future<i32> = spawn run(g);
    return await t;
}
fn main() : i32 { return 0; }
"#;
        let codes = refusals(PARAMETER_SPAWNED);
        assert!(codes.contains(&ErrorCode::E0734), "{codes:?}");
    }

    /// A lambda that captures nothing is hoisted to a bare function value, so it
    /// carries no environment and may be launched.
    #[test]
    fn test_closure_capture_non_capturing_lambda_passed_into_spawn_is_accepted() {
        const NON_CAPTURING_LAMBDA_SPAWNED: &str = r#"
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    let t : Future<i32> = spawn run(() => 5);
    return await t - 5;
}
"#;
        assert!(
            accepts(NON_CAPTURING_LAMBDA_SPAWNED),
            "{:?}",
            refusals(NON_CAPTURING_LAMBDA_SPAWNED)
        );
    }

    /// A local first holding a bare function and then a capturing closure carries
    /// the environment at the launch: every write counts, not only the first.
    #[test]
    fn test_closure_capture_local_reassigned_to_a_closure_passed_into_spawn_is_e0734() {
        const REASSIGNED_TO_CLOSURE: &str = r#"
fn five() : i32 { return 5; }
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    var k : i32 = 3;
    var g : () => i32 = five;
    g = () => k * 10;
    let t : Future<i32> = spawn run(g);
    return await t - 30;
}
"#;
        let codes = refusals(REASSIGNED_TO_CLOSURE);
        assert!(codes.contains(&ErrorCode::E0734), "{codes:?}");
    }

    /// A copy of a capturing closure through a second local is the same
    /// environment, so the copy is refused at the launch.
    #[test]
    fn test_closure_capture_copy_of_a_capturing_closure_passed_into_spawn_is_e0734() {
        const COPY_OF_CLOSURE: &str = r#"
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    var k : i32 = 3;
    let g : () => i32 = () => k * 10;
    let h : () => i32 = g;
    let t : Future<i32> = spawn run(h);
    return await t - 30;
}
"#;
        let codes = refusals(COPY_OF_CLOSURE);
        assert!(codes.contains(&ErrorCode::E0734), "{codes:?}");
    }

    /// The twin of the copy above with a bare function at the root: a copy of a
    /// bare function carries no environment and is launched freely.
    #[test]
    fn test_closure_capture_copy_of_a_bare_function_passed_into_spawn_is_accepted() {
        const COPY_OF_BARE_FUNCTION: &str = r#"
fn five() : i32 { return 5; }
fn run(f : () => i32) : i32 { return f(); }
fn main() : i32 {
    let g : () => i32 = five;
    let h : () => i32 = g;
    let t : Future<i32> = spawn run(h);
    return await t - 5;
}
"#;
        assert!(
            accepts(COPY_OF_BARE_FUNCTION),
            "{:?}",
            refusals(COPY_OF_BARE_FUNCTION)
        );
    }

    /// A capturing closure used as an argument inside an `async` body is refused
    /// even though it never leaves the frame: it may be live across the suspension.
    #[test]
    fn test_closure_capture_closure_argument_inside_an_async_body_is_e0734() {
        const CLOSURE_ARGUMENT_IN_ASYNC: &str = r#"
use std::concurrent::Async;
fn apply(f : () => i32) : i32 { return f(); }
async fn f() : i32 {
    let k : i32 = 3;
    let r : i32 = apply(() => k);
    await Async::sleep(1);
    return r;
}
fn main() : i32 { return 0; }
"#;
        let codes = refusals(CLOSURE_ARGUMENT_IN_ASYNC);
        assert!(codes.contains(&ErrorCode::E0734), "{codes:?}");
    }
}
