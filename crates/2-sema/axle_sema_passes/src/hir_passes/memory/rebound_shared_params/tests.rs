//! The entry binding of a `Shared<T>` parameter the body stores into: the count
//! operations it gives a program the real front end produced, and the rewrite
//! itself on a body built by hand.

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
use axle_hir_core::verdict::ParamRcConvention;

use axle_hir::expr::{
    Capture, CaptureMode, CaptureSource, EnvTier, HirAllocation, HirAssignExpr, HirClosure,
    HirLValue,
};
use axle_hir::program::HirParameter;
use axle_hir::stmt::{HirBlock, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

use super::*;
use crate::tests::{analyze_code_uninlined, count_stmts, user_fn};

const HARNESS: &str = "class Log { pub n : i32 = 0; }
class Node {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
fn readNew(s : Shared<Node>, log : Shared<Log>) : i32 {
    var curS = s;
    curS = share new Node(9, log);
    return curS.v;
}
fn maybeReplace(s : Shared<Node>, log : Shared<Log>, flag : bool) : i32 {
    var curS = s;
    if (flag) {
        curS = share new Node(9, log);
    }
    return curS.v;
}
fn readOnly(s : Shared<Node>) : i32 {
    return s.v;
}
fn scenario(log : Shared<Log>) : i32 {
    let s : Shared<Node> = share new Node(5, log);
    return readNew(s, log) + maybeReplace(s, log, true) + readOnly(s);
}
";

fn is_increment(kind: &HirStmtKind) -> bool {
    if let HirStmtKind::Expression(e) = kind {
        return matches!(e.kind, HirExprKind::RefcountInc { .. });
    }
    false
}

fn is_decrement(kind: &HirStmtKind) -> bool {
    if let HirStmtKind::Expression(e) = kind {
        return matches!(e.kind, HirExprKind::RefcountDec { .. });
    }
    false
}

fn increments(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, is_increment)
}

fn decrements(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, is_decrement)
}

/// **The value stored into the parameter is released, and the caller's is
/// not released twice.**
///
/// The binding takes one share of the caller's object, the store releases it,
/// and the exit releases the stored allocation: one increment, two decrements.
/// A store into the parameter slot itself has no releaser, and the body carries
/// none of the three.
#[test]
fn test_rebound_params_shared_parameter_stored_into_releases_the_stored_value() {
    let program = analyze_code_uninlined(HARNESS);
    assert_eq!(
        increments(&program, "readNew"),
        1,
        "the binding's own share"
    );
    assert_eq!(
        decrements(&program, "readNew"),
        2,
        "the share the store displaces, and the stored allocation at the exit"
    );
}

/// The store on one path only: the path that skips it releases the share the
/// binding took, the path that runs it releases the share at the store and the
/// allocation at the exit — no flag, since the binding owns a count on both.
#[test]
fn test_rebound_params_shared_parameter_stored_into_on_one_path_releases_on_both() {
    let program = analyze_code_uninlined(HARNESS);
    assert_eq!(increments(&program, "maybeReplace"), 1);
    assert_eq!(decrements(&program, "maybeReplace"), 2);
}

/// The control: a parameter the body only reads keeps no binding, takes no
/// share and releases nothing — the caller's count is the one it reads under.
#[test]
fn test_rebound_params_shared_parameter_only_read_gets_no_binding() {
    let program = analyze_code_uninlined(HARNESS);
    assert_eq!(increments(&program, "readOnly"), 0);
    assert_eq!(decrements(&program, "readOnly"), 0);
    assert!(!user_fn(&program, "readOnly")
        .locals
        .iter()
        .any(|local| local.name == "s"));
}

/// The binding's copy is a capture to `param_rc_convention`, so a rebound
/// parameter is never `Borrows` — the count operations its binding sources
/// would otherwise name a parameter codegen refuses to count.
#[test]
fn test_rebound_params_rebound_parameter_keeps_the_consumes_convention() {
    let program = analyze_code_uninlined(HARNESS);
    for function in ["readNew", "maybeReplace"] {
        assert_eq!(
            user_fn(&program, function).params[0].rc_convention,
            ParamRcConvention::Consumes,
            "{function}"
        );
    }
    assert_eq!(
        user_fn(&program, "readOnly").params[0].rc_convention,
        ParamRcConvention::Borrows,
        "the read-only twin is still lent, so the guard above is not vacuous"
    );
}

// ── the rewrite on a hand-built body ────────────────────────────────────

const SHARED: ParamId = ParamId::new(0);
const SCALAR: ParamId = ParamId::new(1);
const CLASS: TypeId = TypeId::new(1);

fn shared_ty() -> HirType {
    HirType::HeapShared(Box::new(HirType::User(CLASS)))
}

fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn statement(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
}

fn store(param: ParamId, value: HirExpr) -> HirStmt {
    statement(node(
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(param),
            value: Box::new(value),
        }),
    ))
}

fn shared_alloc() -> HirExpr {
    node(
        shared_ty(),
        HirExprKind::SharedAlloc(HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: None,
            ty: CLASS,
            args: vec![],
            strategy: Default::default(),
            unwind: Default::default(),
        }),
    )
}

fn closure_capturing(param: ParamId) -> HirExpr {
    node(
        HirType::Unit,
        HirExprKind::Closure(HirClosure {
            escape: Default::default(),
            fid: FunctionId::new(9),
            captures: vec![Capture {
                source: CaptureSource::Param(param),
                ty: shared_ty(),
                mode: CaptureMode::ByValueCopy,
                refcount_on_capture: false,
                nullability: Default::default(),
            }],
            env_tier: EnvTier::Stack,
        }),
    )
}

fn borrowed_param(id: ParamId, name: &str, ty: HirType) -> HirParameter {
    HirParameter::new(id, name.into(), ty, OwnershipKind::Borrowed, Span::dummy())
}

/// `callee(s0 : Shared<T>, s1 : i64)` storing a fresh allocation into `s0`,
/// building a closure over it, returning it, and storing a number into `s1`.
fn rewritten_callee() -> HirFunction {
    let callee = HirFunction {
        id: FunctionId::new(0),
        name: "callee".into(),
        params: vec![
            borrowed_param(SHARED, "s0", shared_ty()),
            borrowed_param(SCALAR, "s1", HirType::I64),
        ],
        return_type: shared_ty(),
        body: HirBlock::new(
            vec![
                store(SHARED, shared_alloc()),
                statement(closure_capturing(SHARED)),
                store(SCALAR, node(HirType::I64, HirExprKind::IntLiteral(1))),
                HirStmt::new(
                    HirStmtKind::Return(Some(node(shared_ty(), HirExprKind::Param(SHARED)))),
                    Span::dummy(),
                ),
            ],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut program = HirProgram::new();
    program.push_function(callee);
    run(&mut program);
    program.functions.remove(0)
}

/// Every naming of one parameter, read or stored.
#[derive(Default)]
struct Namings {
    reads: usize,
    stores: usize,
    captures: usize,
}

impl Namings {
    fn of(param: ParamId, body: &HirBlock) -> Self {
        struct Walk {
            param: ParamId,
            seen: Namings,
        }
        impl HirVisit for Walk {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if matches!(expr.kind, HirExprKind::Param(p) if p == self.param) {
                    self.seen.reads += 1;
                }
                walk_hir_expr(self, expr);
            }
            fn visit_lvalue(&mut self, lvalue: &HirLValue) {
                if matches!(lvalue, HirLValue::Param(p) if *p == self.param) {
                    self.seen.stores += 1;
                }
                walk_hir_lvalue(self, lvalue);
            }
            fn visit_capture_source(&mut self, source: &CaptureSource) {
                if matches!(source, CaptureSource::Param(p) if *p == self.param) {
                    self.seen.captures += 1;
                }
            }
        }
        let mut walk = Walk {
            param,
            seen: Namings::default(),
        };
        walk.visit_block(body);
        walk.seen
    }
}

/// The binding is declared first, initialised from the parameter, and is the
/// parameter's only naming left: the store, the closure and the return all
/// name the binding.
#[test]
fn test_rebound_params_moves_every_naming_of_a_stored_shared_parameter_onto_its_binding() {
    let f = rewritten_callee();
    let HirStmtKind::VariableDecl(binding) = &f.body.stmts[0].kind else {
        panic!("the binding is declared first: {:?}", f.body.stmts[0].kind);
    };
    assert!(matches!(
        binding.init.as_ref().map(|init| &init.kind),
        Some(HirExprKind::Param(p)) if *p == SHARED
    ));
    assert_eq!(
        binding.name, "s0",
        "the binding answers to the parameter's name"
    );
    assert!(f.locals.iter().any(|l| l.id == binding.local));

    let namings = Namings::of(SHARED, &f.body);
    assert_eq!(namings.reads, 1, "the initialiser is the one reading left");
    assert_eq!(namings.stores, 0);
    assert_eq!(namings.captures, 0, "the closure captures the stored value");
}

/// A parameter of a type with no count keeps its stores: its value owns
/// nothing a binding could release.
#[test]
fn test_rebound_params_leaves_a_stored_scalar_parameter_alone() {
    let f = rewritten_callee();
    assert_eq!(Namings::of(SCALAR, &f.body).stores, 1);
    assert_eq!(
        f.locals.len(),
        1,
        "one binding, for the `Shared<T>` parameter"
    );
}
