/// Unified error display across all compilation passes.

pub fn print_lex_errors(path: &str, source: &str, errors: &[axle_lexer::LexError]) {
    for error in errors {
        let (line, col) = span_to_line_col(source, error.span.start as u32);
        eprintln!(
            "error[LEX]: {}\n  --> {}:{}:{}",
            error.message, path, line, col
        );
    }
}

pub fn print_parse_errors(path: &str, source: &str, errors: &[axle_parser::ParseError]) {
    for error in errors {
        let (line, col) = span_to_line_col(source, error.span.start);
        eprintln!(
            "error[PARSE]: {}\n  --> {}:{}:{}",
            error.message, path, line, col
        );
        if let Some(hint) = &error.hint {
            eprintln!("  hint: {}", hint);
        }
    }
}

pub fn print_semantic_errors(
    path: &str,
    source: &str,
    errors: &[axle_sema::SemanticError],
) {
    for error in errors {
        let (line, col) = span_to_line_col(source, error.span.start);
        eprintln!(
            "error[SEMA]: {}\n  --> {}:{}:{}",
            error.message, path, line, col
        );
        if let Some(hint) = &error.hint {
            eprintln!("  hint: {}", hint);
        }
    }
}

pub fn print_safety_errors(path: &str, source: &str, errors: &[axle_safety::SafetyError]) {
    for error in errors {
        let message = error.message();
        let span = error.span();
        let (line, col) = span_to_line_col(source, span.start);
        eprintln!(
            "error[SAFETY]: {}\n  --> {}:{}:{}",
            message, path, line, col
        );
        if let Some(hint) = error.hint() {
            eprintln!("  hint: {}", hint);
        }
    }
}

pub fn print_codegen_errors(path: &str, source: &str, errors: &[axle_codegen::CodegenError]) {
    for error in errors {
        let message = error.message();
        match error.span() {
            Some(span) => {
                let (line, col) = span_to_line_col(source, span.start);
                eprintln!(
                    "error[CODEGEN]: {}\n  --> {}:{}:{}",
                    message, path, line, col
                );
            }
            None => {
                eprintln!("error[CODEGEN]: {}", message);
            }
        }
        if let Some(hint) = error.hint() {
            eprintln!("  hint: {}", hint);
        }
    }
}

/// Convert byte offset to line:column (1-indexed).
fn span_to_line_col(source: &str, offset: u32) -> (usize, usize) {
    let offset = offset as usize;
    let (mut line, mut col) = (1, 1);
    for (i, ch) in source.chars().enumerate() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
