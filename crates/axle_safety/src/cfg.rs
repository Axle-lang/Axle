//! Control Flow Graph (CFG) representation and construction.
//!
//! The CFG is the foundation for all safety analyses. Each node is a basic block
//! (sequence of statements with no branches). Edges represent control flow between blocks.

use axle_ast::{Block, FunctionDecl, Statement, StatementKind};
use std::collections::HashMap;

/// Unique identifier for a basic block within a CFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(usize);

impl BlockId {
    fn new(id: usize) -> Self {
        Self(id)
    }
}

/// A basic block: sequence of statements with clear entry/exit (no internal branches).
#[derive(Debug, Clone)]
pub struct BasicBlock {
    /// Unique identifier for this block.
    pub id: BlockId,

    /// Statements in this block (linear sequence).
    pub statements: Vec<Statement>,

    /// IDs of blocks that can execute after this one.
    pub successors: Vec<BlockId>,

    /// IDs of blocks that can execute before this one.
    pub predecessors: Vec<BlockId>,
}

impl BasicBlock {
    fn new(id: BlockId) -> Self {
        Self {
            id,
            statements: Vec::new(),
            successors: Vec::new(),
            predecessors: Vec::new(),
        }
    }

    /// Add a statement to this block.
    fn add_statement(&mut self, stmt: Statement) {
        self.statements.push(stmt);
    }

    /// Check if this block ends with a return statement.
    fn ends_with_return(&self) -> bool {
        self.statements
            .last()
            .map(|stmt| matches!(stmt.kind, StatementKind::Return(_)))
            .unwrap_or(false)
    }
}

/// Control Flow Graph representing the execution paths through a function.
#[derive(Debug, Clone)]
pub struct CFG {
    /// All basic blocks in the CFG.
    pub blocks: HashMap<BlockId, BasicBlock>,

    /// ID of the entry block (first block executed).
    pub entry: BlockId,

    /// ID of the exit block (convergence point for all returns).
    pub exit: BlockId,

    /// Total number of blocks created (for ID generation).
    block_counter: usize,
}

impl CFG {
    /// Get a reference to a block by ID.
    pub fn block(&self, id: BlockId) -> Option<&BasicBlock> {
        self.blocks.get(&id)
    }

    /// Get a mutable reference to a block by ID.
    pub fn block_mut(&mut self, id: BlockId) -> Option<&mut BasicBlock> {
        self.blocks.get_mut(&id)
    }

    /// Get all successors of a block.
    pub fn successors(&self, id: BlockId) -> Vec<BlockId> {
        self.block(id)
            .map(|b| b.successors.clone())
            .unwrap_or_default()
    }

    /// Get all predecessors of a block.
    pub fn predecessors(&self, id: BlockId) -> Vec<BlockId> {
        self.block(id)
            .map(|b| b.predecessors.clone())
            .unwrap_or_default()
    }

    /// Get topological order of blocks (useful for forward analysis).
    pub fn topological_order(&self) -> Vec<BlockId> {
        let mut visited = std::collections::HashSet::new();
        let mut order = Vec::new();
        self.topo_dfs(self.entry, &mut visited, &mut order);
        order
    }

    fn topo_dfs(
        &self,
        block: BlockId,
        visited: &mut std::collections::HashSet<BlockId>,
        order: &mut Vec<BlockId>,
    ) {
        if visited.insert(block) {
            if let Some(b) = self.block(block) {
                for &succ in &b.successors {
                    self.topo_dfs(succ, visited, order);
                }
            }
            order.push(block);
        }
    }

    /// Get reverse topological order (useful for backward analysis).
    pub fn reverse_topological_order(&self) -> Vec<BlockId> {
        let mut order = self.topological_order();
        order.reverse();
        order
    }
}

/// Builder for constructing a CFG from a function.
pub struct CfgBuilder {
    cfg: CFG,
    current_block: BlockId,
}

impl CfgBuilder {
    /// Create a new CFG builder.
    pub fn new() -> Self {
        let mut cfg = CFG {
            blocks: HashMap::new(),
            entry: BlockId::new(0),
            exit: BlockId::new(1),
            block_counter: 2,
        };

        // Create entry and exit blocks
        cfg.blocks
            .insert(BlockId::new(0), BasicBlock::new(BlockId::new(0)));
        cfg.blocks
            .insert(BlockId::new(1), BasicBlock::new(BlockId::new(1)));

        let current_block = cfg.entry;

        Self { cfg, current_block }
    }

