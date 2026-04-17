//! Ownership map — Pass 5 output.
//!
//! Records the allocation strategy chosen for each heap-creating
//! expression (`new T(...)`, `malloc<T>(n)`) and the effective ownership
//! mode of each parameter. Codegen consumes these entries to decide
//! between arena / heap / stack allocation paths and to insert
//! refcount increments / decrements.
//!
//! Clé = `NodeId`, jamais `span.start`.

use axle_ast::OwnershipKind;
use axle_common::NodeId;
use std::collections::HashMap;

/// Allocation strategy for a heap-creating expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// Stack alloca — allocation vanishes at function return.
    Stack,
    /// Arena — `__axle_arena_allocate`, released at request/scope end.
    Arena,
    /// Heap — `malloc` (+ refcount init for shared).
    Heap,
}

/// Pass 5 output: allocation strategy and parameter-ownership metadata.
#[derive(Debug, Clone, Default)]
pub struct OwnershipMap {
    /// Per-`new` / `malloc` expression: the chosen allocation strategy.
    storage: HashMap<NodeId, Storage>,
    /// Per-parameter NodeId: the ownership mode as parsed.
    param_kind: HashMap<NodeId, OwnershipKind>,
}

impl OwnershipMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_storage(&mut self, id: NodeId, s: Storage) {
        self.storage.insert(id, s);
    }

    pub fn storage(&self, id: NodeId) -> Option<Storage> {
        self.storage.get(&id).copied()
    }

    pub fn set_param_kind(&mut self, id: NodeId, kind: OwnershipKind) {
        self.param_kind.insert(id, kind);
    }

    pub fn param_kind(&self, id: NodeId) -> Option<&OwnershipKind> {
        self.param_kind.get(&id)
    }

    pub fn storage_len(&self) -> usize {
        self.storage.len()
    }

    pub fn is_empty(&self) -> bool {
        self.storage.is_empty() && self.param_kind.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_round_trip() {
        let mut m = OwnershipMap::new();
        m.set_storage(NodeId::new(1), Storage::Arena);
        m.set_storage(NodeId::new(2), Storage::Heap);
        assert_eq!(m.storage(NodeId::new(1)), Some(Storage::Arena));
        assert_eq!(m.storage(NodeId::new(2)), Some(Storage::Heap));
        assert_eq!(m.storage(NodeId::new(3)), None);
    }

    #[test]
    fn param_kind_round_trip() {
        let mut m = OwnershipMap::new();
        m.set_param_kind(NodeId::new(10), OwnershipKind::Owned);
        assert!(matches!(
            m.param_kind(NodeId::new(10)),
            Some(OwnershipKind::Owned)
        ));
    }
}
