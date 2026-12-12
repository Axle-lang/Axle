//! `share`, `unshare`, `downgrade` and `upgrade`: prefix verbs that are words
//! only where they take an operand.
//!
//! Each verb is a plain identifier everywhere else, so a program that names a
//! function or a variable `upgrade` keeps compiling. The ambiguity tests are the
//! half that guards that promise; the shape tests are the half that guards the
//! verbs themselves.

use axle_ast::expression::{Expression, ExpressionKind};

use axle_lexer::tokenize;

use crate::parser::Parser;

fn parse(source: &str) -> Expression {
    let tokens = tokenize(source).expect("the source lexes");
    Parser::new(tokens)
        .parse_expression()
        .unwrap_or_else(|e| panic!("`{source}` must parse, got {e:?}"))
}

fn parse_error(source: &str) -> String {
    let tokens = tokenize(source).expect("the source lexes");
    Parser::new(tokens)
        .parse_expression()
        .expect_err("the source must not parse as an expression")
        .message
}

fn operand_of(expr: &Expression) -> &Expression {
    match &expr.kind {
        ExpressionKind::Share(inner)
        | ExpressionKind::Unshare(inner)
        | ExpressionKind::Downgrade(inner)
        | ExpressionKind::Upgrade(inner)
        | ExpressionKind::Copy(inner)
        | ExpressionKind::Own(inner)
        | ExpressionKind::Mutable(inner) => inner,
        other => panic!("expected an ownership verb, got {other:?}"),
    }
}

fn is_identifier(expr: &Expression, name: &str) -> bool {
    matches!(&expr.kind, ExpressionKind::Identifier(n) if n == name)
}

// ── the verbs ────────────────────────────────────────────────────────────

#[test]
fn test_share_of_a_name_is_a_share() {
    let e = parse("share owned");
    assert!(matches!(e.kind, ExpressionKind::Share(_)));
    assert!(is_identifier(operand_of(&e), "owned"));
}

#[test]
fn test_share_of_a_new_object_takes_the_whole_allocation() {
    let e = parse("share new Cell(42)");
    assert!(matches!(operand_of(&e).kind, ExpressionKind::New { .. }));
}

#[test]
fn test_share_of_a_new_buffer_takes_the_whole_allocation() {
    let e = parse("share new i32[n]");
    assert!(matches!(
        operand_of(&e).kind,
        ExpressionKind::NewArray { .. }
    ));
}

#[test]
fn test_unshare_downgrade_and_upgrade_each_take_one_operand() {
    for (source, check) in [
        (
            "unshare s",
            ExpressionKind::Unshare as fn(Box<Expression>) -> ExpressionKind,
        ),
        ("downgrade s", ExpressionKind::Downgrade),
        ("upgrade s", ExpressionKind::Upgrade),
    ] {
        let e = parse(source);
        let rebuilt = check(Box::new(operand_of(&e).clone()));
        assert_eq!(
            std::mem::discriminant(&e.kind),
            std::mem::discriminant(&rebuilt),
            "{source}"
        );
        assert!(is_identifier(operand_of(&e), "s"), "{source}");
    }
}

#[test]
fn test_verb_on_self_takes_self() {
    let e = parse("downgrade self");
    assert!(matches!(operand_of(&e).kind, ExpressionKind::SelfExpr));
}

#[test]
fn test_postfix_binds_tighter_than_the_verb() {
    // `downgrade node.parent` is `downgrade (node.parent)`, never
    // `(downgrade node).parent`.
    let e = parse("downgrade node.parent");
    assert!(matches!(e.kind, ExpressionKind::Downgrade(_)));
    assert!(matches!(
        operand_of(&e).kind,
        ExpressionKind::FieldAccess { .. }
    ));
}

#[test]
fn test_call_result_is_an_operand() {
    let e = parse("share make().inner");
    assert!(matches!(e.kind, ExpressionKind::Share(_)));
}

#[test]
fn test_verbs_nest() {
    let e = parse("upgrade downgrade s");
    assert!(matches!(e.kind, ExpressionKind::Upgrade(_)));
    assert!(matches!(operand_of(&e).kind, ExpressionKind::Downgrade(_)));
    let e = parse("unshare share x");
    assert!(matches!(e.kind, ExpressionKind::Unshare(_)));
    assert!(matches!(operand_of(&e).kind, ExpressionKind::Share(_)));
}

