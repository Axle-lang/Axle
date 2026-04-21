# analyzer/ — Four-Pass Semantic Analysis Implementation

## Overview

This directory contains the implementations of the **four semantic analysis passes**. Each pass is a separate Rust file with an `impl Analyzer` block that mutates shared analyzer state. All passes run sequentially on the same `Analyzer` struct instance.

---

## Architecture

```
Analyzer Struct (defined in ../analyzer.rs)
├── symbol_table: SymbolTable        (scoped symbol registry)
├── type_map: HashMap<NodeKey, AxleType>  (expression type lookup for codegen)
├── errors: Vec<SemanticError>       (accumulated errors, all passes)
├── current_function_return_type: Option<AxleType>
├── node_registry: NodeRegistry      (ID-based types — Phase 6)
├── defer_stack: Vec<DeferAction>    (deferred memory operations)
└── current_param_types: Vec<AxleType>
```

All four passes share this state. Each pass has **public entry method** called from `Analyzer::analyze()` in order.

---

## Passes

### Pass 1: Declaration Collection (`declarations.rs`)

**Entry point:** `pub(crate) fn collect_declarations(&mut self, program: &Program) -> SemanticResult<()>`

**Responsibility:**
- Scan all top-level declarations (functions, structs, classes, interfaces, enums, type aliases, imports, global variables)
- Register each into the global symbol table via `symbol_table.define()`
- Resolve imports: load stdlib .axle files and inject their declarations

**Key Functions:**
- `collect_declaration()`: router to specific collectors
- `collect_function()`, `collect_struct()`, `collect_class()`, `collect_interface()`, `collect_enum()`: register each type
- `collect_import()`: local imports
- `collect_stdlib_import()`: load .axle files, parse, extract declarations
- `decl_to_symbol_kind()` [MOVED to stdlib_loader.rs]: convert StdlibDecl → SymbolKind

**Output:** symbol_table now contains all top-level names, errors accumulated for duplicates/not-found stdlib

---

### Pass 2: Type Checking (`type_check.rs`)

**Entry point:** `pub(crate) fn check_types(&mut self, program: &Program) -> SemanticResult<()>`

**Responsibility:**
- Iterate all functions in the program
- For each function, enter a function scope and walk its statement tree
- Type-check statements: assignments must match declared types, return types must match function signature, loop conditions must be boolean, etc.
- Check mutability: reject assignment to immutable variables

**Key Functions:**
- `check_function_body()`: enter function scope, check all statements in the body
- `check_block()`: open a block scope, check all statements, **intentionally does not close scope**
- `check_statement()`: dispatcher for each StatementKind
- `check_variable_decl_stmt()`: resolve variable type, check initializer matches
- `check_return()`, `check_if()`, `check_for_loop()`, `check_while_loop()`, `check_do_while_loop()`: specific statement validators
- `resolve_variable_type()`: infer variable type from declaration or initializer
- `check_expr_type_errors()`: call the expression type inference engine for statement expressions

**Scope Lifecycle Note:**
Scopes are opened via `symbol_table.enter_scope()` but **NEVER closed**. This is intentional: Pass 3 re-enters the same scope tree.

**Output:** type_map partially populated (primarily for statement-level expressions), errors accumulated for type mismatches

---

### Pass 3: Type Inference (`type_infer.rs` + `type_infer_pass3.rs`)

**Split Structure:**
- `type_infer.rs` (504 lines after split): **Expression inference engine**
  - `infer_expr_type()`: main public entry point
  - `infer_expr_type_inner()`: dispatcher for ~30 ExpressionKind variants
  - Helper methods for specific expression types
  
- `type_infer_pass3.rs` (270 lines after split): **Pass 3 AST walker**
  - `infer_types()`: entry point for Pass 3
  - `infer_statement_types()`, `infer_block_types()`, `infer_function_types()`: AST walkers
  - Loop walkers and pattern handlers

**Responsibility:**
- Walk the entire program AST tree
- Infer types of all expressions bottom-up
- Populate `type_map: HashMap<NodeKey, AxleType>` for codegen lookups
- Handle numeric widening: i32→i64→f64, f32→f64
- Resolve field access types via `pass2_resolution/expr_field_access.rs`
- Infer iterator element types via `iter_element.rs`

**Key Functions (Expression Inference Engine):**
- `infer_expr_type()`: dispatcher to all expression kinds
- `check_expr_type_errors()`: error checking before returning inferred type
- `infer_ternary()`: ternary operator
- `infer_function_call()`: function call resolution
- `infer_assignment()`: assignment type checking
- `infer_binary_op()`: delegates to `pass2_resolution/expr_binary_*.rs` for type-specific checks
- `infer_array_init()`, `infer_malloc()`, `infer_match()`: specific expressions

