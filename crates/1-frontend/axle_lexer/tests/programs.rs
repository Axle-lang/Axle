#![allow(clippy::approx_constant)]
use axle_lexer::{tokenize, Hole, TextPart, Token};

#[test]
fn test_simple_function() {
    let source = "fn main() : void { return; }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Fn);
    assert_eq!(tokens[1].token, Token::Identifier("main".to_string()));
    assert_eq!(tokens[2].token, Token::LParen);
    assert_eq!(tokens[3].token, Token::RParen);
    assert_eq!(tokens[4].token, Token::Colon);
}

#[test]
fn test_variable_declaration() {
    let source = "const x : i32 = 42;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Const);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Colon);
    assert_eq!(tokens[3].token, Token::TypeI32);
    assert_eq!(tokens[4].token, Token::Assign);
    assert_eq!(tokens[5].token, Token::IntLiteral(42));
}

#[test]
fn test_if_statement() {
    let source = "if (x > 0) { print(x); }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::If);
    assert_eq!(tokens[1].token, Token::LParen);
    assert_eq!(tokens[2].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[3].token, Token::Greater);
    assert_eq!(tokens[4].token, Token::IntLiteral(0));
    assert_eq!(tokens[5].token, Token::RParen);
}

#[test]
fn test_for_loop() {
    let source = "for i of 0..10 { print(i); }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::For);
    assert_eq!(tokens[1].token, Token::Identifier("i".to_string()));
    assert_eq!(tokens[2].token, Token::Of);
}

#[test]
fn test_while_loop() {
    let source = "while (true) { break; }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::While);
    assert_eq!(tokens[1].token, Token::LParen);
    assert_eq!(tokens[2].token, Token::True);
}

#[test]
fn test_class_with_fields() {
    let source = "class Point { f64 x, f64 y }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Class);
    assert_eq!(tokens[1].token, Token::Identifier("Point".to_string()));
    assert_eq!(tokens[2].token, Token::LBrace);
}

#[test]
fn test_class_declaration() {
    let source = "class Animal { string name }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Class);
    assert_eq!(tokens[1].token, Token::Identifier("Animal".to_string()));
}

#[test]
fn test_try_catch() {
    let source = "try { risky(); } catch e : Error { handle(e); }";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Try));
    assert!(tokens.iter().any(|t| t.token == Token::Catch));
}

#[test]
fn test_spawn_expression() {
    let source = "spawn fetchUser(123);";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Spawn));
    assert!(tokens
        .iter()
        .any(|t| t.token == Token::Identifier("fetchUser".to_string())));
}

#[test]
fn test_defer_statement() {
    let source = "defer { drop ptr; }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Defer);
    assert_eq!(tokens[1].token, Token::LBrace);
}

#[test]
fn test_use_statement() {
    let source = "use std::io::println;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Use);
    assert_eq!(tokens[1].token, Token::Identifier("std".to_string()));
    assert_eq!(tokens[2].token, Token::ColonColon);
    assert_eq!(tokens[3].token, Token::Identifier("io".to_string()));
    assert_eq!(tokens[4].token, Token::ColonColon);
    assert_eq!(tokens[5].token, Token::Identifier("println".to_string()));
    assert_eq!(tokens[6].token, Token::Semicolon);
}

#[test]
fn test_function_with_multiple_params() {
    let source = "fn add(a: i32, b: i32) : i32 { return a + b; }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Fn);
    assert_eq!(tokens[1].token, Token::Identifier("add".to_string()));
    assert_eq!(tokens[2].token, Token::LParen);
    assert_eq!(tokens[3].token, Token::Identifier("a".to_string()));
    assert_eq!(tokens[4].token, Token::Colon);
    assert_eq!(tokens[5].token, Token::TypeI32);
    assert_eq!(tokens[6].token, Token::Comma);
    assert_eq!(tokens[7].token, Token::Identifier("b".to_string()));
    assert_eq!(tokens[8].token, Token::Colon);
    assert_eq!(tokens[9].token, Token::TypeI32);
    assert_eq!(tokens[10].token, Token::RParen);
    assert_eq!(tokens[11].token, Token::Colon);
    assert_eq!(tokens[12].token, Token::TypeI32);
}

#[test]
fn test_arrow_function() {
    let source = "(x, y) => x + y";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::LParen);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Comma);
    assert_eq!(tokens[3].token, Token::Identifier("y".to_string()));
    assert_eq!(tokens[4].token, Token::RParen);
    assert_eq!(tokens[5].token, Token::FatArrow);
}

