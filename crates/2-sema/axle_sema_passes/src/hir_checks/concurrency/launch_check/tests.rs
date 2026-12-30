//! Tests for the launch checks.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::*;
use crate::error::ErrorCode;
use crate::tests::{analyze_code_recovering, refusals};

fn sp() -> Span {
    Span::new(0, 1)
}

fn codes(errors: &[SemanticError]) -> Vec<ErrorCode> {
    errors.iter().map(|e| e.code).collect()
}

/// Build a `caller` fn whose body spawns a call returning `ret_ty`.
fn spawn_returning(ret_ty: HirType) -> HirProgram {
    use axle_hir::expr::{HirCallExpr, HirCallTarget};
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
fn test_launch_check_spawn_scalar_return_is_clean() {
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
fn test_launch_check_spawn_char_return_is_clean() {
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
fn test_launch_check_spawn_range_return_emits_e0729() {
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
fn test_launch_check_future_handed_to_a_launch_emits_e0729() {
    let (_hir, errors) = analyze_code_recovering(
        "fn id(i : i32) : i32 { return i; }\n\
         fn waiter(f : Future<i32>) : i32 { return await f; }\n\
         class Holder {\n\
             pub(file) f : Future<i32>;\n\
             pub(file) ready : i32;\n\
             Holder() { self.ready = 0; }\n\
         }\n\
         fn reads(h : Shared<Holder>) : i32 { return h.ready; }\n\
         fn main() : i32 {\n\
             var f : Future<i32> = spawn id(1);\n\
             let g : Future<i32> = spawn waiter(f);\n\
             var h : Shared<Holder> = share new Holder();\n\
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
    use axle_hir_core::verdict::SpawnRuntime;

    use axle_hir::expr::{HirCallExpr, HirCallTarget};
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
fn test_launch_check_thread_entry_range_result_is_clean() {
    let p = thread_launching(HirType::Range(Box::new(HirType::I32)));
    let mut errors = Vec::new();
    check(&p, &mut errors);
    assert!(
        !errors.iter().any(|e| e.code == ErrorCode::E0729),
        "a discarded synchronous result crosses no slot: {:?}",
        codes(&errors)
    );
}

/// The handle returned from `start` is awaited after `start` is gone, while
/// the task still reads a field of the argument `start` kept.
const TASK_BORROWING_A_KEPT_LOCAL_RETURNED: &str = r#"
class Node {
pub(file) v : i32;
Node(v : i32) {
    self.v = v;
}
}
class Holder {
pub(file) n : Node;
Holder(own n : Node) {
    self.n = n;
}
}
fn makeHolder(v : i32) : Holder {
return new Holder(new Node(v));
}
fn child(h : Holder) : Node {
return h.n;
}
fn start() : Future<Node> {
let h : Holder = makeHolder(7);
return spawn child(h);
}
fn main() : i32 {
let n : Node = await start();
return n.v - 7;
}
"#;

#[test]
fn test_launch_check_task_returned_while_borrowing_a_kept_local_is_e0769() {
    assert_eq!(
        refusals(TASK_BORROWING_A_KEPT_LOCAL_RETURNED),
        vec![ErrorCode::E0769]
    );
}

/// A target that declares the parameter `own` releases it: the frame lends nothing,
/// whether the handle is returned at once, through a name, or never read.
#[test]
fn test_launch_check_task_that_owns_its_argument_may_outlive_the_frame() {
    let bodies = [
        "return spawn take(own n);",
        "let task = spawn take(own n); return task;",
        "let task = spawn take(own n); return spawn take(new Node(1));",
    ];
    for body in bodies {
        let source = format!(
            "class Node {{ pub v : i32; Node(v : i32) {{ self.v = v; }} }}
fn take(own n : Node) : i32 {{ return n.v; }}
fn start() : Future<i32> {{ let n = new Node(3); {body} }}
fn main() : i32 {{ return await start(); }}
"
        );
        assert!(refusals(&source).is_empty(), "{body}");
    }
}

/// Nothing releases an `own` parameter a task borrows, whether or not a raise ahead of
/// the launch gave the parameter a name of its own.
#[test]
fn test_launch_check_task_borrowing_an_own_parameter_may_outlive_the_frame() {
    for before in ["", "let k = number();"] {
        let source = format!(
            "class Node {{ pub v : i32; Node(v : i32) {{ self.v = v; }} }}
class Holder {{ pub n : Node; Holder(own n : Node) {{ self.n = n; }} }}
@inline(never)
fn number() : i32 !Exception {{ return 3; }}
fn part(h : Holder) : Node {{ return h.n; }}
fn start(own h : Holder) : Future<Node> !Exception {{ {before} return spawn part(h); }}
"
        );
        assert!(refusals(&source).is_empty(), "{before}");
    }
}

/// A handle a function returns names a row of the table that minted it, so the
/// task that runs the function cannot answer with it.
#[test]
fn test_launch_check_spawn_of_a_function_returning_a_future_emits_e0729() {
    let refused = refusals(
        "fn work() : i32 { return 1; }\n\
         fn start() : Future<i32> { return spawn work(); }\n\
         fn main() : i32 { let f = spawn start(); return 0; }\n",
    );
    assert_eq!(refused, vec![ErrorCode::E0729]);
}
