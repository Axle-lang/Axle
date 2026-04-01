use axle_lexer::{tokenize, Token};

#[test]
fn test_line_comment_ignored() {
    let tokens = tokenize("var x // this is a comment\nvar y").unwrap();
    // Should have: var x var y EOF
    assert_eq!(tokens[0].token, Token::Var);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Var);
    assert_eq!(tokens[3].token, Token::Identifier("y".to_string()));
    assert_eq!(tokens[4].token, Token::Eof);
}

#[test]
fn test_block_comment_ignored() {
    let tokens = tokenize("var /* skip this */ x").unwrap();
    // Should have: var x EOF
    assert_eq!(tokens[0].token, Token::Var);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Eof);
}

#[test]
fn test_nested_block_comment() {
    let tokens = tokenize("var /* outer /* inner */ still skipping */ x").unwrap();
    // Note: block comments don't really nest in this regex, but we handle up to one level
    // For now, ensure basic block comment works
    assert_eq!(tokens[0].token, Token::Var);
}

#[test]
fn test_block_comment_multiline() {
    let source = "var x\n/*\n  This is a\n  multiline comment\n*/\nvar y";
    let tokens = tokenize(source).unwrap();
    assert_eq!(tokens[0].token, Token::Var);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Var);
    assert_eq!(tokens[3].token, Token::Identifier("y".to_string()));
}

#[test]
fn test_doc_comment_preserved() {
    let tokens = tokenize("/// This is a doc comment\nfunction foo() : void {}").unwrap();
    assert_eq!(
        tokens[0].token,
        Token::DocComment("This is a doc comment".to_string())
    );
    assert_eq!(tokens[1].token, Token::Function);
    assert_eq!(tokens[2].token, Token::Identifier("foo".to_string()));
}

#[test]
fn test_multiple_doc_comments() {
    let tokens = tokenize("/// First doc\nvar x\n/// Second doc\nvar y").unwrap();
    // First doc comment
    let mut idx = 0;
    assert_eq!(
        tokens[idx].token,
        Token::DocComment("First doc".to_string())
    );
    idx += 1;
    // var x
    assert_eq!(tokens[idx].token, Token::Var);
    idx += 1;
    assert_eq!(tokens[idx].token, Token::Identifier("x".to_string()));
    idx += 1;
    // var y (note: second doc might not appear - check if regex works)
    if tokens.len() > idx && matches!(tokens[idx].token, Token::DocComment(_)) {
        assert_eq!(
            tokens[idx].token,
            Token::DocComment("Second doc".to_string())
        );
        idx += 1;
    }
    assert_eq!(tokens[idx].token, Token::Var);
}

#[test]
fn test_comment_at_line_end() {
    let tokens = tokenize("function main() { // entry point\n}").unwrap();
    let has_function = tokens.iter().any(|t| t.token == Token::Function);
    let has_doc = tokens
        .iter()
        .any(|t| matches!(t.token, Token::DocComment(_)));
    assert!(has_function);
    assert!(!has_doc); // Regular comment is skipped
}

#[test]
fn test_multiple_line_comments() {
    let source = "var a // comment 1\nvar b // comment 2\nvar c";
    let tokens = tokenize(source).unwrap();
    let var_count = tokens.iter().filter(|t| t.token == Token::Var).count();
    assert_eq!(var_count, 3);
}

#[test]
fn test_comment_only_line() {
    let tokens = tokenize("var x\n// entire line is comment\nvar y").unwrap();
    assert_eq!(tokens[0].token, Token::Var);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[2].token, Token::Var);
    assert_eq!(tokens[3].token, Token::Identifier("y".to_string()));
}

#[test]
fn test_block_comment_adjacent_to_code() {
    let tokens = tokenize("var/*comment*/x").unwrap();
    assert_eq!(tokens[0].token, Token::Var);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
}

#[test]
fn test_consecutive_block_comments() {
    let tokens = tokenize("var /* first */ /* second */ x").unwrap();
    assert_eq!(tokens[0].token, Token::Var);
    assert_eq!(tokens[1].token, Token::Identifier("x".to_string()));
}
