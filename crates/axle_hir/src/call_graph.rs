//! Call graph — per-call resolution produced by Pass 2.
//!
//! For every `Expression::FunctionCall` (and later `MethodCall`), the sema
//! pass records which callable the call resolves to, keyed by the
//! expression's `NodeId`. Codegen consumes this map instead of re-doing
//! name resolution by itself — removing the symmetry gap between sema and
//! codegen described in BUG-C4 of the audit.
//!
//! Clé = `NodeId`, jamais `span.start` — conformément à R6 de l'audit.

use axle_common::NodeId;
use std::collections::HashMap;

/// Which callable a call expression resolves to.
///
/// Further variants (`Method`, `Lambda`, `Builtin`) will be added when
/// Pass 2 learns to resolve them in later phases of the rearchitecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedCallTarget {
    /// Top-level function by name.
    Free { name: String },
    /// `new ClassName(args)` or bare-name constructor call
    /// (`DivisionByZeroException(...)`).
    Constructor { class_name: String },
    /// Imported symbol (resolved at link time).
    Import { name: String },
}

/// Per-call resolution table keyed by the call expression's NodeId.
#[derive(Debug, Clone, Default)]
pub struct CallGraph {
    resolved: HashMap<NodeId, ResolvedCallTarget>,
}

impl CallGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a resolution. Overwrites silently — a given NodeId is only
    /// analysed once per Pass 2 run.
    pub fn insert(&mut self, id: NodeId, target: ResolvedCallTarget) {
        self.resolved.insert(id, target);
    }

    /// Look up the resolution for a call expression by its NodeId.
    pub fn get(&self, id: NodeId) -> Option<&ResolvedCallTarget> {
        self.resolved.get(&id)
    }

    pub fn len(&self) -> usize {
        self.resolved.len()
    }

    pub fn is_empty(&self) -> bool {
        self.resolved.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_get() {
        let mut g = CallGraph::new();
        let id = NodeId::new(42);
        g.insert(id, ResolvedCallTarget::Free { name: "foo".into() });
        assert_eq!(g.len(), 1);
        match g.get(id) {
            Some(ResolvedCallTarget::Free { name }) => assert_eq!(name, "foo"),
            other => panic!("unexpected: {:?}", other),
        }
    }

    #[test]
    fn missing_id_returns_none() {
        let g = CallGraph::new();
        assert!(g.get(NodeId::new(0)).is_none());
    }
}
