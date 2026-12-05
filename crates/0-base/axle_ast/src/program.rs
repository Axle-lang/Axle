use axle_diagnostics::Span;

use crate::declaration::{Declaration, EmptyExternBlock};

/// Root of the AST: a program is a list of top-level declarations.
///
/// The native libraries an `extern "C" from "lib" { … }` block names are not
/// carried here: each imported function records its own `extern_from`, and
/// sema derives the link line from the declarations that survive target
/// selection. The one block that has no function to record it on — an empty
/// one — is listed in [`Program::empty_extern_blocks`].
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
    pub span: Span,
    /// The `extern … from` blocks that declared nothing, in source order.
    /// Kept so a consumer that prints the tree back does not delete a block the
    /// author wrote; nothing in sema or codegen reads it.
    pub empty_extern_blocks: Vec<EmptyExternBlock>,
}

impl Program {
    pub fn new(declarations: Vec<Declaration>, span: Span) -> Self {
        Self {
            declarations,
            span,
            empty_extern_blocks: Vec::new(),
        }
    }

    /// This program, recording the blocks that declared nothing.
    pub fn with_empty_extern_blocks(self, empty_extern_blocks: Vec<EmptyExternBlock>) -> Self {
        Self {
            empty_extern_blocks,
            ..self
        }
    }

    pub fn empty(span: Span) -> Self {
        Self::new(vec![], span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_program_creation() {
        let program = Program::empty(Span::new(0, 0));
        assert!(program.declarations.is_empty());
        assert!(program.empty_extern_blocks.is_empty());
    }
}
