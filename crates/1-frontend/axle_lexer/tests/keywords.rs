use axle_lexer::{tokenize, Token};

#[test]
fn test_const_keyword() {
    let tokens = tokenize("const").unwrap();
    assert_eq!(tokens[0].token, Token::Const);
}

#[test]
fn test_fn_keyword() {
    let tokens = tokenize("fn").unwrap();
    assert_eq!(tokens[0].token, Token::Fn);
}

#[test]
fn test_function_is_identifier() {
    // In TS-like syntax, "function" is not a keyword, it's an identifier
    let tokens = tokenize("function").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("function".to_string()));
}

#[test]
fn test_let_keyword() {
    let tokens = tokenize("let").unwrap();
    assert_eq!(tokens[0].token, Token::Let);
}

#[test]
fn test_class_keyword() {
    let tokens = tokenize("class").unwrap();
    assert_eq!(tokens[0].token, Token::Class);
}

#[test]
fn test_trait_keyword() {
    let tokens = tokenize("trait").unwrap();
    assert_eq!(tokens[0].token, Token::Trait);
}

#[test]
fn test_interface_is_not_a_keyword() {
    // `interface` was removed as a keyword; it now lexes as a plain
    // identifier (the language has only `trait`).
    let tokens = tokenize("interface").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("interface".to_string()));
}

#[test]
fn test_control_flow_keywords() {
    let tokens = tokenize("if else for while do return break continue").unwrap();
    assert_eq!(tokens[0].token, Token::If);
    assert_eq!(tokens[1].token, Token::Else);
    assert_eq!(tokens[2].token, Token::For);
    assert_eq!(tokens[3].token, Token::While);
    assert_eq!(tokens[4].token, Token::Do);
    assert_eq!(tokens[5].token, Token::Return);
    assert_eq!(tokens[6].token, Token::Break);
    assert_eq!(tokens[7].token, Token::Continue);
}

#[test]
fn test_literal_keywords() {
    let tokens = tokenize("true false null void").unwrap();
    assert_eq!(tokens[0].token, Token::True);
    assert_eq!(tokens[1].token, Token::False);
    assert_eq!(tokens[2].token, Token::Null);
    assert_eq!(tokens[3].token, Token::Void);
}

#[test]
fn test_axle_primitive_types() {
    let tokens = tokenize("i8 i16 i32 i64 f32 f64 bool char string").unwrap();
    assert_eq!(tokens[0].token, Token::TypeI8);
    assert_eq!(tokens[1].token, Token::TypeI16);
    assert_eq!(tokens[2].token, Token::TypeI32);
    assert_eq!(tokens[3].token, Token::TypeI64);
    assert_eq!(tokens[4].token, Token::TypeF32);
    assert_eq!(tokens[5].token, Token::TypeF64);
    assert_eq!(tokens[6].token, Token::TypeBoolean);
    assert_eq!(tokens[7].token, Token::TypeChar);
    assert_eq!(tokens[8].token, Token::TypeString);
}

#[test]
fn test_memory_keywords() {
    let tokens = tokenize("malloc free defer ptr").unwrap();
    assert_eq!(tokens[0].token, Token::Malloc);
    assert_eq!(tokens[1].token, Token::Free);
    assert_eq!(tokens[2].token, Token::Defer);
    assert_eq!(tokens[3].token, Token::Ptr);
}

#[test]
fn test_concurrency_keywords() {
    let tokens = tokenize("spawn async await shared volatile synchronized").unwrap();
    assert_eq!(tokens[0].token, Token::Spawn);
    assert_eq!(tokens[1].token, Token::Async);
    assert_eq!(tokens[2].token, Token::Await);
    assert_eq!(tokens[3].token, Token::Shared);
    assert_eq!(tokens[4].token, Token::Volatile);
    assert_eq!(tokens[5].token, Token::Synchronized);
}

#[test]
fn test_exception_keywords() {
    // `throws` was retired in favour of the `!` error set; `throw`
    // stays. A bare `throws` now lexes as an ordinary identifier.
    let tokens = tokenize("try catch throw").unwrap();
    assert_eq!(tokens[0].token, Token::Try);
    assert_eq!(tokens[1].token, Token::Catch);
    assert_eq!(tokens[2].token, Token::Throw);
}

