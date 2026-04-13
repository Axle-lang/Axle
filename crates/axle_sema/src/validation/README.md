# validation/ — Post-Analysis Validators

## Purpose

This module provides validation functions that run **after** the four-pass semantic analysis completes. These are safety checks to ensure the analyzer's output is well-formed.

---

## Current Functions

### `validate_types(node_registry) -> SemanticResult<()>`

**Purpose:** Assert that no type node in the `NodeRegistry` has type `AxleType::Inferred`.

**Status:** ⚠️ Currently always passes trivially because `NodeRegistry::allocate()` is never called during the four passes.

**Future Role (Phase 6):**
Once the migration from span-based `type_map` to ID-based `node_registry` is complete, this function becomes a meaningful validation:
```
NodeRegistry is populated during Pass 3 (type_infer_pass3.rs)
  ↓
analyze() returns TypedProgram with non-empty node_registry
  ↓
validate_types(node_registry) ensures all types are resolved
```

---

### `check_all_paths_return(_program) -> SemanticResult<()>`

**Purpose:** Verify that all code paths in a function return a value (control flow completeness).

**Status:** 🚧 **STUB** — currently does nothing, just returns Ok(()).

**Future Role (Phase 4):**
Build a control flow graph for each function and verify:
- All non-void functions have return statements on all paths
- No unreachable code
- All loops have proper exit conditions

---

## Design Philosophy

Validators are **separate from the four passes** to:
1. Keep pass logic focused
2. Provide a clear boundary for "analysis complete" → "validation phase"
3. Allow gradual addition of validators without changing analyzer.rs
4. Enable optional validators (e.g., strict mode vs. lenient mode)

---

## Integration

Called from `Analyzer::analyze()` after all four passes complete:

```rust
pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
    // ... four passes ...
    
    // Validation phase (new in Phase 4+)
    validation::validate_types(&result.node_registry)?;
    validation::check_all_paths_return(program)?;
    
    Ok(result)
}
```

Currently, neither validation is active (stubs/no-ops).
