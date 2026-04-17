//! `CfgBuilder` — walk a function body and emit its CFG.

use super::block::{BasicBlock, BlockId};
use super::traversal::CFG;
use axle_ast::{Block, FunctionDecl, Statement, StatementKind};
use std::collections::HashMap;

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
                then_block,
                else_block,
                else_if,
                ..
            } => {
                self.process_if_statement(then_block, else_block, else_if);
            }
            StatementKind::While { body, .. } => {
                self.process_while_statement(body);
            }
            StatementKind::ForLoop { body, .. } => {
                self.process_for_loop_statement(body);
            }
            StatementKind::ForOf { body, .. } | StatementKind::ForIn { body, .. } => {
                self.process_for_of_in_statement(body);
            }
            StatementKind::Return(_) => {
                self.process_return_statement(stmt);
            }
            StatementKind::TryCatch { try_block, catches } => {
                self.process_try_catch_statement(try_block, catches);
            }
            StatementKind::Block(inner_block) => {
                self.process_block(inner_block);
            }
            StatementKind::Break | StatementKind::Continue => {
                self.add_statement(stmt.clone());
            }
            _ => {
                self.add_statement(stmt.clone());
            }
        }
    }

    fn process_if_statement(
        &mut self,
        then_block: &axle_ast::Block,
        else_block: &Option<axle_ast::Block>,
        else_if: &Option<Box<Statement>>,
    ) {
        let then_block_id = self.new_block();
        let merge_block_id = self.new_block();
        let saved_current = self.current_block;

        self.add_edge(self.current_block, then_block_id);
        self.set_current(then_block_id);
        self.process_block(then_block);
        self.add_edge(self.current_block, merge_block_id);

        self.set_current(saved_current);
        if let Some(else_if_stmt) = else_if {
            let else_block_id = self.new_block();
            self.add_edge(saved_current, else_block_id);
            self.set_current(else_block_id);
            self.process_statement(else_if_stmt);
            self.add_edge(self.current_block, merge_block_id);
        } else if let Some(else_b) = else_block {
            let else_block_id = self.new_block();
            self.add_edge(saved_current, else_block_id);
            self.set_current(else_block_id);
            self.process_block(else_b);
            self.add_edge(self.current_block, merge_block_id);
        } else {
            self.add_edge(saved_current, merge_block_id);
        }

        self.set_current(merge_block_id);
    }

    fn process_while_statement(&mut self, body: &axle_ast::Block) {
        let cond_block_id = self.new_block();
        let body_block_id = self.new_block();
        let exit_block_id = self.new_block();

        self.add_edge(self.current_block, cond_block_id);
        self.add_edge(cond_block_id, body_block_id);
        self.add_edge(cond_block_id, exit_block_id);

        self.set_current(body_block_id);
        self.process_block(body);

        if !self.current_block_ends_with_return() {
            self.add_edge(self.current_block, cond_block_id);
        }

        self.set_current(exit_block_id);
    }

    fn process_for_loop_statement(&mut self, body: &axle_ast::Block) {
        let cond_block_id = self.new_block();
        let body_block_id = self.new_block();
        let update_block_id = self.new_block();
        let exit_block_id = self.new_block();

        self.add_edge(self.current_block, cond_block_id);
        self.add_edge(cond_block_id, body_block_id);
        self.add_edge(cond_block_id, exit_block_id);

        self.set_current(body_block_id);
        self.process_block(body);

        if !self.current_block_ends_with_return() {
            self.add_edge(self.current_block, update_block_id);
        }

        self.set_current(update_block_id);
        if !self.current_block_ends_with_return() {
            self.add_edge(self.current_block, cond_block_id);
        }

        self.set_current(exit_block_id);
    }

    fn process_for_of_in_statement(&mut self, body: &axle_ast::Block) {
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

    fn process_return_statement(&mut self, stmt: &Statement) {
        self.add_statement(stmt.clone());
        self.add_edge(self.current_block, self.cfg.exit);
        let unreachable = self.new_block();
        self.set_current(unreachable);
    }

    fn process_try_catch_statement(
        &mut self,
        try_block: &axle_ast::Block,
        catches: &[axle_ast::CatchClause],
    ) {
        let try_block_id = self.new_block();
        let catch_blocks: Vec<_> = catches.iter().map(|_| self.new_block()).collect();
        let merge_block_id = self.new_block();

        self.add_edge(self.current_block, try_block_id);
        self.set_current(try_block_id);
        self.process_block(try_block);
        let try_exit = self.current_block;

        for (i, catch) in catches.iter().enumerate() {
            self.add_edge(try_block_id, catch_blocks[i]);
            self.set_current(catch_blocks[i]);
            self.process_block(&catch.body);
        }

        self.set_current(try_exit);
        self.add_edge(self.current_block, merge_block_id);

        for &catch_exit in &catch_blocks {
            self.add_edge(catch_exit, merge_block_id);
        }

        self.set_current(merge_block_id);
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
