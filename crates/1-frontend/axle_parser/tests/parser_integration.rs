//! Integration tests for Axle parser.

use axle_parser::parse;

#[test]
fn test_parse_empty_program() {
    let tokens = vec![];
    let result = parse(tokens);
    match result {
        Ok(program) => {
            assert_eq!(program.declarations.len(), 0);
        }
        Err(_) => panic!("Failed to parse empty program"),
    }
}
