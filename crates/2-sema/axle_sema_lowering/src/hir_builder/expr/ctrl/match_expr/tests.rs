//! Unit tests of the `match_expr` module.

use axle_hir_core::ids::{GlobalId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::pattern::Pattern as AstPattern;
use axle_ast::statement::{Block, Statement, StatementKind};
use axle_ast::NodeId;
use axle_hir::program::{HirConstValue, HirGlobal, HirTypeDef};

use super::exhaustive::pattern_is_irrefutable;
use super::*;
use crate::tests::raised_codes;

fn sp() -> Span {
    Span::new(0, 1)
}

fn int(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

#[test]
fn match_with_one_arm_takes_that_arm_type() {
    let mut ctx = LowerCtx::new();
    let scrut = int(1);
    let arm = MatchArm {
        pattern: AstPattern::Wildcard,
        guard: None,
        body: int(42),
        span: sp(),
    };
    let e = check(&mut ctx, &scrut, &[arm], sp());
    assert_eq!(e.ty, HirType::I32);
    let HirExprKind::Match(m) = e.kind else {
        panic!();
    };
    assert_eq!(m.arms.len(), 1);
}

/// `{}` — an empty arm body. It yields, and what it yields is unit.
fn empty_arm(on: i128) -> MatchArm {
    MatchArm {
        pattern: AstPattern::Literal(int(on)),
        guard: None,
        body: Expression::new(
            ExpressionKind::Block(Block {
                statements: vec![],
                span: sp(),
            }),
            sp(),
            NodeId::new(0),
        ),
        span: sp(),
    }
}

#[test]
fn match_with_a_value_less_arm_yields_nothing() {
    // The shape every statement-position match has: one arm whose body ends
    // in an expression, beside one that is empty. Typed off the first arm
    // the match claims that arm's type, and the empty arm then reaches the
    // same result slot with the unit value — a slot receiving a value of
    // another width.
    let mut ctx = LowerCtx::new();
    let scrut = int(1);
    let valued = MatchArm {
        pattern: AstPattern::Literal(int(1)),
        guard: None,
        body: int(42),
        span: sp(),
    };
    let e = check(&mut ctx, &scrut, &[valued, empty_arm(2)], sp());
    assert_eq!(
        e.ty,
        HirType::Unit,
        "a match with an empty arm yields nothing"
    );
}

/// `{ <statement> }` as the body of the arm that matches `on`.
fn arm_of_one(on: i128, statement: StatementKind) -> MatchArm {
    let block = Block {
        statements: vec![Statement::new(statement, sp(), NodeId::new(0))],
        span: sp(),
    };
    MatchArm {
        pattern: AstPattern::Literal(int(on)),
        guard: None,
        body: Expression::new(ExpressionKind::Block(block), sp(), NodeId::new(0)),
        span: sp(),
    }
}

/// `{ return 42; }` — an arm that exits. Its body reads `Unit` because a
/// block that exits has no value to be typed by.
fn returning_arm(on: i128) -> MatchArm {
    arm_of_one(on, StatementKind::Return(Some(int(42))))
}

/// An arm that jumps to the loop around the match hands it no value either.
#[test]
fn test_match_type_is_not_taken_from_an_arm_that_jumps_away() {
    for jump in [StatementKind::Break, StatementKind::Continue] {
        let mut ctx = LowerCtx::new();
        let arms = [arm_of_one(1, jump), yielding_arm(7)];
        let e = check(&mut ctx, &int(1), &arms, sp());
        assert_eq!(e.ty, HirType::I32);
    }
}

/// The catch-all, written last so no arm sits behind an irrefutable one.
fn yielding_arm(v: i128) -> MatchArm {
    MatchArm {
        pattern: AstPattern::Wildcard,
        guard: None,
        body: int(v),
        span: sp(),
    }
}

/// A diverging arm contributes no type — the usual `never` rule. Written
/// **first**, so a rule that reads the first arm picks its `Unit` and the
/// match stops yielding: the tail-expression router then declines to route
/// the value and the function runs off its own end, which is undefined
/// behaviour and not local to it.
#[test]
fn test_match_type_comes_from_the_arm_that_yields_not_the_one_that_exits() {
    let mut ctx = LowerCtx::new();
    let e = check(
        &mut ctx,
        &int(1),
        &[returning_arm(0), yielding_arm(22)],
        sp(),
    );
    assert_eq!(
        e.ty,
        HirType::I32,
        "the yielding arm decides, whichever position it is written in"
    );
}

/// The other half: every arm exits, so the match really does yield
/// nothing and `Unit` is the answer. Without it the rule above would be
/// "skip diverging arms" with no floor, and a match of only such arms
/// would fall through to a type nobody stated.
#[test]
fn test_match_of_only_exiting_arms_is_unit() {
    let mut ctx = LowerCtx::new();
    let e = check(
        &mut ctx,
        &int(1),
        &[returning_arm(0), returning_arm(1)],
        sp(),
    );
    assert_eq!(e.ty, HirType::Unit);
}

/// A diverging arm is exempt from the arm-compatibility check for the same
/// reason it does not decide the type: it reaches the slot on no path.
/// Measured against the yielding arm's `i32`, its `Unit` would be a
/// mismatch reported on correct code — so the check is run over three arms
/// with the exiting one in the middle, where a positional rule would miss
/// it.
#[test]
fn test_an_exiting_arm_is_not_measured_against_the_yielding_one() {
    let mut ctx = LowerCtx::new();
    let e = check(
        &mut ctx,
        &int(1),
        &[returning_arm(0), yielding_arm(22)],
        sp(),
    );
    assert_eq!(e.ty, HirType::I32);
    assert!(
        !ctx.errors.iter().any(|e| e.message.contains("match arm")),
        "an arm that exits is compatible with anything: {:?}",
        ctx.errors
    );
}

#[test]
fn match_with_zero_arms_defaults_to_unit() {
    let mut ctx = LowerCtx::new();
    let e = check(&mut ctx, &int(1), &[], sp());
    assert_eq!(e.ty, HirType::Unit);
}

#[test]
fn converts_wildcard_and_binding() {
    let mut ctx = LowerCtx::new();
    let p = convert_pattern(&mut ctx, &AstPattern::Wildcard, &HirType::I32, sp());
    assert!(matches!(p, HirPattern::Wildcard));
    // Binding allocates a LocalId and registers a HirLocal.
    let before = ctx.fn_ctx.current_locals.len();
    let pat = convert_pattern(
        &mut ctx,
        &AstPattern::Binding("x".into()),
        &HirType::I32,
        sp(),
    );
    assert!(matches!(pat, HirPattern::Binding(_)));
    assert_eq!(ctx.fn_ctx.current_locals.len(), before + 1);
}

#[test]
fn converts_int_bool_char_literal_patterns() {
    let mut ctx = LowerCtx::new();
    let sp0 = Span::new(0, 1);
    let e = |k| Expression::new(k, sp0, NodeId::new(0));
    let p = convert_pattern(
        &mut ctx,
        &AstPattern::Literal(e(ExpressionKind::IntLiteral(42))),
        &HirType::I32,
        sp0,
    );
    assert!(matches!(p, HirPattern::IntLiteral(42)));
    let p = convert_pattern(
        &mut ctx,
        &AstPattern::Literal(e(ExpressionKind::BoolLiteral(true))),
        &HirType::Bool,
        sp0,
    );
    assert!(matches!(p, HirPattern::BoolLiteral(true)));
    let p = convert_pattern(
        &mut ctx,
        &AstPattern::Literal(e(ExpressionKind::CharLiteral('x'))),
        &HirType::Char,
        sp0,
    );
    assert!(matches!(p, HirPattern::CharLiteral('x')));
}

#[test]
fn unsupported_patterns_surface_clearly() {
    let mut ctx = LowerCtx::new();
    // Variant patterns are not lowered. Pin the contract:
    // every unimplemented pattern shape must land as
    // `HirPattern::Unsupported(_)` rather than panic, so the
    // diagnostic surfaces cleanly through the match check.
    let variant = AstPattern::Variant {
        name: "Some".into(),
        bindings: vec!["v".into()],
    };
    match convert_pattern(&mut ctx, &variant, &HirType::I32, sp()) {
        HirPattern::Unsupported(msg) => assert!(msg.contains("variant")),
        other => panic!("expected Unsupported, got {:?}", other),
    }
}

#[test]
fn or_pattern_lowers_to_or_branches() {
    let mut ctx = LowerCtx::new();
    let pat = AstPattern::Or(vec![
        AstPattern::Literal(int(1)),
        AstPattern::Literal(int(2)),
    ]);
    match convert_pattern(&mut ctx, &pat, &HirType::I32, sp()) {
        HirPattern::Or(branches) => {
            assert_eq!(branches.len(), 2);
            assert!(matches!(branches[0], HirPattern::IntLiteral(1)));
            assert!(matches!(branches[1], HirPattern::IntLiteral(2)));
        }
        other => panic!("expected Or, got {:?}", other),
    }
}

#[test]
fn or_pattern_with_wildcard_branch_is_irrefutable() {
    // `1 | _` must be recognised as total: the descent into the
    // `Or` finds the wildcard branch, so the helper returns true
    // even though `matches_any` (root-only) does not.
    let total = HirPattern::Or(vec![HirPattern::IntLiteral(1), HirPattern::Wildcard]);
    assert!(pattern_is_irrefutable(&total, &HirType::I32));
    // A guarded total arm still covers everything, so `match x { 1 | _ => … }`
    // is exhaustive (no `match_not_exhaustive` over-report).
    let arm = HirMatchArm {
        pattern: total,
        guard: None,
        body: HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        ),
        span: sp(),
    };
    assert!(is_match_exhaustive(&[arm], &HirType::I32, &[]));
    // A plain literal-only or-pattern stays refutable.
    let refutable = HirPattern::Or(vec![HirPattern::IntLiteral(1), HirPattern::IntLiteral(2)]);
    assert!(!pattern_is_irrefutable(&refutable, &HirType::I32));
}

/// `match x { _ => …, 2 => … }` — the literal arm sits behind an
/// unguarded wildcard, so `check_arm_reachability` flags it as dead
/// code via `unreachable_match_arm`.
#[test]
fn test_match_unreachable_arm_after_wildcard_errors() {
    let mut ctx = LowerCtx::new();
    let arms = [
        MatchArm {
            pattern: AstPattern::Wildcard,
            guard: None,
            body: int(1),
            span: sp(),
        },
        MatchArm {
            pattern: AstPattern::Literal(int(2)),
            guard: None,
            body: int(3),
            span: sp(),
        },
    ];
    let _ = check(&mut ctx, &int(0), &arms, sp());
    let errs = ctx.take_errors();
    assert_eq!(
        errs.len(),
        1,
        "exactly the reachability diagnostic, got {errs:?}"
    );
    assert!(errs[0].message.contains("can never run"));
}

/// Arms yielding `i32` then `bool` cannot collapse into the match's
/// single value slot — the second arm is diagnosed against the first
/// arm's type, and the match keeps that first type (no cascade).
#[test]
fn test_match_arm_type_mismatch_errors() {
    let mut ctx = LowerCtx::new();
    let bool_lit = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
    let arms = [
        MatchArm {
            pattern: AstPattern::Literal(int(1)),
            guard: None,
            body: int(10),
            span: sp(),
        },
        MatchArm {
            pattern: AstPattern::Wildcard,
            guard: None,
            body: bool_lit,
            span: sp(),
        },
    ];
    let e = check(&mut ctx, &int(0), &arms, sp());
    assert_eq!(e.ty, HirType::I32, "the match keeps the first arm's type");
    let errs = ctx.take_errors();
    assert_eq!(
        errs.len(),
        1,
        "exactly the arm-type diagnostic, got {errs:?}"
    );
    assert!(errs[0].message.contains("This arm yields"));
}

/// A one-arm match on a three-variant enum is non-exhaustive; the
/// diagnostic must NAME each uncovered variant (`match_not_exhaustive_enum`),
/// not fall back to the generic "not exhaustive" wording.
#[test]
fn test_match_enum_missing_variant_named() {
    use axle_ast::declaration::Mutability;
    use axle_hir::program::HirEnumVariant;

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let mut ctx = LowerCtx::new();
    let variant = |name: &str, d: i128| HirEnumVariant {
        name: name.into(),
        fields: vec![],
        discriminant: d,
        span: sp(),
    };
    let enum_id = ctx.program.push_type(HirTypeDef::Enum {
        name: "Color".into(),
        backing: HirType::I32,
        traits: Vec::new(),
        methods: Vec::new(),
        variants: vec![variant("Red", 0), variant("Green", 1), variant("Blue", 2)],
        span: sp(),
    });
    // Enum-typed scrutinee: a local `c : Color` referenced by name.
    let local = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: HirType::User(enum_id),
            mutability: Mutability::Mutable,
        },
    );
    let scrut = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let arm = MatchArm {
        pattern: AstPattern::Variant {
            name: "Red".into(),
            bindings: vec![],
        },
        guard: None,
        body: int(1),
        span: sp(),
    };
    let _ = check(&mut ctx, &scrut, &[arm], sp());
    let errs = ctx.take_errors();
    assert_eq!(
        errs.len(),
        1,
        "exactly the exhaustiveness diagnostic, got {errs:?}"
    );
    assert!(
        errs[0].message.contains("Green") && errs[0].message.contains("Blue"),
        "missing variants must be named, got: {}",
        errs[0].message
    );
    assert!(
        !errs[0].message.contains("Red"),
        "a covered variant must not be listed as missing, got: {}",
        errs[0].message
    );
}

