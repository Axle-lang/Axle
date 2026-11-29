use axle_lexer::{tokenize, Token};

fn assert_lex(input: &str, expected_token: Token) {
    let tokens = tokenize(input).unwrap();
    assert_eq!(
        tokens[0].token, expected_token,
        "Input '{}' produced {:?}, expected {:?}",
        input, tokens[0].token, expected_token
    );
}

#[test]
fn test_arithmetic_operators() {
    assert_lex("+", Token::Plus);
    assert_lex("-", Token::Minus);
    assert_lex("*", Token::Star);
    assert_lex("/", Token::Slash);
    assert_lex("%", Token::Percent);
}

#[test]
fn test_assignment_operators() {
    assert_lex("=", Token::Assign);
    assert_lex("+=", Token::PlusAssign);
    assert_lex("-=", Token::MinusAssign);
    assert_lex("*=", Token::StarAssign);
    assert_lex("/=", Token::SlashAssign);
    assert_lex("%=", Token::PercentAssign);
    assert_lex("&=", Token::AmpAssign);
    assert_lex("|=", Token::PipeAssign);
    assert_lex("^=", Token::CaretAssign);
    assert_lex("<<=", Token::ShlAssign);
    assert_lex(">>=", Token::ShrAssign);
    assert_lex("&&=", Token::AndAssign);
    assert_lex("||=", Token::OrAssign);
    assert_lex("??=", Token::CoalesceAssign);
}

#[test]
fn test_comparison_operators() {
    assert_lex("==", Token::EqEq);
    assert_lex("===", Token::StrictEqEq);
    assert_lex("!=", Token::NotEq);
    assert_lex("<", Token::Less);
    assert_lex("<=", Token::LessEq);
    assert_lex(">", Token::Greater);
    assert_lex(">=", Token::GreaterEq);
}

#[test]
fn test_logical_operators() {
    assert_lex("!", Token::Not);
    assert_lex("&&", Token::And);
    assert_lex("||", Token::Or);
}

#[test]
fn test_bitwise_operators() {
    assert_lex("&", Token::Ampersand);
    assert_lex("|", Token::Pipe);
    assert_lex("^", Token::Caret);
    assert_lex("~", Token::Tilde);
    assert_lex("<<", Token::ShiftLeft);
    assert_lex(">>", Token::ShiftRight);
    assert_lex(">>>", Token::UShiftRight);
}

/// Maximal munch: logos builds a longest-match DFA, so a run of `>`
/// resolves to the longest token first — `>>>` over `>>` over `>` —
/// and `>>>=` over `>>>`. This is the correctness pivot of the `>>>`
/// addition: it must not steal the generic-close `>>` or the `>>=`
/// compound.
#[test]
fn test_ushift_maximal_munch() {
    assert_lex(">>>", Token::UShiftRight);
    assert_lex(">>>=", Token::UShrAssign);
}

/// A bare `a >>> b` lexes as `[a, >>>, b]` — three tokens, the shift
/// claiming all three `>`.
#[test]
fn test_ushift_in_expression_lexes_as_one_op() {
    let toks: Vec<Token> = tokenize("a >>> b")
        .unwrap()
        .into_iter()
        .map(|t| t.token)
        .filter(|t| *t != Token::Eof)
        .collect();
    assert_eq!(
        toks,
        vec![
            Token::Identifier("a".into()),
            Token::UShiftRight,
            Token::Identifier("b".into()),
        ],
    );
}

/// The generic close `Map<K, ArrayList<i64>>` must still produce the
/// `>>` (or two `>`) the parser splits — not a `>>>` swallowing an
/// adjacent `>`. Here the trailing run is exactly two `>`, so the
/// longest token is `>>` (generic close), never `>>>`.
#[test]
fn test_generic_double_close_unaffected_by_ushift() {
    let toks: Vec<Token> = tokenize("Map<K, ArrayList<i64>>")
        .unwrap()
        .into_iter()
        .map(|t| t.token)
        .collect();
    assert!(
        toks.contains(&Token::ShiftRight) && !toks.contains(&Token::UShiftRight),
        "generic double-close must lex as `>>`, never `>>>` — got {:?}",
        toks,
    );
}