#[test]
fn test_verb_in_a_null_coalescing_chain_binds_tighter_than_the_operator() {
    let e = parse("upgrade w ?? other");
    let ExpressionKind::Binary { left, .. } = &e.kind else {
        panic!("expected a binary expression, got {:?}", e.kind);
    };
    assert!(matches!(left.kind, ExpressionKind::Upgrade(_)));
}

#[test]
fn test_verb_span_runs_from_the_verb_to_the_end_of_its_operand() {
    // The span covers every token of the verb and its operand, however the
    // operand's own span was built.
    let source = "share new Cell(1)";
    let e = parse(source);
    assert_eq!(e.span.start(), 0);
    assert_eq!(e.span.end() as usize, source.len());
}

// ── the words stay words everywhere else ─────────────────────────────────

#[test]
fn test_a_call_named_like_a_verb_stays_a_call() {
    for name in ["share", "unshare", "downgrade", "upgrade"] {
        let e = parse(&format!("{name}(x)"));
        assert!(
            matches!(e.kind, ExpressionKind::FunctionCall { .. }),
            "{name}(x) must stay a call, got {:?}",
            e.kind
        );
    }
}

#[test]
fn test_a_variable_named_like_a_verb_stays_a_variable() {
    for name in ["share", "unshare", "downgrade", "upgrade"] {
        assert!(is_identifier(&parse(name), name), "{name}");
        let e = parse(&format!("{name} + 1"));
        let ExpressionKind::Binary { left, .. } = &e.kind else {
            panic!("`{name} + 1` must be a sum, got {:?}", e.kind);
        };
        assert!(is_identifier(left, name), "{name}");
    }
}

#[test]
fn test_member_and_index_on_a_verb_name_stay_postfix() {
    let e = parse("upgrade.count");
    assert!(matches!(e.kind, ExpressionKind::FieldAccess { .. }));
    let e = parse("share[0]");
    assert!(matches!(e.kind, ExpressionKind::IndexAccess { .. }));
}

#[test]
fn test_a_method_named_like_a_verb_stays_a_method_call() {
    let e = parse("w.upgrade()");
    assert!(matches!(e.kind, ExpressionKind::MethodCall { .. }));
}

#[test]
fn test_a_verb_name_as_an_operand_of_a_verb() {
    // The first word is the verb, the second is a variable that happens to share
    // a verb's spelling.
    let e = parse("share upgrade");
    assert!(matches!(e.kind, ExpressionKind::Share(_)));
    assert!(is_identifier(operand_of(&e), "upgrade"));
}

#[test]
fn test_a_qualified_path_with_a_verb_name_stays_a_path() {
    let e = parse("Weak::upgrade(w)");
    assert!(
        !matches!(
            e.kind,
            ExpressionKind::Share(_)
                | ExpressionKind::Unshare(_)
                | ExpressionKind::Downgrade(_)
                | ExpressionKind::Upgrade(_)
        ),
        "{:?}",
        e.kind
    );
}

// ── errors ───────────────────────────────────────────────────────────────

#[test]
fn test_a_verb_with_nothing_after_it_is_an_identifier_then_the_parse_ends() {
    // No operand follows, so the word is an ordinary name and the expression is
    // complete: the verb never swallows the end of input.
    assert!(is_identifier(&parse("share"), "share"));
}

#[test]
fn test_a_verb_followed_by_an_operator_is_not_a_verb_with_a_missing_operand() {
    // `share` is a name here, so the error is the dangling `+` at the end of the
    // input, not a verb that lacks its operand.
    let message = parse_error("share + 1 +");
    assert_eq!(message, "unexpected end of input in expression position");
}

#[test]
fn test_an_unclosed_allocation_after_a_verb_reports_the_operand() {
    // The operand is read through its own parenthesis, so it is the unclosed
    // call that runs out of input.
    let message = parse_error("share new Cell(");
    assert_eq!(message, "unexpected end of input in expression position");
}

// ── copy and own: the two gestures over a struct value ───────────────────

#[test]
fn test_copy_of_a_name_is_a_copy() {
    let e = parse("copy a");
    assert!(matches!(e.kind, ExpressionKind::Copy(_)));
    assert!(is_identifier(operand_of(&e), "a"));
}

#[test]
fn test_own_of_a_name_is_a_transfer() {
    let e = parse("own a");
    assert!(matches!(e.kind, ExpressionKind::Own(_)));
    assert!(is_identifier(operand_of(&e), "a"));
}