/// Seed a three-variant `Color` enum and a scrutinee expression
/// typed `Color | null`, returning the arm-building context. The
/// scrutinee is a local `c : Color?` referenced by name.
fn nullable_enum_scrutinee(ctx: &mut LowerCtx) -> Expression {
    use axle_ast::declaration::Mutability;
    use axle_hir::program::HirEnumVariant;

    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let variant = |name: &str, d: i128| HirEnumVariant {
        name: name.into(),
        fields: vec![],
        discriminant: d,
        span: sp(),
    };
    let enum_id = ctx.program.push_type(HirTypeDef::Enum {
        name: "Color".into(),
        backing: HirType::I32,
        traits: Vec::new(),
        methods: Vec::new(),
        variants: vec![variant("Red", 0), variant("Green", 1), variant("Blue", 2)],
        span: sp(),
    });
    let local = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: HirType::Nullable(Box::new(HirType::User(enum_id))),
            mutability: Mutability::Mutable,
        },
    );
    Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0))
}

fn variant_arm(name: &str) -> MatchArm {
    MatchArm {
        pattern: AstPattern::Variant {
            name: name.into(),
            bindings: vec![],
        },
        guard: None,
        body: int(1),
        span: sp(),
    }
}

/// A `match` over a `Color | null` scrutinee that covers every enum
/// variant but omits the `null` case is non-exhaustive: `null` is an
/// extra inhabitant, so the diagnostic must list it as missing rather
/// than accept the match (which would trap in codegen on a null value).
#[test]
fn test_match_nullable_enum_missing_null_arm_errors() {
    let mut ctx = LowerCtx::new();
    let scrut = nullable_enum_scrutinee(&mut ctx);
    let arms = [
        variant_arm("Red"),
        variant_arm("Green"),
        variant_arm("Blue"),
    ];
    let _ = check(&mut ctx, &scrut, &arms, sp());
    let errs = ctx.take_errors();
    assert_eq!(
        errs.len(),
        1,
        "exactly the exhaustiveness diagnostic, got {errs:?}"
    );
    assert!(
        errs[0].message.contains("null"),
        "the missing `null` case must be named, got: {}",
        errs[0].message
    );
}

