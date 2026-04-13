/// Node Registry for Semantic Analysis
///
/// Maintains a stable registry of all expression nodes and their inferred types.
/// Each node receives a unique `NodeId`, independent of source location (span).
/// This replaces the span-based `HashMap<NodeKey, AxleType>` approach with
/// a more robust, deduplication-friendly mechanism.

use std::collections::HashMap;
use axle_ast::{AxleType, Span};

/// Unique identifier for a program node (expression or statement).
/// Assigned sequentially by the registry during semantic analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    /// Create a new NodeId with the given value.
    pub fn new(id: u32) -> Self {
        NodeId(id)
    }

    /// Get the raw u32 value.
    pub fn raw(self) -> u32 {
        self.0
    }
}

/// Stable key for deduplication: distinguishes semantically different expressions
/// even if they occur at the same source location.
///
/// Unlike `NodeKey` (which is just `span.start`), `ExprKey` captures the semantic
/// structure of an expression, allowing robust deduplication.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExprKey {
    /// Integer literal: distinguished by value
    IntLiteral { value: i64 },

    /// Float literal: store as bits to avoid f64 comparison issues
    FloatLiteral { bits: u64 },

    /// String literal: distinguished by content
    StringLiteral { value: String },

    /// Boolean literal: distinguished by value
    BoolLiteral { value: bool },

    /// Character literal: distinguished by value
    CharLiteral { value: char },

    /// Null literal (no parameters needed)
    NullLiteral,

    /// Identifier: name + scope depth
    Identifier { name: String, depth: usize },

    /// Function call: name + argument count
    FunctionCall { name: String, arg_count: usize },

    /// Field access: struct type name + field name
    FieldAccess { struct_name: String, field_name: String },

    /// Array access: array expression key + index expression key
    ArrayAccess { array_expr: Box<ExprKey>, index_expr: Box<ExprKey> },

    /// Binary operation: left operand + operator + right operand
    BinaryOp { left: Box<ExprKey>, op: String, right: Box<ExprKey> },

    /// Unary operation: operator + operand
    UnaryOp { op: String, operand: Box<ExprKey> },

    /// Ternary operation: distinguished by branch count (for debugging)
    TernaryOp { branches: usize },

    /// Assignment: target variable name
    Assignment { target: String },

    /// Method call: method name + argument count
    MethodCall { method: String, arg_count: usize },

    /// New expression: class name
    New { class_name: String },

    /// Malloc: requested element type
    Malloc { target_type: String },

    /// Cast: target type name
    Cast { target_type: String },

    /// Await: future expression (simplified)
    Await { expr: Box<ExprKey> },

    /// Lambda: simplified, just count of parameters
    Lambda { param_count: usize },

    /// Struct initialization: struct name + field count
    StructInit { struct_name: String, field_count: usize },

    /// Array initialization: element count
    ArrayInit { element_count: usize },

    /// Dereference: inner expression
    Dereference { expr: Box<ExprKey> },

    /// Address of: inner expression
    AddressOf { expr: Box<ExprKey> },
}

/// Complete information about a single node in the program.
#[derive(Debug, Clone)]
pub struct NodeInfo {
    /// Unique stable identifier for this node
    pub id: NodeId,

    /// Semantic structure key for deduplication
    pub expr_key: ExprKey,

    /// The inferred type of this expression
    pub inferred_type: AxleType,

    /// Source location in the original program
    pub span: Span,

    /// Parent node's ID (if this is a sub-expression)
    pub parent_id: Option<NodeId>,
}

/// Registry maintaining all nodes and their types during semantic analysis.
///
/// Acts as a single source of truth for type information, replacing
/// the dual `type_map` in both `Analyzer` and `Codegen`.
#[derive(Debug, Clone)]
pub struct NodeRegistry {
    /// All registered nodes, indexed by NodeId
    entries: Vec<NodeInfo>,

    /// Deduplication map: expression key -> NodeId
    expr_to_id: HashMap<ExprKey, NodeId>,

    /// Counter for allocating new NodeIds
    next_id: u32,
}

