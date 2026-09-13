use axle_diagnostics::Span;

use crate::declaration::Declaration;

/// Root of the AST: a program is a list of top-level declarations.
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
    pub span: Span,
    /// Native libraries this source names in an `extern "C" from "lib" { … }`
    /// block, in the order written.
    ///
    /// The block's whole difference from writing each declaration out is
    /// that it says where the symbols come from, and that answer belongs
    /// on the link line. Carried here rather than on each declaration
    /// because it is a property of the source, and because the linker
    /// wants it once.
    pub link_libs: Vec<String>,
}

impl Program {
    pub fn new(declarations: Vec<Declaration>, span: Span) -> Self {
        Self {
            declarations,
            span,
            link_libs: Vec::new(),
        }
    }

    /// The same, with the libraries an `extern "C" from` block named.
    pub fn with_link_libs(
        declarations: Vec<Declaration>,
        span: Span,
        link_libs: Vec<String>,
    ) -> Self {
        Self {
            declarations,
            span,
            link_libs,
        }
    }

    pub fn empty(span: Span) -> Self {
        Self {
            declarations: vec![],
            span,
            link_libs: Vec::new(),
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
