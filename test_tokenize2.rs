use axle_lexer::tokenize;

fn main() {
    match tokenize("ptr<int> ptr = malloc(10);") {
        Ok(tokens) => {
            for (i, t) in tokens.iter().enumerate() {
                println!("{}: {:?}", i, t);
            }
        },
        Err(e) => {
            for err in e {
                println!("Error: {}", err);
            }
        }
    }
}
