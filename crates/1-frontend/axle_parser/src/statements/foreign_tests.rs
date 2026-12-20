//! Constructs of another language are refused at the word that is wrong, once.
//!
//! Each case holds the three things the refusal owes an author: a single error
//! (the rest of the function is not read as something else), a span on exactly
//! the wrong word, and a hint that names the form to write. The negative cases
//! guard the other direction — a name that merely looks like a keyword of another
//! language keeps working.

use axle_lexer::tokenize;

use crate::error::ParseError;

fn errors_of(source: &str) -> Vec<ParseError> {
    let tokens = tokenize(source).expect("the source lexes");
    crate::parse_recovering(tokens).1
}

/// The one error `source` earns, which must also sit exactly on `word`.
fn refusal_at(source: &str, word: &str) -> ParseError {
    refusal_at_after(source, "", word)
}

/// [`refusal_at`] for a word that also appears earlier in the source: the span
/// must sit on its first occurrence after `anchor`.
fn refusal_at_after(source: &str, anchor: &str, word: &str) -> ParseError {
    let mut errors = errors_of(source);
    assert_eq!(
        errors.len(),
        1,
        "one mistake must earn one error: {errors:#?}"
    );
    let error = errors.remove(0);
    let from = source.find(anchor).expect("the anchor is in the source");
    let found = from
        + source[from..]
            .find(word)
            .expect("the word follows the anchor");
    let at = u32::try_from(found).expect("the fixture is short");
    let width = u32::try_from(word.len()).expect("the fixture is short");
    assert_eq!(
        error.span.start(),
        at,
        "the span starts at `{word}`: {error:?}"
    );
    assert_eq!(
        error.span.end(),
        at + width,
        "the span ends after `{word}`: {error:?}"
    );
    assert!(
        error.is_signposted(),
        "a named fault carries its hint: {error:?}"
    );
    error
}

/// The names of the functions `source` still declares after its refusals: an item
/// that follows a refused construct is read whole, not swallowed by it.
fn function_names(source: &str) -> Vec<String> {
    let tokens = tokenize(source).expect("the source lexes");
    crate::parse_recovering(tokens)
        .0
        .declarations
        .iter()
        .filter_map(|d| match &d.kind {
            axle_ast::declaration::DeclarationKind::Function(f) => Some(f.name.clone()),
            _ => None,
        })
        .collect()
}

/// A refusal consumes what it refuses and nothing after it. Each follow-up here
/// starts with the token a resynchronising scan would skip first.
#[test]
fn test_refusal_leaves_the_next_item_to_be_read() {
    let after_return_arrow =
        "fn helper() -> i32 { return 1; }\nfn main() : i32 { let x : i32 = 0; return x; }";
    assert_eq!(errors_of(after_return_arrow).len(), 1);
    assert!(function_names(after_return_arrow).contains(&"main".to_string()));

    let after_foreign_block =
        "fn main() : i32 {\n    loop { break; }\n    if (true) { } else { }\n    return 0;\n}";
    assert_eq!(errors_of(after_foreign_block).len(), 1);
    assert!(function_names(after_foreign_block).contains(&"main".to_string()));

    let in_a_class = "class C { fn a(self) -> i32 { return 1; } fn b(self) : i32 { return 2; } }";
    assert_eq!(
        errors_of(in_a_class).len(),
        1,
        "{:#?}",
        errors_of(in_a_class)
    );
}

fn hint_of(error: &ParseError) -> &str {
    error.hint.as_deref().expect("the refusal carries a hint")
}

const BODY_OPEN: &str = "fn main() : i32 { ";
const BODY_CLOSE: &str = " return 0; }";

fn in_main(statements: &str) -> String {
    format!("{BODY_OPEN}{statements}{BODY_CLOSE}")
}

#[test]
fn test_parse_loop_statement_is_refused_at_loop_without_a_cascade() {
    let source = in_main("var i : i32 = 0; loop { i = i + 1; break; }");
    let error = refusal_at(&source, "loop");
    assert!(error.message.contains("`loop`"), "{}", error.message);
    assert!(hint_of(&error).contains("while (true)"));
}

#[test]
fn test_parse_switch_statement_is_refused_at_switch_and_names_match() {
    let source = in_main("let x : i32 = 1; switch (x) { case 1: return 1; }");
    let error = refusal_at(&source, "switch");
    assert!(hint_of(&error).contains("match"));
}

#[test]
fn test_parse_foreach_statement_is_refused_at_foreach_and_names_for_of() {
    let source = in_main("let xs : i32[] = new i32[2]; foreach (x in xs) { }");
    let error = refusal_at(&source, "foreach");
    assert!(hint_of(&error).contains("for (item of items)"));
}