/// The same match with an explicit `null => …` arm is exhaustive:
/// every enum variant plus the `null` inhabitant is covered, so sema
/// raises no non-exhaustiveness diagnostic.
#[test]
fn test_match_nullable_enum_with_null_arm_is_exhaustive() {
    let mut ctx = LowerCtx::new();
    let scrut = nullable_enum_scrutinee(&mut ctx);
    let null_arm = MatchArm {
        pattern: AstPattern::Literal(Expression::new(
            ExpressionKind::NullLiteral,
            sp(),
            NodeId::new(0),
        )),
        guard: None,
        body: int(0),
        span: sp(),
    };
    let arms = [
        variant_arm("Red"),
        variant_arm("Green"),
        variant_arm("Blue"),
        null_arm,
    ];
    let _ = check(&mut ctx, &scrut, &arms, sp());
    let errs = ctx.take_errors();
    assert!(
        errs.is_empty(),
        "an all-variants + null match is exhaustive, got {errs:?}"
    );
}

#[test]
fn struct_pattern_of_bindings_is_irrefutable_unless_scrutinee_is_nullable() {
    // `Point { x: a, y: _ }` matches every `Point`: the arm is total on a
    // `Point` scrutinee. On `Point | null` the same pattern never matches
    // `null`, so it stays refutable; and a literal sub-pattern makes it
    // refutable on any scrutinee.
    let class = TypeId::new(1);
    let all_bind = HirPattern::Struct {
        class_id: class,
        fields: vec![
            (FieldIndex::new(0), HirPattern::Binding(LocalId::new(0))),
            (FieldIndex::new(1), HirPattern::Wildcard),
        ],
    };
    let point = HirType::User(class);
    let nullable_point = HirType::Nullable(Box::new(HirType::User(class)));
    assert!(pattern_is_irrefutable(&all_bind, &point));
    assert!(!pattern_is_irrefutable(&all_bind, &nullable_point));
    let pinned = HirPattern::Struct {
        class_id: class,
        fields: vec![
            (FieldIndex::new(0), HirPattern::IntLiteral(1)),
            (FieldIndex::new(1), HirPattern::Binding(LocalId::new(0))),
        ],
    };
    assert!(!pattern_is_irrefutable(&pinned, &point));
}