#[test]
fn test_match_expression() {
    let source = "match value { 1 => print(\"one\"), 2 => print(\"two\") }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Match);
    assert!(tokens.iter().any(|t| t.token == Token::FatArrow));
}

#[test]
fn test_null_pointer() {
    let source = "ptr<int> ptr = null;";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Ptr));
    assert!(tokens.iter().any(|t| t.token == Token::Null));
}

#[test]
fn test_new_instance() {
    let source = "MyClass obj = new MyClass();";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::New));
    assert!(tokens
        .iter()
        .any(|t| t.token == Token::Identifier("MyClass".to_string())));
}

#[test]
fn test_array_indexing() {
    let source = "array[5];";
    let tokens = tokenize(source).unwrap();
    assert!(tokens
        .iter()
        .any(|t| t.token == Token::Identifier("array".to_string())));
    assert!(tokens.iter().any(|t| t.token == Token::LBracket));
    assert!(tokens.iter().any(|t| t.token == Token::IntLiteral(5)));
    assert!(tokens.iter().any(|t| t.token == Token::RBracket));
}

#[test]
fn test_generic_type() {
    let source = "ArrayList<i32> list;";
    let tokens = tokenize(source).unwrap();
    assert!(tokens
        .iter()
        .any(|t| t.token == Token::Identifier("ArrayList".to_string())));
    assert!(tokens.iter().any(|t| t.token == Token::Less));
    assert!(tokens.iter().any(|t| t.token == Token::TypeI32));
    assert!(tokens.iter().any(|t| t.token == Token::Greater));
}

#[test]
fn test_annotation() {
    let source = "@deprecated fn old() : void {}";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::At);
    assert_eq!(tokens[1].token, Token::Identifier("deprecated".to_string()));
}

#[test]
fn test_type_annotation() {
    let source = "bool x = true;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::TypeBoolean);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Assign);
    assert_eq!(tokens[3].token, Token::True);
}

#[test]
fn test_complex_expression_with_all_ops() {
    let source = "(a + b) * (c - d) / (e % f);";
    let tokens = tokenize(source).unwrap();
    let has_parens = tokens.iter().any(|t| t.token == Token::LParen);
    let has_ops = tokens.iter().any(|t| t.token == Token::Plus)
        && tokens.iter().any(|t| t.token == Token::Star)
        && tokens.iter().any(|t| t.token == Token::Minus);
    assert!(has_parens && has_ops);
}

#[test]
fn test_string_interpolation_basic() {
    let source = r#""Hello ${name}!""#;
    let tokens = tokenize(source).unwrap();
    let Token::StringLiteral(text) = &tokens[0].token else {
        panic!("a string is one token, holes included: {tokens:?}");
    };
    let hole = Hole {
        code: "name".into(),
        written: 9..13,
    };
    assert_eq!(
        text.parts(),
        [
            TextPart::Plain("Hello ".into()),
            TextPart::Hole(hole),
            TextPart::Plain("!".into()),
        ]
    );
}

#[test]
fn test_character_literal() {
    let source = "char ch = 'A';";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::TypeChar);
    assert_eq!(tokens[1].token, Token::Identifier("ch".to_string()));
    assert_eq!(tokens[2].token, Token::Assign);
    assert_eq!(tokens[3].token, Token::CharLiteral('A'));
}

#[test]
fn test_float_type_operations() {
    let source = "const f64 pi = 3.14159;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Const);
    assert_eq!(tokens[1].token, Token::TypeF64);
    assert_eq!(tokens[2].token, Token::Identifier("pi".to_string()));
    assert_eq!(tokens[3].token, Token::Assign);
    assert_eq!(tokens[4].token, Token::FloatLiteral(3.14159));
}

#[test]
fn test_all_axle_types() {
    let source = "i8 a; i16 b; i32 c; i64 d; f32 e; f64 f;";
    let tokens = tokenize(source).unwrap();
    let has_all = tokens.iter().any(|t| t.token == Token::TypeI8)
        && tokens.iter().any(|t| t.token == Token::TypeI16)
        && tokens.iter().any(|t| t.token == Token::TypeI32)
        && tokens.iter().any(|t| t.token == Token::TypeI64)
        && tokens.iter().any(|t| t.token == Token::TypeF32)
        && tokens.iter().any(|t| t.token == Token::TypeF64);
    assert!(has_all);
}
