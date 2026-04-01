use axle_lexer::tokenize;
use std::fs;
use std::path::PathBuf;

fn get_samples_dir() -> Option<PathBuf> {
    // Try multiple possible paths relative to CARGO_MANIFEST_DIR
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // Path from test/samples.rs
    let path1 = base.parent()?.parent()?.join("tests/lexer_samples");
    if path1.exists() {
        return Some(path1);
    }

    // Alternative path
    let path2 = base
        .parent()?
        .parent()?
        .parent()?
        .join("tests/lexer_samples");
    if path2.exists() {
        return Some(path2);
    }

    None
}

#[test]
fn test_all_samples_lexable() {
    let samples_dir = match get_samples_dir() {
        Some(dir) => dir,
        None => {
            // Skip test if samples directory is not found
            println!("Samples directory not found, skipping test");
            return;
        }
    };

    let mut sample_files: Vec<_> = fs::read_dir(&samples_dir)
        .expect("Failed to read samples directory")
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.extension().map(|ext| ext == "nx").unwrap_or(false) {
                Some(path)
            } else {
                None
            }
        })
        .collect();

    sample_files.sort();

    let mut successful = 0;
    let mut failed = Vec::new();

    for sample_path in sample_files {
        let filename = sample_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();

        match fs::read_to_string(&sample_path) {
            Ok(source) => match tokenize(&source) {
                Ok(tokens) => {
                    println!("✓ {} — {} tokens", filename, tokens.len());
                    successful += 1;
                }
                Err(errors) => {
                    println!("✗ {} — lexer errors:", filename);
                    for error in errors {
                        println!("  {}", error);
                    }
                    failed.push(filename);
                }
            },
            Err(e) => {
                println!("✗ {} — IO error: {}", filename, e);
                failed.push(filename);
            }
        }
    }

    println!("\n━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    println!(
        "Samples: {} successful, {} failed",
        successful,
        failed.len()
    );

    assert!(failed.is_empty(), "Failed samples: {:?}", failed);
}

#[test]
fn test_sample_hello_world() {
    let source = r#"
/// Classic Hello World program
function main() : void {
    print("Hello, Axle!");
}
"#;

    let tokens = tokenize(source).unwrap();
    assert!(!tokens.is_empty());
    println!("Hello World sample produced {} tokens", tokens.len());
}

#[test]
fn test_sample_with_all_types() {
    let source = r#"
function demo() : void {
    var i8_val: i8 = 127;
    var i16_val: i16 = 32767;
    var i32_val: i32 = 2147483647;
    var i64_val: i64 = 9223372036854775807;

    var u8_val: u8 = 255;
    var u16_val: u16 = 65535;
    var u32_val: u32 = 4294967295;
    var u64_val: u64 = 18446744073709551615;

    var f32_val: f32 = 3.14;
    var f64_val: f64 = 2.718;

    var bool_val: bool = true;
    var char_val: char = 'A';
    var string_val: string = "Hello";
    var void_val: void;
}
"#;

    let tokens = tokenize(source).unwrap();
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeI8)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeI64)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeU8)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeF64)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeBool)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeChar)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::TypeString)));
}

#[test]
fn test_sample_complex_tokens() {
    let source = r#"
function fibonacci(n: i32) : i64 throws {
    if (n <= 1) {
        return n;
    }
    return fibonacci(n - 1) + fibonacci(n - 2);
}

class Calculator {
    function main() : void {
        try {
            for i in 0..20 {
                var result = fibonacci(i);
                print(result);
            }
        } catch (e) {
            print("Error");
        }
    }
}
"#;

    let tokens = tokenize(source).unwrap();

    // Verify key keywords are present
    let token_strs: Vec<_> = tokens.iter().map(|t| format!("{:?}", t.token)).collect();

    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::Function)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::Class)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::If)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::For)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::Try)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::Catch)));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.token, axle_lexer::Token::Throws)));

    println!("Complex sample produced {} tokens", tokens.len());
}