#[test]
fn module_const_bools_prove_bool_coverage() {
    // `const YES : bool = true; const NO : bool = false;` at module level
    // lower to `Global`s whose value the pre-pass evaluated; a match
    // naming both proves `true` and `false` without a `_` arm.
    let globals = [
        HirGlobal {
            id: GlobalId::new(0),
            name: "YES".into(),
            ty: HirType::Bool,
            init: HirConstValue::Bool(true),
            span: sp(),
        },
        HirGlobal {
            id: GlobalId::new(1),
            name: "NO".into(),
            ty: HirType::Bool,
            init: HirConstValue::Bool(false),
            span: sp(),
        },
    ];
    let const_arm = |gid: u32| HirMatchArm {
        pattern: HirPattern::ConstEq {
            value: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Bool,
                HirExprKind::Global(GlobalId::new(gid)),
            )),
            scrutinee_nullable: false,
        },
        guard: None,
        body: HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        ),
        span: sp(),
    };
    let both = [const_arm(0), const_arm(1)];
    assert!(is_match_exhaustive(&both, &HirType::Bool, &globals));
    let one = [const_arm(0)];
    assert!(!is_match_exhaustive(&one, &HirType::Bool, &globals));
}

#[test]
fn or_pattern_with_binding_is_unsupported() {
    let mut ctx = LowerCtx::new();
    let pat = AstPattern::Or(vec![
        AstPattern::Literal(int(0)),
        AstPattern::Binding("x".into()),
    ]);
    match convert_pattern(&mut ctx, &pat, &HirType::I32, sp()) {
        HirPattern::Unsupported(msg) => assert!(msg.contains("binding inside or-pattern")),
        other => panic!("expected Unsupported, got {:?}", other),
    }
}

