use axle_lexer::tokenize;

fn main() {
    match tokenize("shared_data<int> shared;") {
        Ok(tokens) => {
            for t in tokens {
                println!("{:?}", t);
            }
        },
        Err(e) => {
            for err in e {
                println!("Error: {}", err);
            }
        }
    }
}
