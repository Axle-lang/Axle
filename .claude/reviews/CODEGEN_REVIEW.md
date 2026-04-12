# 🔥 AGGRESSIVE CODE REVIEW: axle_codegen

**Severity**: **HIGH** — Multiple correctness bugs + architectural violations  
**Date**: 2026-04-06  
**Reviewer**: @coherence architectural agent

---

## Executive Summary

The `axle_codegen` crate has **14 distinct architectural and semantic defects**, including:
- **Unsigned integer handling is completely broken** — all unsigned types are treated as signed, producing wrong results
- **Type width defaults are wrong** — all integers default to i32-sized constants, truncating I64/I16/I8
- **Error messages are destroyed** — all LLVM diagnostics are discarded with `map_err(|_| ...)`
- **Open-organ public API** — every internal field is `pub`, allowing callers to corrupt LLVM state
- **Duplicate code paths** — function call lowering copy-pasted in two places, maintenance hazard
- **A function 3x the legal size** — `codegen_print_builtin` is 133 lines doing four distinct jobs

The codegen is in an **unship-ready state**. None of these defects are "future improvements" — they are bugs in code that is already being exercised and will silently produce incorrect IR.

---

## Critical Defects (IMMEDIATE FIX REQUIRED)

### **CG-005: Integer Type Width Mismatch (Silent Wrong Codegen)**

**Location**: `src/types.rs`, function `default_value()` (lines 186–218)

**The Bug**:

```rust
fn default_value(&self, typ: &AxleType) -> IntValue {
    match typ {
        AxleType::I8 | AxleType::I16 | AxleType::I32 | AxleType::I64
        | AxleType::U8 | AxleType::U16 | AxleType::U32 | AxleType::U64 => {
            // BUG: All widths return i32_type().const_zero()
            self.context.i32_type().const_zero()
        }
        // ...
    }
}
```

Every integer type — I8, I16, I32, I64, U8, U16, U32, U64 — returns a hard-coded i32(0). An I64 variable that falls through to `ensure_function_terminator` will get a truncated i32(0) as its default return value. This produces **malformed IR** where a 64-bit value is initialized with a 32-bit constant.

**Impact**: Functions returning I64 silently generate wrong IR. This will produce crashes or silent data corruption at runtime.

**Fix**: Map each type to its correctly-sized const_zero:

```rust
AxleType::I8  => self.context.i8_type().const_zero(),
AxleType::I16 => self.context.i16_type().const_zero(),
AxleType::I32 => self.context.i32_type().const_zero(),
AxleType::I64 => self.context.i64_type().const_zero(),
// ... same for unsigned
```

---

### **CG-006: Unsigned / Signed Conflation (Wrong Semantics)**

**Location**: `src/types.rs` + `src/expressions.rs` (lines 288–335)

**The Bug**:

All binary operations on integer types exclusively use **signed** LLVM operations:
- `build_int_signed_div` (lines 288, 295) — always signed divide
- `build_int_signed_rem` (lines 288, 295) — always signed remainder
- `SLT`, `SLE`, `SGT`, `SGE` comparisons (lines 318–335) — always signed comparisons

```rust
BinaryOp::Div => {
    self.codegen.builder.build_int_signed_div(lhs, rhs, "div")?
}
```

But `U64` types map to LLVM `i64` (sign-agnostic at the type level), and the binary op emitter has **no distinction** between signed and unsigned operands. Dividing `U64::MAX / 2` produces **wrong results** because LLVM interprets it as a signed division of two i64 values.

| Example | Expected | Actual (using signed div) |
|---------|----------|---------------------------|
| U64(0xFFFF_FFFF_FFFF_FFFF) / 2 | 0x7FFF_FFFF_FFFF_FFFF | Negative intermediate |

**Impact**: Every unsigned arithmetic operation produces wrong results for values above the signed range. This is a **silent semantic bug** — no error or warning, just wrong answers.

**Fix**:

1. Add `is_signed(AxleType) -> bool` to TypeMapper
2. Replace every binary op emitter to switch on signedness:

```rust
BinaryOp::Div => {
    if self.type_mapper.is_signed(lhs_type) {
        self.codegen.builder.build_int_signed_div(lhs, rhs, "div")?
    } else {
        self.codegen.builder.build_int_unsigned_div(lhs, rhs, "div")?
    }
}
```

3. Use `ULT`/`ULE`/`UGT`/`UGE` for unsigned comparisons, `SLT`/`SLE`/`SGT`/`SGE` for signed.

---

