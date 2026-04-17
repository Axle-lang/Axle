//! `CFG` struct: block map plus the traversal / successor relations.

use super::block::{BasicBlock, BlockId};
use std::collections::HashMap;

/// Control Flow Graph representing the execution paths through a function.
#[derive(Debug, Clone)]
pub struct CFG {
    pub blocks: HashMap<BlockId, BasicBlock>,
    pub entry: BlockId,
    pub exit: BlockId,
    pub(crate) block_counter: usize,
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
        let mut finished = std::collections::HashSet::new();
        let mut order = Vec::new();
        let mut stack = vec![(self.entry, false)];

        while let Some((block, processed)) = stack.pop() {
            if processed {
                if finished.insert(block) {
                    order.push(block);
                }
                continue;
            }

            if visited.insert(block) {
                stack.push((block, true));
                if let Some(b) = self.block(block) {
                    for &succ in b.successors.iter().rev() {
                        if !visited.contains(&succ) {
                            stack.push((succ, false));
                        }
                    }
                }
            }
        }
        order
    }

    /// Get reverse topological order (useful for backward analysis).
    pub fn reverse_topological_order(&self) -> Vec<BlockId> {
        let mut order = self.topological_order();
        order.reverse();
        order
    }
}