**Key Functions (AST Walker):**
- `infer_types()`: entry, walks all functions and globals
- `infer_function_types()`: enter function scope, walk body
- `infer_block_types()`: walk all statements in block
- `infer_statement_types()`: dispatcher for all statement kinds
- `infer_while_loop()`, `infer_for_loop()`, `infer_do_while_loop()`: specific statement walkers
- `infer_switch()`, `infer_match()`: pattern walkers

**Output:** type_map fully populated, all expressions have inferred types, errors accumulated for type mismatches

---

### Pass 4: Exception Flow (`exception_check.rs`)

**Entry point:** `pub(crate) fn check_exceptions(&mut self, _program: &Program) -> SemanticResult<()>`

**Current Status:** ⚠️ **STUB** — does nothing, just returns Ok(())

**Future Responsibility (Phase 12):**
- Verify that all calls to functions with `throws X` are either:
  1. Wrapped in a try-catch that catches X
  2. Inside a function that also declares `throws X` (propagation)
- Enforce Java-style checked exception discipline

**Output:** errors accumulated for uncaught exceptions

---

## Shared Utilities (in ../analyzer.rs)

### Helper Methods on `Analyzer`

- **`type_exists(ty, span) -> Result<(), SemanticError>`**
  - Check if a type name is registered in the symbol table
  - Used by all passes to validate type declarations

- **`infer_iter_element_type(iterable, iterable_type) -> SemanticResult<AxleType>`** [MOVED to `iter_element.rs`]
  - Given an iterable expression (array or range), determine the element type
  - Used by Pass 2 (`check_for_iter`) and Pass 3 (`infer_for_iter`)

- **`register_builtins(symbol_table)`**
  - Pre-populate symbol table with built-in functions (print, println, spawn, etc.)
  - Called once before Pass 1

- **`register_function_params(func, strict) -> SemanticResult<()>`**
  - For a function declaration, register all parameters as symbols in the current function scope
  - `strict=true`: require exact parameter count (for codegen phase)
  - `strict=false`: lenient mode for forward declarations

---

## Scope Management

### ScopeKind Hierarchy

- **Global** — top-level declarations
- **Function** — function body scope
- **Block** — nested block scope (inside functions, loops)
- **Class** — class body scope [currently unused, Phase 8+]
- **Loop** — loop context (for break/continue tracking)

### Scope Opening/Closing

```rust
// Pass 2: open scopes (but don't close them)
symbol_table.enter_scope(ScopeKind::Function);
// ... check statements ...
// NO symbol_table.exit_scope() here — intentional

// Pass 3: re-enter the same scope tree via scope stack
symbol_table.enter_scope(ScopeKind::Function);  // enters same scope
// ... infer types ...
// Scopes still not closed
```

This unusual pattern allows both passes to share the same symbol table structure without interference.

---

## Error Accumulation Strategy

All passes run to completion, accumulating **all** errors into `Analyzer.errors: Vec<SemanticError>`. If Pass 1 finds 5 duplicate declarations, Pass 2 still runs and finds type mismatches, then Pass 3 finds more typing errors. The user gets a comprehensive error report.

Only if `Analyzer.errors` is non-empty does `analyze()` return `Err(errors)`. Otherwise, returns `Ok(TypedProgram)`.

---

## Critical Invariants

1. **No exceptions are raised** — only errors accumulated
2. **Scopes are never closed** during passes — intentional cross-pass coupling
3. **type_map is not guaranteed to be complete** after Pass 2 — only after Pass 3
4. **Pass 1 must complete successfully** for later passes to make sense (duplicate definitions would break symbol lookups)
5. **Function return types must be known** before Pass 2 (set during Pass 1 in symbol table)

---

## Testing

Integration tests in `../tests.rs` exercise the full pipeline on small AST examples. Each test runs tokenize → parse → analyze and checks output types or error codes.

Unit tests in module-specific files test individual functions in isolation (e.g., `#[test]` in `type_infer.rs`).

---

## Performance Notes

- Pass 1: O(n) linear scan of declarations
- Pass 2: O(n) walk of function bodies
- Pass 3: O(n) walk of entire AST + hashmap inserts for type_map
- Overall: O(n) with small constants for typical programs

No quadratic bottlenecks observed in current test suite (largest is ~5K lines of Axle source).