#[test]
fn test_module_keywords() {
    let tokens = tokenize("use").unwrap();
    assert_eq!(tokens[0].token, Token::Use);
}

#[test]
fn test_use_path_tokenisation() {
    // Covers the full `use a::b::{X, Y as Z};` shape — no new tokens
    // needed since `::` / `{` / `}` / `as` / `,` / `;` all exist.
    let tokens = tokenize("use std::io::{println, exit as quit};").unwrap();
    let kinds: Vec<_> = tokens.iter().map(|t| t.token.clone()).collect();
    assert!(matches!(kinds[0], Token::Use));
    assert!(matches!(kinds[1], Token::Identifier(ref s) if s == "std"));
    assert!(matches!(kinds[2], Token::ColonColon));
    assert!(matches!(kinds[3], Token::Identifier(ref s) if s == "io"));
    assert!(matches!(kinds[4], Token::ColonColon));
    assert!(matches!(kinds[5], Token::LBrace));
    assert!(matches!(kinds[6], Token::Identifier(ref s) if s == "println"));
    assert!(matches!(kinds[7], Token::Comma));
    assert!(matches!(kinds[8], Token::Identifier(ref s) if s == "exit"));
    assert!(matches!(kinds[9], Token::As));
    assert!(matches!(kinds[10], Token::Identifier(ref s) if s == "quit"));
    assert!(matches!(kinds[11], Token::RBrace));
    assert!(matches!(kinds[12], Token::Semicolon));
}

#[test]
fn test_oop_keywords() {
    let tokens = tokenize("new self super constructor").unwrap();
    assert_eq!(tokens[0].token, Token::New);
    assert_eq!(tokens[1].token, Token::SelfKw);
    assert_eq!(tokens[2].token, Token::Super);
    assert_eq!(tokens[3].token, Token::Constructor);
}

#[test]
fn test_extends_implements_are_plain_identifiers() {
    // Supertypes use the single `:` form (`class Dog : Animal, Speaks`);
    // `extends` / `implements` are ordinary identifiers.
    let tokens = tokenize("extends implements").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("extends".to_string()));
    assert_eq!(tokens[1].token, Token::Identifier("implements".to_string()));
}

#[test]
fn test_misc_keywords() {
    let tokens = tokenize("as is of match").unwrap();
    assert_eq!(tokens[0].token, Token::As);
    assert_eq!(tokens[1].token, Token::Is);
    assert_eq!(tokens[2].token, Token::Of);
    assert_eq!(tokens[3].token, Token::Match);
}

#[test]
fn test_async_keyword() {
    let tokens = tokenize("async").unwrap();
    assert_eq!(tokens[0].token, Token::Async);
}

#[test]
fn test_await_keyword() {
    let tokens = tokenize("await").unwrap();
    assert_eq!(tokens[0].token, Token::Await);
}

#[test]
fn test_qualifier_keywords() {
    let tokens = tokenize("const static inline").unwrap();
    assert_eq!(tokens[0].token, Token::Const);
    assert_eq!(tokens[1].token, Token::Static);
    assert_eq!(tokens[2].token, Token::Inline);
}

#[test]
fn test_visibility_keyword() {
    // One word for the whole ladder: the rung is read out of the
    // parentheses that follow, so no rung costs a reserved word.
    let tokens = tokenize("pub").unwrap();
    assert_eq!(tokens[0].token, Token::Pub);
}

#[test]
fn test_java_visibility_spellings_are_plain_identifiers() {
    // Axle has no `public` / `private` / `protected` ladder: `pub(…)`
    // spells every rung, so all three stay ordinary identifiers and
    // porting code that uses one as a name costs nothing.
    let tokens = tokenize("public private protected").unwrap();
    assert!(matches!(tokens[0].token, Token::Identifier(_)));
    assert!(matches!(tokens[1].token, Token::Identifier(_)));
    assert!(matches!(tokens[2].token, Token::Identifier(_)));
}

#[test]
fn test_finally_keyword() {
    let tokens = tokenize("finally").unwrap();
    assert_eq!(tokens[0].token, Token::Finally);
}
