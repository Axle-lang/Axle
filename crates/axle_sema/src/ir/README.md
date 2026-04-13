# ir/ — Semantic Analysis Output

## Purpose

This module defines the **output of semantic analysis**: the `TypedProgram` IR that flows to the code generation phase.

---

## TypedProgram Structure

```rust
pub struct TypedProgram {
    pub program: Program,                           // Original AST
    pub node_registry: NodeRegistry,                // ID-based type registry (Phase 6)
    pub type_map: HashMap<NodeKey, AxleType>,     // Span-based type lookups (current)
}
```

### Fields

1. **`program: Program`**
   - The original AST from the parser, unchanged by semantic analysis
   - Contains all declarations, functions, statements, expressions
   - Codegen walks this tree and uses type_map to look up expression types

2. **`type_map: HashMap<NodeKey, AxleType>`** (current, legacy)
   - Maps `NodeKey { span }` → resolved type
   - Populated during Pass 3 (type inference)
   - Used by codegen to determine expression result types
   - Spans can be ambiguous for sub-expressions (e.g., two `+` operators on the same line)
   - Marked **deprecated** — will be replaced by `node_registry` in Phase 6

3. **`node_registry: NodeRegistry`** (future, Phase 6)
   - ID-based stable type registry — each expression gets a unique `NodeId`
   - Contains `ExprKey` (semantic deduplication) + inferred type + parent node
   - Enables precise, unambiguous type lookups
   - Currently never populated (Phase 6 migration pending)

---

## Migration Path: type_map → node_registry (Phase 6)

### Current State (Phases 1-5)
```
Pass 3: type_map is populated
  ├─ For each expression visited:
  │   └─ type_map.insert(span, inferred_type)
  │
  └─ Returns TypedProgram { ..., type_map, node_registry: empty }

Codegen:
  └─ For each expression:
      └─ type_map.get(span) → AxleType
```

### Future State (Phase 6+)
```
Pass 3: NodeRegistry is populated
  ├─ For each expression visited:
  │   └─ node_registry.allocate(expr_key, inferred_type, parent_id)
  │
  └─ Returns TypedProgram { ..., type_map: deprecated, node_registry: filled }

Codegen:
  └─ For each expression:
      └─ node_registry.get(node_id) → NodeInfo { type, ... }
```

### Rationale
- **Span-based (`type_map`):** Fast but ambiguous (multiple expressions with same span)
- **ID-based (`node_registry`):** Precise, supports AST transformations and multi-pass optimization

---

## Public API

### Constructor
```rust
pub fn new(program: Program, node_registry: NodeRegistry) -> Self
pub fn with_type_map(program: Program, node_registry: NodeRegistry, type_map: HashMap<NodeKey, AxleType>) -> Self
```

### Validator
```rust
pub fn is_valid(&self) -> bool
// Returns true if the TypedProgram is well-formed (always true as implemented; Phase 6 will add checks)
```

---

## Status

| Component | Status | Notes |
|---|---|---|
| TypedProgram structure | ✅ Complete | Three fields, constructors in place |
| type_map population | ✅ Complete | Pass 3 fills it, codegen uses it |
| node_registry structure | ✅ Complete | Defined, tested, but not populated by passes |
| node_registry population | 🚧 Phase 6 | `allocate()` not called in pass code |
| Migration from type_map | 🚧 Phase 6 | Dual-state intentional for now |
