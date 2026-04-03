use axle_lexer::tokenize;
use axle_parser::Parser;

fn main() {
    match tokenize("ptr<int> ptr = malloc(10);") {
        Ok(tokens) => {
            println!("Tokens:");
            for (i, t) in tokens.iter().enumerate() {
                println!("  {}: {:?}", i, t);
            }
            let mut parser = Parser::new(tokens);
            match parser.parse() {
                Ok(program) => println!("\nParse succeeded"),
                Err(e) => {
                    println!("\nParse failed:");
                    for err in e {
                        println!("  {}", err);
                    }
                }
            }
        },
        Err(e) => {
            for err in e {
                println!("Lex Error: {}", err);
            }
        }
    }
}