    /// Build CFG from a function declaration.
    pub fn build_from_function(func: &FunctionDecl) -> CFG {
        let mut builder = Self::new();
        builder.process_block(&func.body);
        builder.build()
    }

    /// Create a new basic block.
    fn new_block(&mut self) -> BlockId {
        let id = BlockId::new(self.cfg.block_counter);
        self.cfg.block_counter += 1;
        self.cfg.blocks.insert(id, BasicBlock::new(id));
        id
    }

    /// Add an edge from `from` to `to`.
    fn add_edge(&mut self, from: BlockId, to: BlockId) {
        if let Some(from_block) = self.cfg.blocks.get_mut(&from) {
            if !from_block.successors.contains(&to) {
                from_block.successors.push(to);
            }
        }
        if let Some(to_block) = self.cfg.blocks.get_mut(&to) {
            if !to_block.predecessors.contains(&from) {
                to_block.predecessors.push(from);
            }
        }
    }

    /// Set the current block being built.
    fn set_current(&mut self, block: BlockId) {
        self.current_block = block;
    }

    /// Add a statement to the current block.
    fn add_statement(&mut self, stmt: Statement) {
        if let Some(block) = self.cfg.blocks.get_mut(&self.current_block) {
            block.add_statement(stmt);
        }
    }

    /// Process a block of statements, handling branching logic.
    fn process_block(&mut self, block: &Block) {
        for stmt in &block.statements {
            self.process_statement(stmt);
        }
    }

    /// Process a single statement, creating branches as needed.
    fn process_statement(&mut self, stmt: &Statement) {
        match &stmt.kind {
            StatementKind::If {
                condition: _,
                then_block,
                else_block,
                else_if,
            } => {
                // Create blocks for then, else, and merge
                let then_block_id = self.new_block();
                let merge_block_id = self.new_block();

                // Add edge from current to then
                self.add_edge(self.current_block, then_block_id);

                // Process then block
                let saved_current = self.current_block;
                self.set_current(then_block_id);
                self.process_block(then_block);
                self.add_edge(self.current_block, merge_block_id);

                // Process else or else_if
                self.set_current(saved_current);
                if let Some(else_if_stmt) = else_if {
                    // Recursive: else_if is another If statement
                    let else_block_id = self.new_block();
                    self.add_edge(saved_current, else_block_id);
                    self.set_current(else_block_id);
                    self.process_statement(else_if_stmt);
                    self.add_edge(self.current_block, merge_block_id);
                } else if let Some(else_block) = else_block {
                    let else_block_id = self.new_block();
                    self.add_edge(saved_current, else_block_id);
                    self.set_current(else_block_id);
                    self.process_block(else_block);
                    self.add_edge(self.current_block, merge_block_id);
                } else {
                    // No else clause: condition can be false, go directly to merge
                    self.add_edge(saved_current, merge_block_id);
                }

                // Continue from merge block
                self.set_current(merge_block_id);
            }

            StatementKind::While { condition: _, body } => {
                // Create loop structure: cond_block -> body_block -> back to cond_block
                // and exit_block for break
                let cond_block_id = self.new_block();
                let body_block_id = self.new_block();
                let exit_block_id = self.new_block();

                // Add edge from current to condition
                self.add_edge(self.current_block, cond_block_id);

                // Condition block goes to body or exit
                self.add_edge(cond_block_id, body_block_id);
                self.add_edge(cond_block_id, exit_block_id);

                // Process body
                self.set_current(body_block_id);
                self.process_block(body);

                // Loop back to condition (unless there's a return/break)
                if !self.current_block_ends_with_return() {
                    self.add_edge(self.current_block, cond_block_id);
                }

                // Continue from exit
                self.set_current(exit_block_id);
            }

            StatementKind::ForLoop {
                init: _,
                condition: _,
                update: _,
                body,
            } => {
                // Similar to While: condition block, body block, back edge
                let cond_block_id = self.new_block();
                let body_block_id = self.new_block();
                let update_block_id = self.new_block();
                let exit_block_id = self.new_block();

                // Edge from current to condition
                self.add_edge(self.current_block, cond_block_id);

                // Condition to body or exit
                self.add_edge(cond_block_id, body_block_id);
                self.add_edge(cond_block_id, exit_block_id);

                // Process body
                self.set_current(body_block_id);
                self.process_block(body);

                // Body to update
                if !self.current_block_ends_with_return() {
                    self.add_edge(self.current_block, update_block_id);
                }

                // Update back to condition
                self.set_current(update_block_id);
                if !self.current_block_ends_with_return() {
                    self.add_edge(self.current_block, cond_block_id);
                }

                // Continue from exit
                self.set_current(exit_block_id);
            }

            StatementKind::ForOf {
                pattern: _,
                iterable: _,
                body,
            }
            | StatementKind::ForIn {
                pattern: _,
                iterable: _,
                body,
            } => {
                // Similar to while: condition (iteration), body, exit
                let iter_block_id = self.new_block();
                let body_block_id = self.new_block();
                let exit_block_id = self.new_block();

                self.add_edge(self.current_block, iter_block_id);
                self.add_edge(iter_block_id, body_block_id);
                self.add_edge(iter_block_id, exit_block_id);

                self.set_current(body_block_id);
                self.process_block(body);

                if !self.current_block_ends_with_return() {
                    self.add_edge(self.current_block, iter_block_id);
                }

                self.set_current(exit_block_id);
            }

            StatementKind::Return(_) => {
                // Add the return statement to current block
                self.add_statement(stmt.clone());

                // Add edge to exit block
                self.add_edge(self.current_block, self.cfg.exit);

                // Create a new unreachable block (dead code after return)
                let unreachable = self.new_block();
                self.set_current(unreachable);
            }

            StatementKind::TryCatch { try_block, catches } => {
                // Try block
                let try_block_id = self.new_block();
                let catch_blocks: Vec<_> = catches.iter().map(|_| self.new_block()).collect();
                let merge_block_id = self.new_block();

                self.add_edge(self.current_block, try_block_id);

                self.set_current(try_block_id);
                self.process_block(try_block);
                let try_exit = self.current_block;

                // Process catch blocks
                for (i, _catch) in catches.iter().enumerate() {
                    self.add_edge(try_block_id, catch_blocks[i]);
                    self.set_current(catch_blocks[i]);
                    // (catch body would be processed if available)
                }

                // Both try exit and all catch exits go to merge
                self.set_current(try_exit);
                self.add_edge(self.current_block, merge_block_id);

                for &catch_exit in &catch_blocks {
                    self.add_edge(catch_exit, merge_block_id);
                }

                self.set_current(merge_block_id);
            }

            StatementKind::Block(inner_block) => {
                self.process_block(inner_block);
            }

            StatementKind::Break | StatementKind::Continue => {
                // These are handled at a higher level for loop control
                self.add_statement(stmt.clone());
            }

            _ => {
                // Regular statement (variable decl, expression, etc.)
                self.add_statement(stmt.clone());
            }
        }
    }