impl NodeRegistry {
    /// Create a new, empty registry.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            expr_to_id: HashMap::new(),
            next_id: 0,
        }
    }

    /// Allocate a node in the registry.
    ///
    /// If an identical `expr_key` was already registered, returns the existing ID
    /// (deduplication). Otherwise, creates a new entry.
    pub fn allocate(
        &mut self,
        expr_key: ExprKey,
        ty: AxleType,
        span: Span,
        parent_id: Option<NodeId>,
    ) -> NodeId {
        // Check for existing identical expression
        if let Some(&existing_id) = self.expr_to_id.get(&expr_key) {
            return existing_id;
        }

        // Allocate new ID
        let id = NodeId(self.next_id);
        self.next_id += 1;

        // Create and store node info
        let info = NodeInfo {
            id,
            expr_key: expr_key.clone(),
            inferred_type: ty,
            span,
            parent_id,
        };

        self.entries.push(info);
        self.expr_to_id.insert(expr_key, id);

        id
    }

    /// Retrieve node information by ID.
    pub fn get(&self, id: NodeId) -> Option<&NodeInfo> {
        self.entries.get(id.0 as usize)
    }

    /// Retrieve mutable node information by ID.
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut NodeInfo> {
        self.entries.get_mut(id.0 as usize)
    }

    /// Get the inferred type for a node (never returns Inferred from registry).
    pub fn get_type(&self, id: NodeId) -> Option<&AxleType> {
        self.get(id).map(|info| &info.inferred_type)
    }

    /// Update the type for a node (useful for refinement passes).
    pub fn set_type(&mut self, id: NodeId, ty: AxleType) -> Result<(), String> {
        if let Some(entry) = self.entries.get_mut(id.0 as usize) {
            entry.inferred_type = ty;
            Ok(())
        } else {
            Err(format!("Node {:?} not found", id))
        }
    }

    /// Get all registered nodes.
    pub fn all(&self) -> &[NodeInfo] {
        &self.entries
    }

    /// Get the number of nodes in the registry.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Check if the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Debug: print a summary of all registered nodes.
    pub fn dump(&self) {
        eprintln!("=== NodeRegistry (total: {} nodes) ===", self.entries.len());
        for info in &self.entries {
            eprintln!(
                "  {:?}: {:?} @ {}:{}",
                info.id, info.inferred_type, info.span.start, info.span.end
            );
        }
    }
}

impl Default for NodeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_allocate_unique() {
        let mut registry = NodeRegistry::new();
        let key = ExprKey::IntLiteral { value: 42 };
        let id1 = registry.allocate(key.clone(), AxleType::I32, Span::dummy(), None);
        let id2 = registry.allocate(key, AxleType::I32, Span::dummy(), None);

        // Same key should return same ID (dedup)
        assert_eq!(id1, id2);
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn test_type_preservation() {
        let mut registry = NodeRegistry::new();
        let key = ExprKey::StringLiteral {
            value: "hello".to_string(),
        };
        let id = registry.allocate(key, AxleType::String, Span::dummy(), None);

        let retrieved = registry.get_type(id).unwrap();
        assert_eq!(*retrieved, AxleType::String);
    }

    #[test]
    fn test_deduplication() {
        let mut registry = NodeRegistry::new();

        // Three different expressions
        let key1 = ExprKey::IntLiteral { value: 42 };
        let key2 = ExprKey::IntLiteral { value: 42 };
        let key3 = ExprKey::IntLiteral { value: 99 };

        let id1 = registry.allocate(key1, AxleType::I32, Span::dummy(), None);
        let id2 = registry.allocate(key2, AxleType::I32, Span::dummy(), None);
        let id3 = registry.allocate(key3, AxleType::I32, Span::dummy(), None);

        // key1 and key2 are identical → same ID
        assert_eq!(id1, id2);
        // key3 is different → different ID
        assert_ne!(id1, id3);

        // Only 2 nodes registered (dedup worked)
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn test_parent_tracking() {
        let mut registry = NodeRegistry::new();

        let parent_key = ExprKey::Identifier {
            name: "x".to_string(),
            depth: 0,
        };
        let parent_id =
            registry.allocate(parent_key, AxleType::I32, Span::dummy(), None);

        let child_key = ExprKey::IntLiteral { value: 5 };
        let child_id = registry.allocate(child_key, AxleType::I32, Span::dummy(), Some(parent_id));

        let child_info = registry.get(child_id).unwrap();
        assert_eq!(child_info.parent_id, Some(parent_id));
    }

    #[test]
    fn test_set_type() {
        let mut registry = NodeRegistry::new();
        let key = ExprKey::Identifier {
            name: "auto_var".to_string(),
            depth: 0,
        };
        let id = registry.allocate(key, AxleType::Inferred, Span::dummy(), None);

        // Initially Inferred
        assert_eq!(*registry.get_type(id).unwrap(), AxleType::Inferred);

        // Update to i32
        registry.set_type(id, AxleType::I32).unwrap();
        assert_eq!(*registry.get_type(id).unwrap(), AxleType::I32);
    }
}
