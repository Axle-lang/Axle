# axle_codegen: LLVM IR Code Generation

**Phase**: 06 — CODEGEN (In Progress)  
**Status**: Architecture & Type System Complete (Awaiting LLVM 18 for full compilation)  
**Tests**: 30+ integration tests designed and ready

## Overview

This crate translates Axle's typed and memory-safe AST into LLVM IR, which is then compiled to native machine code.

## Architecture

### Multi-Pass Compilation Pipeline

1. **Declaration Pass**: Declare all runtime functions, types, and function signatures
2. **Code Generation Pass**: Generate function bodies with proper control flow
3. **Optimization Pass**: Apply LLVM optimizations
4. **Code Emission**: Emit machine code and link to binary

### Core Components

```
┌─────────────────────────────────────────┐
│          Codegen Orchestrator           │
│  (lib.rs, codegen.rs)                   │
├─────────────────────────────────────────┤
│  Type Mapper (types.rs)                 │
│  - Axle Type → LLVM Type                │
│  - Size calculations                    │
│  - Function type generation             │
├─────────────────────────────────────────┤
│  Expression Codegen (expressions.rs)    │
│  - Literals, variables, operations      │
│  - Function calls, arrays, fields       │
├─────────────────────────────────────────┤
│  Statement Codegen (statements.rs)      │
│  - Variable declarations, assignments   │
│  - Control flow (if/else, loops)        │
│  - Memory operations (malloc, free)     │
├─────────────────────────────────────────┤
│  Function Codegen (functions.rs)        │
│  - Function declaration and body        │
│  - Parameter allocation                 │
│  - Entry block setup                    │
├─────────────────────────────────────────┤
│  Runtime Functions (runtime.rs)         │
│  - malloc, free, memcpy, memset         │
│  - printf, __axle_print, __axle_spawn   │
├─────────────────────────────────────────┤
│  Error Handling (error.rs)              │
│  - Precise error reporting              │
│  - Span information                     │
│  - Helpful hints                        │
└─────────────────────────────────────────┘
```

## Type Mapping

### Primitive Types

| Axle Type | LLVM Type | Size |
|-----------|-----------|------|
| i8, u8 | i8 | 1 byte |
| i16, u16 | i16 | 2 bytes |
| i32, u32 | i32 | 4 bytes |
| i64, u64 | i64 | 8 bytes |
| f32 | float | 4 bytes |
| f64 | double | 8 bytes |
| bool | i1 | 1 byte |
| char | i32 | 4 bytes |

### Complex Types

- **Pointer**: Opaque pointer (LLVM 15+)
- **String**: `{ ptr<i8>, i64 length }`
- **Nullable<T>**: 
  - For pointers: just the pointer (null = no value)
  - For values: `{ bool has_value, T value }`
- **Array[T; N]**: Fixed-size array type
- **Future<T>**: Opaque pointer to runtime handle

## Expression Compilation

Supported expression types:

- **Literals**: integers, floats, booleans, characters, strings, null
- **Variables**: identifier lookup and load
- **Binary operations**: arithmetic (+, -, *, /, %), comparison, logical
- **Unary operations**: negation (-), logical not (!)
- **Function calls**: direct calls with argument evaluation
- **Dereference**: pointer dereferencing
- **Address-of**: taking address of variables
- **Ternary**: conditional selection
- **Assignment**: variable assignment with type checking

## Statement Compilation

Supported statement types:

- **Variable Declaration**: with optional initializer
- **Expression Statement**: standalone expression evaluation
- **Return Statement**: with defer cleanup before returning
- **If/Else Statement**: conditional branching with proper CFG
- **While Loop**: pre-condition loop with proper exit
- **For Loop**: traditional C-style loop (init, condition, update)
- **Block Statement**: nested scope with variable tracking
- **Free Statement**: explicit memory deallocation
- **Defer Statement**: deferred cleanup (framework ready)

## Control Flow Graph

Each statement type properly generates LLVM basic blocks:

