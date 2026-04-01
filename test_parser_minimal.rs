// Minimal test to debug parser stack overflow
use axle_lexer::tokenize;
use axle_parser::Parser;
use std::panic;

fn main() {
    // Set a custom panic hook to catch stack overflow
    panic::set_hook(Box::new(|panic_info| {
        println!("PANIC: {:?}", panic_info);
    }));

    println!("=== PARSER MINIMAL TEST ===\n");

    // Test 1: Tokenize
    println!("Test 1: Tokenizing '42'");
    match tokenize("42") {
        Ok(tokens) => {
            println!("✓ Success: {} tokens", tokens.len());
            for (i, spanned) in tokens.iter().enumerate() {
                println!("  [{}] {:?}", i, spanned.token);
            }
        }
        Err(e) => {
            println!("✗ Error: {:?}", e);
            return;
        }
    }

    // Test 2: Create parser
    println!("\nTest 2: Creating parser for '42'");
    let tokens = match tokenize("42") {
        Ok(t) => t,
        Err(_) => return,
    };

    let mut parser = Parser::new(tokens);
    println!("✓ Parser created");
    println!("  - Current pos: {}", parser.pos());
    println!("  - Current token: {:?}", parser.peek());

    // Test 3: Try parse_expression
    println!("\nTest 3: Calling parse_expression()");

    match parser.parse_expression() {
        Ok(expr) => {
            println!("✓ Success: {:?}", expr.kind);
        }
        Err(e) => {
            println!("✗ Parse error: {:?}", e);
        }
    }
}