#[test]
fn test_increment_operators() {
    assert_lex("++", Token::PlusPlus);
    assert_lex("--", Token::MinusMinus);
}

#[test]
fn test_delimiters() {
    assert_lex("(", Token::LParen);
    assert_lex(")", Token::RParen);
    assert_lex("{", Token::LBrace);
    assert_lex("}", Token::RBrace);
    assert_lex("[", Token::LBracket);
    assert_lex("]", Token::RBracket);
}

#[test]
fn test_punctuation() {
    assert_lex(";", Token::Semicolon);
    assert_lex(":", Token::Colon);
    assert_lex(",", Token::Comma);
    assert_lex(".", Token::Dot);
}

#[test]
fn test_special_operators() {
    assert_lex("?.", Token::SafeNav);
    assert_lex("=>", Token::FatArrow);
    assert_lex("?", Token::Question);
    assert_lex("@", Token::At);
}

#[test]
fn test_operator_priority() {
    // Test that multi-char operators have priority over single-char
    let tokens = tokenize("==").unwrap();
    assert_eq!(tokens[0].token, Token::EqEq);
    assert_eq!(tokens.len(), 2); // EqEq + EOF, not Assign + Assign

    // `===` beats `==`, which beats `=` — the longest match wins, so the
    // strict comparison is one token and not `==` followed by `=`.
    let tokens = tokenize("===").unwrap();
    assert_eq!(tokens[0].token, Token::StrictEqEq);
    assert_eq!(tokens.len(), 2);

    let tokens = tokenize("!=").unwrap();
    assert_eq!(tokens[0].token, Token::NotEq);
    assert_eq!(tokens.len(), 2);

    // `!==` is one token, not `!=` followed by `=`.
    let tokens = tokenize("!==").unwrap();
    assert_eq!(tokens[0].token, Token::StrictNotEq);
    assert_eq!(tokens.len(), 2);

    let tokens = tokenize("&&").unwrap();
    assert_eq!(tokens[0].token, Token::And);
    assert_eq!(tokens.len(), 2);

    let tokens = tokenize("||").unwrap();
    assert_eq!(tokens[0].token, Token::Or);
    assert_eq!(tokens.len(), 2);

    // The three-char compounds must outrank their two-char prefixes.
    let tokens = tokenize("&&=").unwrap();
    assert_eq!(tokens[0].token, Token::AndAssign);
    assert_eq!(tokens.len(), 2);

    let tokens = tokenize("||=").unwrap();
    assert_eq!(tokens[0].token, Token::OrAssign);
    assert_eq!(tokens.len(), 2);

    let tokens = tokenize("??=").unwrap();
    assert_eq!(tokens[0].token, Token::CoalesceAssign);
    assert_eq!(tokens.len(), 2);
}

#[test]
fn test_operators_with_spaces() {
    let tokens = tokenize("a + b").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("a".to_string()));
    assert_eq!(tokens[1].token, Token::Plus);
    assert_eq!(tokens[2].token, Token::Identifier("b".to_string()));
}

#[test]
fn test_complex_expression() {
    let tokens = tokenize("x = a + b * c;").unwrap();
    assert_eq!(tokens[0].token, Token::Identifier("x".to_string()));
    assert_eq!(tokens[1].token, Token::Assign);
    assert_eq!(tokens[2].token, Token::Identifier("a".to_string()));
    assert_eq!(tokens[3].token, Token::Plus);
    assert_eq!(tokens[4].token, Token::Identifier("b".to_string()));
    assert_eq!(tokens[5].token, Token::Star);
    assert_eq!(tokens[6].token, Token::Identifier("c".to_string()));
    assert_eq!(tokens[7].token, Token::Semicolon);
}