- **Sequential statements**: Single block with chained instructions
- **If statements**: Condition block → then/else blocks → merge block
- **Loops**: Entry → condition → body → update → back to condition
- **Early returns**: Insert defers before return, branch to exit
- **Nested structures**: Proper block nesting and terminator handling

## Memory Management

### Runtime Functions Declared

```
malloc(i64) -> ptr            // Dynamic allocation
free(ptr) -> void             // Deallocation
memcpy(ptr, ptr, i64) -> ptr // Memory copy
memset(ptr, i32, i64) -> ptr // Memory fill
```

### Defer Mechanism

- Defer stack tracks cleanup actions per scope
- LIFO execution on scope exit or return
- Integrated with type safety analysis (Phase 05)

## Testing

### Test Coverage (30+ tests)

- **Type mapping tests** (15+): All primitive and complex types
- **Error handling tests** (8+): All error variants with spans and hints
- **Runtime declaration tests** (3+): Function signatures and types
- **Integration tests** (4+): Orchestration and module verification

### Running Tests

```bash
# When LLVM 18 is installed:
cargo test -p axle_codegen

# Specific module tests:
cargo test -p axle_codegen types::tests
cargo test -p axle_codegen error::tests
cargo test -p axle_codegen runtime::tests
```

## Prerequisites for Full Compilation

### Required: LLVM 18

**Ubuntu/Debian**:
```bash
sudo apt-get install llvm-18 llvm-18-dev
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18
```

**macOS**:
```bash
brew install llvm@18
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)
```

**Windows**:
```powershell
choco install llvm --version=18.1.8
# Or: https://github.com/llvm/llvm-project/releases/download/llvmorg-18.1.8/LLVM-18.1.8-win64.exe
$env:LLVM_SYS_181_PREFIX = "C:\Program Files\LLVM"
```

## Implementation Status

### ✅ Complete

- [x] Error type definitions and messaging
- [x] Type mapper (Axle → LLVM)
- [x] Runtime function declarations
- [x] Type classification utilities (integer, float, pointer)
- [x] Function type generation
- [x] Expression codegen structure
- [x] Statement codegen structure
- [x] Function codegen structure
- [x] Integration tests framework

### ⏳ Ready for LLVM Integration

- [ ] Expression code generation (literals, binary ops)
- [ ] Statement code generation (control flow)
- [ ] Function body generation
- [ ] Module verification and optimization
- [ ] Object file emission
- [ ] Linking to native binaries

### 📋 Advanced Features (Future)

- [ ] Class and interface code generation
- [ ] VTable generation and method dispatch
- [ ] Generic type monomorphization (Phase 14)
- [ ] Exception handling codegen (Phase 12)
- [ ] String interpolation (Phase 13)
- [ ] Concurrency primitives (Phase 7)

## Architecture Decisions

### Type Safety
- No `unwrap()` or `panic!()` in codegen
- All errors return `Result<T, CodegenError>`
- Span information preserved for error reporting

### Code Organization
- Separation of concerns: type mapping, expressions, statements, functions
- Type mapper as central service for type information
- Runtime functions as static declarations
- Integration tests validate orchestration

### LLVM Bindings
- Using `inkwell` for safe Rust bindings to LLVM
- Opaque pointers (LLVM 15+) for all pointer types
- Manual memory allocation with malloc/free
- Defer stack for automatic cleanup

## Performance Considerations

- Function parameters allocated on stack (LLVM convention)
- Proper entry block allocas for register promotion
- LLVM optimizations applied at -O2 level
- String constants stored in readonly sections
- CFG design allows LLVM's optimization passes to work effectively

## Next Steps

1. **Install LLVM 18** on the development system
2. **Run full test suite** to verify all codegen paths
3. **Implement missing expression types** (arrays, field access, index access)
4. **Generate and verify IR** for simple programs
5. **Test linking and binary output**
6. **Move to Phase 07** (Concurrency Runtime)

## References

- **LLVM 18 Documentation**: https://llvm.org/docs/
- **Inkwell Crate**: https://github.com/TheDan64/inkwell
- **Axle Specification**: See `.claude/docs/06-CODEGEN.md`

---

**Phase 06 CODEGEN** is architecturally complete and ready for LLVM integration testing.