### **CG-001: Codegen Struct Is an Open Organ (Architectural Violation)**

**Location**: `src/codegen.rs`, struct `Codegen`

**The Problem**:

Every field is `pub`:

```rust
pub struct Codegen<'a> {
    pub context: &'a Context,
    pub module: Module<'a>,
    pub builder: Builder<'a>,
    pub type_mapper: TypeMapper<'a>,
    pub scope: ScopeStack<'a>,
    pub functions: HashMap<String, FunctionValue<'a>>,
    pub runtime_fns: HashMap<String, FunctionValue<'a>>,
    pub string_constants: HashMap<String, GlobalValue<'a>>,
    pub type_map: ..., // for caching
    pub current_function: Option<FunctionValue<'a>>,
    pub loop_context: Option<LoopContext>,
    pub defer_stack: Vec<DeferredStatement>,
}
```

Any caller can:
- Directly mutate `self.context` (if it were mutable)
- Corrupt `self.scope` by calling `push`/`pop` directly
- Inject entries into `self.functions` without validation
- Modify `self.defer_stack` order

This is **undefended LLVM state**. The codegen invariant that "every function in scope is registered in self.functions" is maintained only by convention, not by code.

**Core.md violation**: Section 3 (Trait & Abstraction, 6.1) forbids exposing internal fields. The module should expose state only through focused accessors.

**Fix**:

1. Make all fields `pub(crate)` or private
2. Expose accessors for cross-module read needs:
   ```rust
   pub fn type_mapper(&self) -> &TypeMapper { &self.type_mapper }
   pub fn scope_depth(&self) -> usize { self.scope.depth() }
   ```

---

### **CG-002: codegen_print_builtin Is 133 Lines (3x the Legal Size)**

**Location**: `src/expressions.rs`, lines 547–679

**The Crime**:

The function does **four distinct jobs** in a monolithic block:

1. **Type dispatch** (lines 548–572) — decide which printf variant based on arg type
2. **Format string selection** (lines 573–603) — choose printf format for the type
3. **Value marshalling** (lines 604–663) — extract struct fields, convert pointers, prepare for C call
4. **Newline emission** (lines 664–679) — emit a second printf call for println

All four concerns are interleaved. Changing the format string for F64 requires reading through 130 lines of context. Adding a new type requires modifying the entire function.

**Fix**: Extract three focused helpers:

```rust
// 1. Decide which printf function and format string for a type
fn select_printf_variant(
    type_: &AxleType,
) -> (&'static str, &'static str) {
    // Returns ("axle_printf_d", "%d") or ("axle_printf_f", "%.15g"), etc.
}

// 2. Prepare the value for the printf call (extract pointers, etc.)
fn marshal_for_printf(
    value: BasicValueEnum,
    type_: &AxleType,
) -> Result<BasicValueEnum, Vec<Error>> {
    // If it's a string (ptr), dereference it; if struct, extract first field, etc.
}

// 3. Emit the actual printf call
fn emit_printf_call(
    fn_name: &str,
    args: &[BasicValueEnum],
) -> Result<CallSiteValue, Vec<Error>> {
    // Delegate to the printf function with prepared args
}

// 4. Emit newline for println (2–3 lines max)
fn emit_newline() { ... }
```

The orchestrator is now **20 lines**:

```rust
fn codegen_print_builtin(
    args: &[Expression],
    is_println: bool,
) -> Result<BasicValueEnum, Vec<Error>> {
    let (printf_fn, fmt) = select_printf_variant(&arg_type)?;
    let value = marshal_for_printf(compiled_arg, &arg_type)?;
    emit_printf_call(printf_fn, &[fmt, value])?;
    if is_println { emit_newline()?; }
    Ok(self.context.i32_type().const_zero())
}
```

---

### **CG-003: Duplicate Function Call Lowering (Copy-Paste Bug)**

**Location**: `src/statements.rs` (lines 20–63) + `src/expressions.rs` (codegen_function_call)

**The Problem**:

The **entire function call lowering logic is duplicated**. In `statements.rs`:

```rust
StatementKind::Expression => {
    if let ExpressionKind::FunctionCall { name, args } = &expr.kind {
        // [COPY-PASTED] compile all args
        // [COPY-PASTED] call builder.build_call
        // [COPY-PASTED] error handling
        self.codegen.builder.build_call(/* ... */)
    } else {
        // expressions.rs path (original codegen_function_call)
    }
}
```

The same if-let dispatch and arg compilation happens in two places. Any bug fix to one path will silently miss the other. **Maintenance nightmare**.

