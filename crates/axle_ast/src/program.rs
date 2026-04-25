use crate::declaration::Declaration;
use axle_diagnostics::Span;

/// Root of the AST: a program is a list of top-level declarations.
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