#[test]
fn test_parse_elif_is_refused_at_elif_and_swallows_the_else_it_carries() {
    let source = in_main("if (true) { return 1; } elif (false) { return 2; } else { return 3; }");
    let error = refusal_at(&source, "elif");
    assert!(hint_of(&error).contains("else if"));
}

#[test]
fn test_parse_unless_is_refused_at_unless_and_names_a_negated_if() {
    let source = in_main("unless (false) { return 1; }");
    let error = refusal_at(&source, "unless");
    assert!(hint_of(&error).contains("if (!condition)"));
}

#[test]
fn test_parse_function_keyword_of_another_language_is_refused_at_file_scope() {
    for word in ["function", "def", "fun", "func"] {
        let source =
            format!("{word} helper() : i32 {{ return 1; }} fn main() : i32 {{ return 0; }}");
        let error = refusal_at(&source, word);
        assert!(hint_of(&error).contains("`fn name("), "{word}");
    }
}

#[test]
fn test_parse_for_with_in_is_refused_at_in() {
    let loose = in_main("let xs : i32[] = new i32[2]; for x in xs { }");
    let error = refusal_at_after(&loose, "for", "in");
    assert!(error.message.contains("`of`"), "{}", error.message);

    let parenthesised = in_main("let xs : i32[] = new i32[2]; for (x in xs) { }");
    refusal_at_after(&parenthesised, "for", "in");
}

#[test]
fn test_parse_for_with_a_colon_is_refused_at_the_colon() {
    let source = in_main("let xs : i32[] = new i32[2]; for (x : xs) { }");
    let error = refusal_at_after(&source, "for", ":");
    assert!(error.message.contains("`of`"), "{}", error.message);
}

#[test]
fn test_parse_return_type_with_an_arrow_is_refused_at_the_arrow() {
    let source = "fn helper() -> i32 { return 1; } fn main() : i32 { return 0; }";
    let error = refusal_at(source, "-");
    assert!(error.message.contains("`:`"), "{}", error.message);
}

#[test]
fn test_parse_return_type_without_a_colon_is_refused_at_the_type() {
    let source = "fn helper() i32 { return 1; } fn main() : i32 { return 0; }";
    let error = refusal_at(source, "i32");
    assert!(hint_of(&error).contains("ReturnType"));
}

#[test]
fn test_parse_and_or_are_refused_at_the_word_and_name_the_symbol() {
    let and = in_main("let a : bool = true; if (a and false) { return 1; }");
    assert!(refusal_at(&and, "and").message.contains("`&&`"));

    let or = in_main("let a : bool = true; if (a or false) { return 1; }");
    assert!(refusal_at(&or, "or").message.contains("`||`"));
}

#[test]
fn test_parse_not_before_an_operand_is_refused_at_not() {
    let source = in_main("let a : bool = true; if (not a) { return 1; }");
    assert!(refusal_at(&source, "not").message.contains("`!`"));
}

#[test]
fn test_parse_macro_call_is_refused_and_names_the_call_without_the_bang() {
    let source = in_main("println!(\"x\");");
    let error = refusal_at(&source, "!");
    assert!(error.message.contains("`println!(…)`"), "{}", error.message);
    assert!(hint_of(&error).contains("`println(…)`"));
}

/// A function called `switch` and a variable called `loop` are ordinary names:
/// the refusal needs the shape that cannot be anything else.
#[test]
fn test_parse_names_that_look_like_foreign_keywords_still_work() {
    let source = "fn switch(x : i32) : i32 { return x; } \
                  fn main() : i32 { switch(1); var loop : i32 = 1; loop = 2; \
                  let unless : i32 = loop; let def : i32 = unless; return def; }";
    assert!(errors_of(source).is_empty(), "{:#?}", errors_of(source));
}

/// The operator words are refused only after a finished operand: a function
/// named `not` called with parentheses, and a variable named `and`, are names.
#[test]
fn test_parse_operator_words_used_as_names_still_work() {
    let source = "fn not(x : bool) : bool { return x; } \
                  fn main() : i32 { let and : bool = not(true); \
                  if (and) { return 1; } return 0; }";
    assert!(errors_of(source).is_empty(), "{:#?}", errors_of(source));
}

/// A `}` with no block open names the brace, instead of listing the
/// declarations it is not.
#[test]
fn test_parse_an_unmatched_closing_brace_names_the_brace() {
    let source = "fn main() : i32 { return 0; } }";
    let errors = errors_of(source);
    assert_eq!(errors.len(), 1, "{errors:#?}");
    let stray = u32::try_from(source.len() - 1).expect("the fixture is short");
    assert_eq!(errors[0].span.start(), stray, "the span is the last brace");
    assert!(
        errors[0].message.contains("not open"),
        "{}",
        errors[0].message
    );
    assert!(errors[0].is_signposted());
}