**Fix**: Extract a `codegen_void_function_call` helper and call it from both paths:

```rust
// expressions.rs or a shared module
fn codegen_void_function_call(
    name: &str,
    args: &[Expression],
) -> Result<(), Vec<Error>> {
    // Compile args, build the call, discard result
}

// statements.rs
StatementKind::Expression => {
    if let ExpressionKind::FunctionCall { name, args } = &expr.kind {
        codegen_void_function_call(name, args)?;
    }
}
```

---

## High-Severity Architectural Issues

### **CG-004: Error Messages Destroyed (Silent Data Loss)**

**Location**: `src/codegen.rs` (lines 121–146) and **every** `.map_err(|_| ...)` site

**The Problem**:

```rust
.map_err(|_| CodegenError::LlvmError {
    message: "Failed to build IR".into(),
})
```

The actual inkwell error message is discarded. The underscore `_` means "I don't care about this value". Every LLVM error (type mismatch, invalid operand, etc.) is swallowed and replaced with a generic "Failed to build IR" string. **Users get no diagnostic information.**

Examples:

```rust
fn build_int_const(self, value: u64, int_type: IntType) -> IntBuildError
```

If the value cannot be represented in the type, inkwell provides a diagnostic. The code throws it away.

**Fix**: Preserve the error:

```rust
.map_err(|e| CodegenError::LlvmError {
    message: format!("LLVM error: {}", e),
})
```

Every site with `.map_err(|_| ...)` must be updated.

---

### **CG-007: CodegenError Doesn't Implement Standard Error Traits**

**Location**: `src/error.rs`

**The Problem**:

`CodegenError` has a hand-written `message()` method and `hint()` method but does **not** implement `std::error::Error` or `Display`. This violates **core.md section 2.2** which requires all error types crossing crate boundaries to implement these traits.

```rust
pub struct CodegenError {
    kind: ErrorKind,
    message: String,
}

impl CodegenError {
    pub fn message(&self) -> &str { &self.message }  // Custom method
    pub fn hint(&self) -> Option<&str> { /* ... */ }
}
// Missing: impl std::error::Error for CodegenError
// Missing: impl Display for CodegenError
```

**Impact**: The error cannot be used in Result<T, Box<dyn std::error::Error>>. Any integration with generic error handling fails.

**Fix**: Use `thiserror`:

```rust
#[derive(Debug, thiserror::Error)]
pub enum CodegenError {
    #[error("LLVM compilation error: {message}")]
    LlvmError { message: String },
    
    #[error("Type mismatch: expected {expected}, found {actual}")]
    TypeMismatch { expected: String, actual: String },
    
    // ... etc
}
```

---

### **CG-009: Dead Constants (False Documentation)**

**Location**: `src/runtime.rs`, lines 22–31

**The Problem**:

```rust
const FN_PRINTF_0: &str = "axle_printf_0";
const FN_PRINTF_S: &str = "axle_printf_s";
const FN_PRINTF_D: &str = "axle_printf_d";
const FN_PRINTF_F: &str = "axle_printf_f";
const FN_EXIT: &str = "exit";
const FN_SLEEP: &str = "__axle_sleep";
const FN_NOW: &str = "__axle_now";
const SYM_SLEEP: &str = "__axle_sleep";
const SYM_NOW: &str = "__axle_now";
```

These constants **are never used** in the function bodies. Instead, function definitions use string literals directly:

```rust
pub fn declare_printf_d(&self) -> FunctionValue {
    self.module.add_function("axle_printf_d", ...)  // String literal, not FN_PRINTF_D
}
```

Dead constants provide **false documentation**. A reader believes they are the canonical reference, but the actual values are duplicated inline. If a constant is defined, it must be used.

**Fix**: Either use them:

```rust
pub fn declare_printf_d(&self) -> FunctionValue {
    self.module.add_function(FN_PRINTF_D, ...)
}
```

Or delete them entirely.

---

### **CG-010: Unsafe GEP Without Proper Invariant Documentation**

**Location**: `src/statements.rs`, function `codegen_for_of` (lines 558–573)

**The Problem**:

```rust
// SAFETY: The pointer type exactly matches the array element type.
unsafe {
    self.codegen.builder.build_gep(array_ptr, &[index], "elem")
}
```

The SAFETY comment only restates what the surrounding Axle-level code shows. It **does not document the LLVM invariant**: that when using opaque pointers (LLVM 15+), the GEP must be created with the correct element type, or the IR is malformed. The comment is insufficient.

**Fix**: Document the LLVM-level contract:

