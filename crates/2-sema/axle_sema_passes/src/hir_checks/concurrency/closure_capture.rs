//! Concurrency restriction on capturing closures (**E0734**).
//!
//! A capturing closure ([`HirExprKind::Closure`]) owns an environment allocated
//! in, and released by, its creating frame. A task that reads it past that frame
//! would find it dangling, so any function value that may carry an environment is
//! refused inside a `spawn` subtree. A body that holds one is accepted, and keeps
//! its stack ([`holds_an_environment`]): a machine would be left and resumed
//! around the environment's teardown.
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
use axle_hir::query::Probe;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::type_reach::TypeReach;
use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Refuse every function value a launch may carry an environment through.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        check_function(program, f, errors);
    });
}

/// Whether `f`'s body holds a function value that may carry an environment.
pub(crate) fn holds_an_environment(f: &HirFunction) -> bool {
    let values = FunctionValues::of(f);
    f.body
        .any_expr(|expr| Probe::found_when(values.may_carry_environment(expr)))
}

fn check_function(program: &HirProgram, f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let mut walk = LaunchedClosures {
        program,
        values: FunctionValues::of(f),
        launches_open: 0,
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

/// What one body's function values carry.
struct FunctionValues {
    /// The locals that never hold an environment.
    env_free_locals: HashSet<LocalId>,
}

impl FunctionValues {
    fn of(f: &HirFunction) -> Self {
        Self {
            env_free_locals: env_free_locals(f),
        }
    }

    /// Whether `expr` is a function value that may carry a captured environment;
    /// the module doc names the ones that do not.
    fn may_carry_environment(&self, expr: &HirExpr) -> bool {
        let env_free = match &expr.kind {
            HirExprKind::FnValue(_) => true,
            HirExprKind::Local(id) => self.env_free_locals.contains(id),
            _ => false,
        };
        matches!(expr.ty, HirType::Function(_)) && !env_free
    }
}

struct LaunchedClosures<'a> {
    program: &'a HirProgram,
    values: FunctionValues,
    /// How many `spawn` subtrees enclose the node being visited.
    launches_open: u32,
    errors: &'a mut Vec<SemanticError>,
}

impl LaunchedClosures<'_> {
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

impl HirVisit for LaunchedClosures<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            self.launches_open += 1;
            self.refuse_aggregate_operands(spawn);
            self.visit_expr(&spawn.call);
            self.launches_open -= 1;
            return;
        }
        if self.launches_open > 0 && self.values.may_carry_environment(expr) {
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

    /// A function whose body is `let g = <init>; g()`.
    fn calls_a_local_initialised_with(init: HirExpr) -> HirFunction {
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

    /// The local only ever holds a bare function, so a machine may be cut from
    /// the body.
    #[test]
    fn test_holds_an_environment_local_holding_a_bare_function_does_not() {
        assert!(!holds_an_environment(&calls_a_local_initialised_with(
            fn_value()
        )));
    }

    #[test]
    fn test_holds_an_environment_local_holding_a_closure_does() {
        assert!(holds_an_environment(&calls_a_local_initialised_with(
            closure_expr()
        )));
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

/// Source-level refusals of capturing closures at a launch, through the real
/// front end.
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
}
