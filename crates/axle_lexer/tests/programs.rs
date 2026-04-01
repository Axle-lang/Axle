use axle_lexer::{tokenize, Token};

#[test]
fn test_simple_function() {
    let source = "function main() : void { return; }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Function);
    assert_eq!(tokens[1].token, Token::Identifier("main".to_string()));
    assert_eq!(tokens[2].token, Token::LParen);
    assert_eq!(tokens[3].token, Token::RParen);
    assert_eq!(tokens[4].token, Token::Colon);
    assert_eq!(tokens[5].token, Token::Void);
    assert_eq!(tokens[6].token, Token::LBrace);
}

#[test]
fn test_variable_declaration() {
    let source = "var x: i32 = 42;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Var);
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
    let source = "for i in 0..10 { print(i); }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::For);
    assert_eq!(tokens[1].token, Token::Identifier("i".to_string()));
    assert_eq!(tokens[2].token, Token::In);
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
fn test_struct_declaration() {
    let source = "struct Point { x: f64, y: f64 }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Struct);
    assert_eq!(tokens[1].token, Token::Identifier("Point".to_string()));
    assert_eq!(tokens[2].token, Token::LBrace);
}

#[test]
fn test_class_declaration() {
    let source = "class Animal { var name: string }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Class);
    assert_eq!(tokens[1].token, Token::Identifier("Animal".to_string()));
}

#[test]
fn test_try_catch() {
    let source = "try { risky(); } catch (e) { handle(e); }";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Try));
    assert!(tokens.iter().any(|t| t.token == Token::Catch));
}

#[test]
fn test_spawn_expression() {
    let source = "var result = spawn fetchUser(123);";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Spawn));
    assert!(tokens
        .iter()
        .any(|t| t.token == Token::Identifier("fetchUser".to_string())));
}

#[test]
fn test_defer_statement() {
    let source = "defer { free(ptr); }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Defer);
    assert_eq!(tokens[1].token, Token::LBrace);
}

#[test]
fn test_import_statement() {
    let source = "import { sqrt, pow } from \"math\";";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Import);
    assert_eq!(tokens[1].token, Token::LBrace);
    assert_eq!(tokens[2].token, Token::Identifier("sqrt".to_string()));
    assert_eq!(tokens[3].token, Token::Comma);
    assert_eq!(tokens[4].token, Token::Identifier("pow".to_string()));
    assert_eq!(tokens[5].token, Token::RBrace);
    assert_eq!(tokens[6].token, Token::From);
    assert_eq!(tokens[7].token, Token::StringLiteral("math".to_string()));
}

#[test]
fn test_function_with_multiple_params() {
    let source = "function add(a: i32, b: i32) : i32 { return a + b; }";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Function);
    assert_eq!(tokens[1].token, Token::Identifier("add".to_string()));
    assert_eq!(tokens[2].token, Token::LParen);
    assert_eq!(tokens[3].token, Token::Identifier("a".to_string()));
    assert_eq!(tokens[4].token, Token::Colon);
    assert_eq!(tokens[5].token, Token::TypeI32);
    assert_eq!(tokens[6].token, Token::Comma);
    assert_eq!(tokens[7].token, Token::Identifier("b".to_string()));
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
    let source = "var ptr: ptr<i32> = null;";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::Ptr));
    assert!(tokens.iter().any(|t| t.token == Token::Null));
}

#[test]
fn test_new_instance() {
    let source = "var obj = new MyClass();";
    let tokens = tokenize(source).unwrap();
    assert!(tokens.iter().any(|t| t.token == Token::New));
    assert!(tokens
        .iter()
        .any(|t| t.token == Token::Identifier("MyClass".to_string())));
}

#[test]
fn test_array_indexing() {
    let source = "var item = array[5];";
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
    let source = "var list: ArrayList<i32>;";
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
    let source = "@deprecated function old() : void {}";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::At);
    assert_eq!(tokens[1].token, Token::Identifier("deprecated".to_string()));
}

#[test]
fn test_type_annotation() {
    let source = "var x: bool = true;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[2].token, Token::Colon);
    assert_eq!(tokens[3].token, Token::TypeBool);
    assert_eq!(tokens[4].token, Token::Assign);
    assert_eq!(tokens[5].token, Token::True);
}

#[test]
fn test_complex_expression_with_all_ops() {
    let source = "var result = (a + b) * (c - d) / (e % f);";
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
    // Parser will handle interpolation, lexer just returns the whole string
    assert_eq!(
        tokens[0].token,
        Token::StringLiteral("Hello ${name}!".to_string())
    );
}

#[test]
fn test_character_literal() {
    let source = "var ch: char = 'A';";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[2].token, Token::Colon);
    assert_eq!(tokens[3].token, Token::TypeChar);
    assert_eq!(tokens[5].token, Token::CharLiteral('A'));
}

#[test]
fn test_float_type_operations() {
    let source = "var pi: f64 = 3.14159;";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[2].token, Token::Colon);
    assert_eq!(tokens[3].token, Token::TypeF64);
    assert_eq!(tokens[5].token, Token::FloatLiteral(3.14159));
}

#[test]
fn test_all_int_types() {
    let source = "var a: i8; var b: i16; var c: i32; var d: i64; var e: u8; var f: u16; var g: u32; var h: u64;";
    let tokens = tokenize(source).unwrap();
    let has_all = tokens.iter().any(|t| t.token == Token::TypeI8)
        && tokens.iter().any(|t| t.token == Token::TypeI16)
        && tokens.iter().any(|t| t.token == Token::TypeI32)
        && tokens.iter().any(|t| t.token == Token::TypeI64)
        && tokens.iter().any(|t| t.token == Token::TypeU8)
        && tokens.iter().any(|t| t.token == Token::TypeU16)
        && tokens.iter().any(|t| t.token == Token::TypeU32)
        && tokens.iter().any(|t| t.token == Token::TypeU64);
    assert!(has_all);
}