```rust
// SAFETY: In LLVM 15+ opaque pointer mode, build_gep requires the element type
// to match the allocated array element type. The surrounding loop structure
// (index from 0..size, array_ptr from array allocation) guarantees this invariant.
unsafe {
    self.codegen.builder.build_gep(array_ptr, &[index], "elem")
}
```

---

### **CG-008: Vestigial Wrapper Function (Phantom API)**

**Location**: `src/lib.rs`, function `compile_program` (line 38)

```rust
pub fn compile_program(program: &Program) -> Result<Module, Vec<CodegenError>> {
    // "For backward compatibility"
    compile_program_with_types(program, &HashMap::new())
}
```

**Problem**: The doc comment says "for backward compatibility", but there is **no stable API to be backward compatible with**. This is a new compiler. The wrapper is pure noise on the public surface.

**Fix**: Remove `compile_program` entirely. Make `compile_program_with_types` the single entry point, with documentation showing how to call it with an empty HashMap.

---

## Medium-Severity Issues

### **CG-011: Build Script Panic Without Clear Error Message (Windows-Hostile)**

**Location**: `build.rs`, line 48

The script panics if LLVM is not found, but the error message is generic and does not explain the three supported installation methods:
- `LLVM_SYS_180_PREFIX` environment variable
- `llvm-config` in PATH
- Package manager (apt, brew, Chocolatey on Windows)

On Windows, users are unlikely to have any of these by default. The panic message should guide them.

---

### **CG-012 & CG-013: Vacuous Tests + Box::leak (Coverage Gaps)**

**Location**: `src/scope.rs`, tests `test_define_and_lookup` and `test_shadowing` (lines 99–115)

```rust
#[test]
fn test_define_and_lookup() {
    let scope = ScopeStack::new();
    // Cannot test without an LLVM Context to produce a PointerValue
    assert!(true);
}
```

These tests **assert nothing** and provide **false confidence**. Once fixed, these must become real integration tests that construct an LLVM Context.

**Location**: `src/expressions.rs`, tests using `Box::leak(Box::new(Context::create()))` (lines 781, 793, 808)

```rust
let context = Box::leak(Box::new(Context::create()));
// Now context has 'static lifetime
```

This is **deliberate memory leak** disguised as lifetime management. The correct pattern is to create the Context in the test and not require a 'static lifetime.

---

## Issues Directly Blocking Integration

### **CG-014: Integration Test References Non-Existent Field**

**Location**: `src/integration_tests.rs`, test `test_codegen_variables_map_initialized` (line 330)

```rust
assert!(codegen.variables.is_empty());
```

The `Codegen` struct has no field `variables`. It has `functions` and `runtime_fns`. This test either fails to compile or was written against a stale version. It must be corrected.

---

## Summary of Refactoring Work

| Priority | Issue | Effort | Blockers |
|----------|-------|--------|----------|
| **IMMEDIATE** | CG-005: Fix integer type widths | 15 min | None |
| **IMMEDIATE** | CG-006: Add signed/unsigned distinction | 45 min | None |
| **IMMEDIATE** | CG-004: Replace `map_err(\|_\| ...)` with error preservation | 30 min | None |
| **IMMEDIATE** | CG-001: Make Codegen fields private | 20 min | Find all direct field accesses |
| HIGH | CG-002: Extract print_builtin helpers | 1 hour | None |
| HIGH | CG-003: Extract void_function_call helper | 30 min | None |
| HIGH | CG-007: Implement Error trait on CodegenError | 20 min | None |
| MEDIUM | CG-009: Use constants or delete them | 10 min | None |
| MEDIUM | CG-008: Remove compile_program wrapper | 10 min | None |
| MEDIUM | CG-012/013: Replace vacuous tests | 45 min | None |

**Total Estimated Effort**: ~4 hours

---

## Recommended Action Plan

1. **Phase 1 (30 min)**: Fix CG-005, CG-006, CG-004 — these are silent correctness bugs
2. **Phase 2 (1 hour)**: Refactor CG-002, CG-003 — reduce code duplication and function size
3. **Phase 3 (30 min)**: Fix CG-001, CG-007, CG-008, CG-009 — architectural cleanup
4. **Phase 4 (30 min)**: Fix CG-010 documentation, replace vacuous tests

Do **not** proceed to integration testing until Phase 1 is complete. The unsigned/signed bug will silently corrupt any program that uses unsigned arithmetic.

---

**Generated by**: @coherence architectural audit  
**Reviewed by**: Human (pending)