#[test]
fn test_copy_and_own_take_a_postfix_chain_and_stop_at_a_binary_operator() {
    let e = parse("copy h.inner");
    assert!(matches!(
        operand_of(&e).kind,
        ExpressionKind::FieldAccess { .. }
    ));
    let e = parse("own xs[0]");
    assert!(matches!(
        operand_of(&e).kind,
        ExpressionKind::IndexAccess { .. }
    ));
    let e = parse("copy a == b");
    let ExpressionKind::Binary { left, .. } = &e.kind else {
        panic!("`copy a == b` must compare the copy, got {:?}", e.kind);
    };
    assert!(matches!(left.kind, ExpressionKind::Copy(_)));
}

#[test]
fn test_copy_and_own_are_arguments_of_a_call() {
    let e = parse("keep(copy a, own b)");
    let ExpressionKind::FunctionCall { args, .. } = &e.kind else {
        panic!("expected a call, got {:?}", e.kind);
    };
    assert!(matches!(args[0].kind, ExpressionKind::Copy(_)));
    assert!(matches!(args[1].kind, ExpressionKind::Own(_)));
}

#[test]
fn test_mut_of_a_name_is_a_write_grant() {
    let e = parse("mut a");
    assert!(matches!(e.kind, ExpressionKind::Mutable(_)));
    assert!(is_identifier(operand_of(&e), "a"));
}

#[test]
fn test_mut_takes_a_postfix_chain_and_is_an_argument_of_a_call() {
    let e = parse("mut h.inner");
    assert!(matches!(
        operand_of(&e).kind,
        ExpressionKind::FieldAccess { .. }
    ));
    let e = parse("reset(mut a, own b)");
    let ExpressionKind::FunctionCall { args, .. } = &e.kind else {
        panic!("expected a call, got {:?}", e.kind);
    };
    assert!(matches!(args[0].kind, ExpressionKind::Mutable(_)));
    assert!(matches!(args[1].kind, ExpressionKind::Own(_)));
}

#[test]
fn test_mut_with_no_operand_is_refused() {
    let tokens = tokenize("mut").expect("the source lexes");
    assert!(Parser::new(tokens).parse_expression().is_err());
}

#[test]
fn test_copy_stays_a_name_where_no_operand_follows() {
    assert!(is_identifier(&parse("copy"), "copy"));
    let e = parse("copy(x)");
    assert!(matches!(e.kind, ExpressionKind::FunctionCall { .. }));
    let e = parse("buf.copy()");
    assert!(matches!(e.kind, ExpressionKind::MethodCall { .. }));
}

#[test]
fn test_own_with_no_operand_is_refused() {
    // `own` is reserved, so it has no reading as a name to fall back on.
    assert!(!parse_error("own").is_empty());
    assert!(!parse_error("own + 1").is_empty());
}

// ── retired spellings ────────────────────────────────────────────────────

/// `new shared C(..)` is the retired allocation modifier `share new C(..)`
/// replaced: `shared` is an ordinary name, so the old form is not a constructor call.
#[test]
fn test_new_shared_is_not_an_allocation_form() {
    assert!(!parse_error("new shared Cell(1)").is_empty());
}

/// The diagnostic points at `shared` — the word at fault — and names the form to
/// write with the class the author used, instead of blaming the class after it.
#[test]
fn test_new_shared_error_points_at_the_modifier_and_names_the_replacement() {
    let source = "new shared Cell(1)";
    let tokens = tokenize(source).expect("the source lexes");
    let error = Parser::new(tokens)
        .parse_expression()
        .expect_err("the retired form must not parse");
    let modifier = u32::try_from(source.find("shared").expect("the source holds the word"))
        .expect("the fixture is short");
    let width = u32::try_from("shared".len()).expect("the fixture is short");
    assert_eq!(error.span.start(), modifier);
    assert_eq!(error.span.end(), modifier + width);
    assert!(error.is_signposted(), "a named fault carries its hint");
    let hint = error.hint.expect("the hint names the replacement");
    assert!(hint.contains("share new Cell(..)"), "hint was: {hint}");
}

/// A class that happens to be called `shared` still allocates.
#[test]
fn test_new_of_a_class_named_shared_still_parses() {
    assert!(matches!(
        parse("new shared(1)").kind,
        ExpressionKind::New { ref class_name, .. } if class_name == "shared"
    ));
}

#[test]
fn test_shared_is_an_ordinary_name() {
    assert!(is_identifier(&parse("shared"), "shared"));
}
