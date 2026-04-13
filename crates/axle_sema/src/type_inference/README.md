# type_inference/ — Pure Type Resolution Helpers

## Purpose

This module contains **stateless**, **pure functions** that resolve type-related queries. These functions are used by both Pass 2 (type checking) and Pass 3 (type inference) to answer type-specific questions without mutating analyzer state.

Unlike functions in `analyzer/`, these do NOT have access to `Analyzer` struct or its symbol table — they rely entirely on their inputs.

---

## Current Modules

### 1. `field_access.rs` (208 lines)

**Function:** `pub fn infer_field_type(field_name, struct_type, symbol_table, span) -> SemanticResult<AxleType>`

**Input:**
- `field_name: &str` — name of the field being accessed
- `struct_type: &AxleType` — type of the object/struct being accessed
- `symbol_table: &SymbolTable` — to look up type definitions
- `span: Span` — for error reporting

**Output:**
- `Ok(AxleType)` — the resolved field type
- `Err(SemanticError)` — field not found, type not a struct, etc.

**Key Behavior:**
- Unwraps one level of `Nullable<T>` or `Pointer<T>` before field lookup
- Never returns `AxleType::Inferred` silently (always errors explicitly)
- Looks up the struct definition in the symbol table to find field types

**Used by:**
- `analyzer/type_infer.rs` — when inferring `FieldAccess` and `SafeFieldAccess` expression types
- `analyzer/type_infer.rs` — when inferring field assignment targets

---

### 2. `binary_ops.rs` (after split)

**Functions:**
- `pub fn check_binary_op(left, op, right, span) -> SemanticResult<AxleType>`
- `fn check_arithmetic_op(left, right, span) -> SemanticResult<AxleType>`
- `fn check_other_arithmetic_op(left, right, span) -> SemanticResult<AxleType>`
- `fn check_equality_op(left, right, span) -> SemanticResult<AxleType>`
- `fn check_comparison_op(left, right, span) -> SemanticResult<AxleType>`
- `fn check_logical_op(left, right, span) -> SemanticResult<AxleType>`

**Purpose:** Pure type-compatibility checks for binary operators. All are stateless and delegate to `TypeChecker` methods.

**Moved from:** `analyzer/type_infer.rs` (where they were methods on `Analyzer`).

**Used by:** `analyzer/type_infer.rs::infer_expr_type_inner()` when inferring `BinaryOp` expression types.

---

### 3. `mod.rs` (7 lines)

```rust
pub mod field_access;
pub use field_access::infer_field_type;

pub mod binary_ops;
pub use binary_ops::check_binary_op;
```

Re-exports the two main public functions for convenient access from `analyzer/`.

---

## Future Additions (Phase 6+)

- **`iter_element.rs`** — `infer_iter_element_type()` — determine element type of iterables
  - Currently in `analyzer.rs` as `impl Analyzer` method
  - Candidate for extraction once iteration type inference is separated
  
- **`numeric_widening.rs`** — `promote_numeric()` and related helpers
  - Currently in `types.rs` as `TypeChecker` methods
  - Could become a standalone module if widening rules become complex

---

## Design Principle

**Functions in `type_inference/` are:**
- ✅ Pure (no side effects)
- ✅ Stateless (no `&mut self`, no `Analyzer` state)
- ✅ Single-purpose (answer one type question)
- ✅ Testable in isolation
- ✅ Reusable across passes

**Functions should NOT be here if they:**
- ❌ Mutate analyzer state (type_map, errors, symbol table)
- ❌ Make control-flow decisions (return, loop contexts)
- ❌ Access expression resolver state

If a function needs analyzer state, it belongs in `analyzer/` as an `impl Analyzer` method.
