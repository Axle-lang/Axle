use axle_diagnostics::Span;

use crate::declaration::Declaration;

/// Root of the AST: a program is a list of top-level declarations.
///
/// The native libraries an `extern "C" from "lib" { … }` block names are not
/// carried here: each imported function records its own `extern_from`, and
/// sema derives the link line from the declarations that survive target
/// selection.
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
    pub span: Span,
}

impl Program {
    pub fn new(declarations: Vec<Declaration>, span: Span) -> Self {
        Self { declarations, span }
    }

    pub fn empty(span: Span) -> Self {
        Self {
            declarations: vec![],
            span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_program_creation() {
        let program = Program::empty(Span::new(0, 0));
        assert!(program.declarations.is_empty());
    }
}
