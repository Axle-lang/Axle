# ir/ — LLVM IR Generation Modules

## Purpose

This directory contains the **implementation of IR generation** for all AST node types. Each module is an `impl Codegen<'ctx>` block that emits LLVM IR instructions.

---

## Module Responsibility Map

### Control Flow & Dispatchers
- **`statements.rs`** (128 lines) — `StatementKind` dispatcher
- **`expressions.rs`** (487 lines) — `ExpressionKind` dispatcher + literals, identifiers

### Statement-Level Compilation
- **`control_flow.rs`** — if/else, return, break, continue, blocks (with scope/defer)
- **`loops.rs`** — while, for, for-of, for-in, do-while (741 lines, largest cohesive module)
- **`variables.rs`** — variable declaration, alloca, defer, free, unset

### Expression-Level Compilation
- **`operators.rs`** — binary/unary operator lowering (int, float, logical)
- **`assignment.rs`** — all assignment forms (simple, compound, inc/dec, field, index)
- **`arrays.rs`** — array allocation, element access, initialization
- **`strings.rs`** — string interpolation, concatenation, to-string conversions [moved from expr]
- **`casts.rs`** — type casting (int↔int, int↔float, ptr↔ptr)
- **`memory.rs`** — malloc, arena_allocate, refcount ops, free, entry-block allocas
- **`output.rs`** — print/println builtins (printf wrapper)

### Struct/Class/Method Compilation
- **`structs.rs`** (713 lines) — struct/class type declaration, initialization, field access, method call, super call, destructuring [GOD MODULE]
- **`destructuring.rs`** — extracted destructuring helpers (tuple, struct, pattern)

### Advanced Features
- **`closures.rs`** — lambda/closure codegen (no capture MVP)
- **`patterns.rs`** — switch/match dispatch (if-else chain, phi merging)
- **`exceptions.rs`** — throw, try-catch, try-resources (MVP stubs)
- **`concurrency.rs`** — spawn, await, synchronized (MVP stubs)

### Function Compilation
- **`functions.rs`** — function declaration, body generation, parameter binding, resolver

### Constants & Helpers
- **`labels.rs`** (235 lines) — ALL LLVM instruction/block name string constants
  - Constructor suffix: `_new`
  - Lambda prefix: `__lambda_`
  - Stdlib FFI prefix: `__axle_stdlib_`
  - Block names: `entry`, `then_block`, `else_block`, `loop_body`, etc.
  - Printf format strings

- **`error_messages.rs`** (316 lines) — ALL CodegenError message string constants
  - Organized by error domain (control flow, memory, arithmetic, etc.)

- **`mod.rs`** (22 lines) — declare all 17 modules

---

## Call Flow: Expression Dispatch

```
expressions::codegen_expression(expr)
  │
  ├─→ ExpressionKind::IntLiteral → context.i32_type().const_int(...)
  ├─→ ExpressionKind::Identifier → scope.lookup(name) + builder.build_load
  ├─→ ExpressionKind::Binary → operators::codegen_binary_op
  ├─→ ExpressionKind::Unary → operators::codegen_unary_op
  ├─→ ExpressionKind::Assignment → assignment::codegen_assignment
  ├─→ ExpressionKind::FunctionCall → resolve_and_call(name, args)
  ├─→ ExpressionKind::FieldAccess → structs::codegen_field_access
  ├─→ ExpressionKind::ArrayInit → arrays::codegen_array_init
  ├─→ ExpressionKind::StructInit → structs::codegen_struct_init
  ├─→ ExpressionKind::New → structs::codegen_new
  ├─→ ExpressionKind::StringInterpolation → strings::codegen_string_interpolation
  ├─→ ExpressionKind::Cast → casts::codegen_cast
  ├─→ ExpressionKind::Malloc → memory::codegen_malloc
  ├─→ ExpressionKind::Lambda → closures::codegen_lambda
  ├─→ ExpressionKind::Match → patterns::codegen_match
  ├─→ ExpressionKind::Spawn → concurrency::codegen_spawn
  ├─→ ExpressionKind::Await → concurrency::codegen_await
  └─→ ... (~30 arms total)
```

---

## Design Patterns

### 1. Scope Management
All lexical scope operations go through `self.scope`:
```rust
self.scope.push();
self.scope.define(name, ptr);
let ptr = self.scope.lookup(name)?;
self.scope.pop();
```

### 2. Defer Stack (LIFO Free Queue)
Deferred `free()` calls are emitted in reverse order:
```rust
self.defer_stack.push(DeferAction { ptr });
// ... function body ...
self.emit_defers();  // pops and frees in LIFO order
```

### 3. Loop Context
Break/continue targets:
```rust
self.loop_context.push(LoopContext {
    continue_block, break_block
});
// ... loop body ...
self.loop_context.pop();
```

### 4. Type Dispatch
Many operations dispatch on type:
```rust
match self.get_expr_type(expr) {
    AxleType::I32 | AxleType::I64 => integer_operation(),
    AxleType::F32 | AxleType::F64 => float_operation(),
    _ => error(),
}
```

---

## LLVM Conventions Enforced

1. ✅ Every basic block ends with a terminator
2. ✅ All allocas in entry block (for mem2reg)
3. ✅ All LLVM values named meaningfully
4. ✅ Phi nodes merge divergent paths
5. ✅ No unwrap() outside tests

---

## God Module: structs.rs (713 lines)

This file handles:
1. Struct type declaration + field registration
2. Class type declaration + vtable + constructor queueing
3. Struct initialization (allocate + store fields)
4. Field access (GEP + load)
5. Method calls (name mangling + parameter injection)
6. New allocation (malloc + constructor call)
7. Super call (parent constructor invocation)
8. Destructuring patterns (for-of/for-in loops)

**Candidate for future split:**
- Destructuring → `destructuring.rs` (extracted, Phase 2)
- Class methods + vtable → `class_methods.rs` (Phase 8, when vtables implemented)

---

## Error Handling Strategy

All functions return `Result<BasicValueEnum, CodegenError>`:
- ✅ Use `?` operator for propagation
- ✅ Never `unwrap()` in production code
- ✅ Collect multiple errors and return all
- ❌ Never `panic!()` on invalid IR

---

## Testing

- Each module has inline `#[test]` functions for isolated testing
- `integration_tests.rs` in the parent directory tests the full 4-pass pipeline
- `tests/samples.rs` runs all `.axle` files through the complete compiler