#[test]
fn test_match_arm_after_wildcard_refused_as_unreachable_e0001() {
    // A literal arm behind an unguarded `_` can never be the first to match.
    let source = "fn pick(n : i32) : i32 { return match n { _ => 0, 2 => 100, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "an arm after a catch-all must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_repeated_literal_arm_refused_e0001() {
    // The second `1` tests a value the first arm already claimed.
    let source = "fn pick(n : i32) : i32 { return match n { 1 => 10, 1 => 20, _ => 0, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "a repeated literal arm must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_or_arm_whose_values_are_all_claimed_refused_e0001() {
    // `2 | 1` after `1` and `2` has no value left to answer for.
    let source = "fn pick(n : i32) : i32 { \
                      return match n { 1 => 10, 2 => 20, 2 | 1 => 30, _ => 0, }; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "an or-arm whose values are all claimed must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_non_bool_guard_refused_e0001() {
    // A guard that is not `bool` cannot select an arm.
    let source = "fn pick(n : i32) : i32 { return match n { _ if n => 1, _ => 0, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "an `i32` guard must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_arm_of_another_type_refused_e0001() {
    // The first arm fixes the match at `i32`; a `bool` arm cannot share that slot.
    let source = "fn pick(n : i32) : i32 { return match n { 1 => 10, _ => true, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "a `bool` arm beside an `i32` arm must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_guarded_binding_alone_refused_e0001() {
    // The guard can fail, so a lone guarded binding leaves a fall-through.
    let source = "fn main() : i32 { let n : i32 = 7; return match n { x if x > 0 => x * 2, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "a lone guarded binding must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_bool_with_only_true_refused_e0001() {
    // Coverage of `bool` needs both literals; `true` alone leaves `false` open.
    let source = "fn pick(b : bool) : i32 { return match b { true => 1, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "a `bool` match on `true` alone must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_nullable_without_null_arm_refused_e0001() {
    // `null` is an inhabitant of `i32 | null`; literal arms that never name it
    // leave it uncovered.
    let source = "fn main() : i32 { \
                      let n : i32 | null = null; \
                      return match n { 1 => 1, 2 => 2, }; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "a nullable match with no `null` arm must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_binding_does_not_outlive_its_arm_refused_e0002() {
    // Each arm owns its scope: the binder `y` of the first arm is not visible in
    // the second.
    let source = "fn pick(n : i32) : i32 { return match n { y if y > 100 => 1, _ => y, }; }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0002"),
        "a binder used in a sibling arm must be refused with E0002, got {found:?}"
    );
}

#[test]
fn test_match_enum_missing_variant_refused_e0001() {
    // `Blue` is not covered and there is no catch-all.
    let source = "enum Color { Red, Green, Blue, } \
                  fn pick(c : Color) : i32 { \
                      return match c { Color::Red => 1, Color::Green => 2, }; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.contains(&"E0001"),
        "a non-exhaustive enum match must be refused with E0001, got {found:?}"
    );
}

#[test]
fn test_match_or_arm_sharing_one_value_accepted() {
    // `1 | 2` after `1` still answers for `2`, so it is not a repeated arm.
    let source = "fn pick(n : i32) : i32 { return match n { 1 => 10, 1 | 2 => 20, _ => 0, }; }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "an or-arm with one fresh value must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_guarded_arm_claims_no_value_accepted() {
    // A guarded `1` may fail, so the later `1` is reachable and is not a repeat.
    let source =
        "fn pick(n : i32) : i32 { return match n { 1 if n > 5 => 10, 1 => 20, _ => 0, }; }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "a later literal behind a guarded one must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_guarded_catch_all_does_not_end_the_chain_accepted() {
    // A guarded `_` can fail, so the arms after it are still reachable.
    let source =
        "fn pick(n : i32) : i32 { return match n { _ if n > 5 => 10, 2 => 20, _ => 0, }; }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "arms after a guarded catch-all must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_exiting_arm_beside_valued_arm_accepted() {
    // The `return` arm yields nothing, so the valued arm alone sets the match type.
    let source = "fn pick(n : i32) : i32 { return match n { 1 => { return 0; }, _ => 22, }; }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "an exiting arm beside a valued one must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_binder_shadows_outer_name_within_its_arm_accepted() {
    // The binder `x` is an `i32` inside the arm; the outer `x : bool` is hidden
    // there, so `x + 1` type-checks.
    let source = "fn pick(n : i32) : i32 { let x : bool = true; return match n { x => x + 1, }; }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "a binder shadowing an outer name must resolve to the binder, got {found:?}"
    );
}

#[test]
fn test_match_bool_covered_by_both_literals_accepted() {
    // `true` and `false` together prove coverage without a catch-all.
    let source = "fn pick(b : bool) : i32 { return match b { true => 1, false => 0, }; }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "a `bool` match over both literals must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_nullable_with_null_arm_accepted() {
    // The explicit `null` arm covers the inhabitant the literal arms left open.
    let source = "fn main() : i32 { \
                      let n : i32 | null = null; \
                      return match n { null => 0, _ => 1, }; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "a nullable match with a `null` arm must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_enum_all_variants_accepted_without_wildcard() {
    // Naming every variant is exhaustive; no `_` is required.
    let source = "enum Color { Red, Green, Blue, } \
                  fn pick(c : Color) : i32 { \
                      return match c { Color::Red => 1, Color::Green => 2, Color::Blue => 3, }; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "an enum match naming every variant must lower clean, got {found:?}"
    );
}

#[test]
fn test_match_literal_arm_beside_an_unsigned_arm_takes_its_type() {
    let source = "fn pick(k : i32, x : u8) : u8 { \
                      let z : u8 = match k { 0 => x, _ => 255 }; \
                      return z; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "a literal arm must adopt the unsigned arm's type, got {found:?}"
    );
}

#[test]
fn test_match_literal_arm_beside_a_signed_arm_keeps_its_own_type() {
    let source = "fn pick(k : i32, x : i8) : i32 { \
                      let z : i32 = match k { 0 => x, _ => 200 }; \
                      return z; \
                  }";
    let found = raised_codes(source);
    assert!(
        found.is_empty(),
        "a literal beside a signed arm stays an i32, got {found:?}"
    );
}
