//! Basic-block nodes and their `BlockId` handle.

use axle_ast::{Statement, StatementKind};

/// Unique identifier for a basic block within a CFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(usize);

impl BlockId {
    pub const fn new(id: usize) -> Self {
        Self(id)
    }
}

/// A basic block: sequence of statements with clear entry/exit (no internal branches).
#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub id: BlockId,
    pub statements: Vec<Statement>,
    pub successors: Vec<BlockId>,
    pub predecessors: Vec<BlockId>,
}

impl BasicBlock {
    pub(super) fn new(id: BlockId) -> Self {
        Self {
            id,
            statements: Vec::new(),
            successors: Vec::new(),
            predecessors: Vec::new(),
        }
    }

    /// Add a statement to this block.
    pub(super) fn add_statement(&mut self, stmt: Statement) {
        self.statements.push(stmt);
    }

    /// Check if this block ends with a return statement.
    pub(super) fn ends_with_return(&self) -> bool {
        self.statements
            .last()
            .map(|stmt| matches!(stmt.kind, StatementKind::Return(_)))
            .unwrap_or(false)
    }
}
