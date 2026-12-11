//! The seeding tours against hand-built programs and real front-end samples.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::HirType;
use axle_interval::Interval;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use super::plan::SeedingPlan;
use super::tours::run;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::tests::analyze_code;

fn sp() -> Span {
    Span::new(0, 1)
}

/// A free function `name` with one `i64` parameter and an empty body.
fn free_fn_one_i64_param(id: u32, name: &str) -> HirFunction {
    HirFunction {
        id: FunctionId::new(id),
        name: name.into(),
        params: vec![HirParameter::new(
            ParamId::new(0),
            "n".into(),
            HirType::I64,
            OwnershipKind::Borrowed,
            sp(),
        )],
        return_type: HirType::I64,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    }
}

/// A `main` that calls `callee(arg)` once, where `arg` is `arg_id`-noded.
fn main_calling(callee: u32, arg: HirExpr) -> HirFunction {
    let call = HirExpr::new(
        HirNodeId::new(500),
        sp(),
        HirType::I64,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(callee)),
            args: vec![arg],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    HirFunction {
        id: FunctionId::new(0),
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    }
}

fn int_lit(id: u32, n: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(id),
        sp(),
        HirType::I64,
        HirExprKind::IntLiteral(n),
    )
}

/// A single non-negative-literal call site seeds the parameter with the
/// literal's singleton interval.
#[test]
fn test_param_seeds_nonneg_literal_site_seeds_the_param() {
    let mut p = HirProgram::new();
    p.push_function(main_calling(1, int_lit(600, 42)));
    p.push_function(free_fn_one_i64_param(1, "helper"));
    let seeds = SeedingPlan::of(&p).param_seeds(&p, &EnumeratedCalls::build(&p));
    let helper = seeds
        .get(&FunctionId::new(1))
        .expect("helper's param must be seeded from its one non-negative site");
    assert_eq!(
        helper.get(&ParamId::new(0)).copied(),
        Some(Interval::constant(42))
    );
}

/// A negative-literal site leaves the parameter unseeded — the soundness
/// floor a wrong `udiv` would violate.
#[test]
fn test_param_seeds_negative_literal_site_leaves_param_unseeded() {
    let mut p = HirProgram::new();
    p.push_function(main_calling(1, int_lit(600, -7)));
    p.push_function(free_fn_one_i64_param(1, "helper"));
    let seeds = SeedingPlan::of(&p).param_seeds(&p, &EnumeratedCalls::build(&p));
    assert!(
        !seeds.contains_key(&FunctionId::new(1)),
        "a negative argument must not seed the parameter"
    );
}

/// An address-taken function is never seeded, even when its one visible
/// direct call passes a non-negative argument — an invisible indirect
/// caller could pass a negative.
#[test]
fn test_param_seeds_address_taken_function_is_not_seeded() {
    let mut p = HirProgram::new();
    p.push_function(main_calling(1, int_lit(600, 42)));
    p.push_function(free_fn_one_i64_param(1, "helper"));
    p.address_taken.insert(FunctionId::new(1));
    let seeds = SeedingPlan::of(&p).param_seeds(&p, &EnumeratedCalls::build(&p));
    assert!(
        !seeds.contains_key(&FunctionId::new(1)),
        "an address-taken function must not be seeded"
    );
}

/// A function with no visible call site is not seeded — nothing proves its
/// parameter, and it may be an entry reached by an unmodelled edge.
#[test]
fn test_param_seeds_uncalled_function_is_not_seeded() {
    let mut p = HirProgram::new();
    // main calls nobody (arg-less body via a bare literal statement).
    p.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });
    p.push_function(free_fn_one_i64_param(1, "helper"));
    let seeds = SeedingPlan::of(&p).param_seeds(&p, &EnumeratedCalls::build(&p));
    assert!(!seeds.contains_key(&FunctionId::new(1)));
}

/// Two sites join to the covering interval — the parameter's seed is the
/// hull of both proven arguments.
#[test]
fn test_param_seeds_two_sites_join_the_intervals() {
    let mut p = HirProgram::new();
    // Two calls to helper: one passing 10, one passing 40.
    let call_a = HirExpr::new(
        HirNodeId::new(500),
        sp(),
        HirType::I64,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![int_lit(600, 10)],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let call_b = HirExpr::new(
        HirNodeId::new(501),
        sp(),
        HirType::I64,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![int_lit(601, 40)],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    p.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(call_a), sp()),
                HirStmt::new(HirStmtKind::Expression(call_b), sp()),
            ],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    p.push_function(free_fn_one_i64_param(1, "helper"));
    let seeds = SeedingPlan::of(&p).param_seeds(&p, &EnumeratedCalls::build(&p));
    assert_eq!(
        seeds
            .get(&FunctionId::new(1))
            .and_then(|m| m.get(&ParamId::new(0)))
            .copied(),
        Some(Interval::range(10, 40))
    );
}

/// **The guard on the tour loop.** A fact must travel more than one call
/// hop: `main → concoct → brew → stir` threads a proven-non-negative value
/// down three levels, and only the deepest `%` says whether the loop ran
/// more than once. With a single tour `stir`'s divisor operands stay
/// unproven and it keeps a signed `srem` with both its guards.
///
/// Reddens on a budget of one, on a convergence test that stops before the
/// facts stop growing, and on a `FactCounts` that cannot see a tour's growth.
#[test]
fn test_run_carries_a_proven_argument_three_call_hops_deep() {
    const SRC: &str = r#"
fn stir(v : i64) : i64 {
return v % 7;
}

fn brew(v : i64) : i64 {
return stir(v / 3);
}

fn concoct(v : i64) : i64 {
return brew(v);
}

fn main() : void {
Console::println(concoct(50));
}
"#;
    let program = analyze_code(SRC).expect("the chain must lower cleanly");
    // `stir` is trivial, so `inline_trivial` folds it into `brew`: the `%`
    // that reaches codegen is the one in `brew`'s body, two hops from the
    // literal `main` passes. Its dividend is `brew`'s parameter, which no
    // intraprocedural reading bounds — only a second seeding tour does.
    let brew = program
        .functions
        .iter()
        .find(|f| f.name == "brew" || f.name.ends_with("brew"))
        .expect("`brew` must be lowered");
    let modulo = find_mod(&brew.body).expect("`brew`'s body carries the folded `%`");
    assert!(
        program.nonneg_values.contains_key(&modulo),
        "the seed must travel past the first call hop to reach `brew`"
    );
}

/// The `HirNodeId` of the first `Mod` dividend in `body`, or `None`.
#[cfg(test)]
fn find_mod(body: &axle_hir::stmt::HirBlock) -> Option<HirNodeId> {
    struct ModDividendFinder(Option<HirNodeId>);
    impl HirVisit for ModDividendFinder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if self.0.is_none() {
                if let HirExprKind::ArithBinary(b) = &e.kind {
                    if matches!(b.op, ArithOp::Mod) {
                        self.0 = Some(b.lhs.id);
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut finder = ModDividendFinder(None);
    walk_hir_block(&mut finder, body);
    finder.0
}

/// A library compilation (no `main`) seeds nothing — external callers are
/// invisible, so `run` bails before computing seeds.
#[test]
fn test_run_library_without_main_seeds_nothing() {
    let mut p = HirProgram::new();
    p.push_function(free_fn_one_i64_param(0, "helper"));
    run(&mut p);
    assert!(p.nonneg_values.is_empty());
}