    /// Check if current block ends with return.
    fn current_block_ends_with_return(&self) -> bool {
        self.cfg
            .block(self.current_block)
            .map(|b| b.ends_with_return())
            .unwrap_or(false)
    }

    /// Finish building and return the CFG.
    pub fn build(mut self) -> CFG {
        // Ensure current block connects to exit if not already
        if !self.current_block_ends_with_return() {
            self.add_edge(self.current_block, self.cfg.exit);
        }
        self.cfg
    }
}

impl Default for CfgBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{AxleType, Span};

    fn create_simple_function() -> FunctionDecl {
        FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 1)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            generic_params: vec![],
        }
    }

    #[test]
    fn test_cfg_creation() {
        let func = create_simple_function();
        let cfg = CfgBuilder::build_from_function(&func);

        assert!(cfg.block(cfg.entry).is_some());
        assert!(cfg.block(cfg.exit).is_some());
    }

    #[test]
    fn test_block_id_equality() {
        let id1 = BlockId::new(0);
        let id2 = BlockId::new(0);
        let id3 = BlockId::new(1);

        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }

    #[test]
    fn test_cfg_entry_exit() {
        let func = create_simple_function();
        let cfg = CfgBuilder::build_from_function(&func);

        // Entry should exist and have no predecessors
        let entry = cfg.block(cfg.entry).unwrap();
        assert!(entry.predecessors.is_empty());

        // Exit should exist and have no successors
        let exit = cfg.block(cfg.exit).unwrap();
        assert!(exit.successors.is_empty());
    }

    #[test]
    fn test_topological_order() {
        let func = create_simple_function();
        let cfg = CfgBuilder::build_from_function(&func);
        let order = cfg.topological_order();

        // Should contain at least entry and exit
        assert!(order.contains(&cfg.entry));
        assert!(order.contains(&cfg.exit));
    }
}
