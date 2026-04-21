# emit/ — IR-to-Binary Compilation

## Purpose

This module handles the final step: converting LLVM IR into native machine code.

The pipeline is:
```
LLVM Module (in-memory IR)
  ↓
TargetMachine (compile for specific arch/platform)
  ↓
Object file (.o)
  ↓
Linker (lld)
  ↓
Native Executable
```

---

## Functions

### `ir_to_binary(ir: &str, output_path: &str) -> Result<(), CodegenError>`

Takes an **LLVM IR string** (from `Module::print_to_string()`) and writes a **native binary**.

**Steps:**
1. Create temporary directory
2. Write IR string to temporary `.ll` file
3. Invoke LLVM CLI tools (llc, lld) to compile and link
4. Move output to `output_path`
5. Clean temporary directory

**Used by:** CLI tool when user specifies output binary path

---

### `module_to_binary(context, module, output_path) -> Result<(), CodegenError>`

Takes an **in-memory LLVM Module** (inkwell object) and writes a **native binary**.

**Steps:**
1. Initialize LLVM target machine for host platform (or specified target)
2. Create target-specific code generator
3. Compile module to object file
4. Link with stdlib/runtime libraries
5. Write to output path

**Used by:** Programmatic API when C++ integration is needed

---

## Target Specification

```rust
pub struct TargetSpec {
    pub platform: Platform,  // Windows, macOS, Linux
    pub arch: Arch,          // X86_64, Aarch64
}
```

The target triple string determines:
- ABI (calling conventions, register allocation)
- Instruction set
- Linking conventions

Examples:
- `x86_64-pc-windows-msvc` → Windows x86_64 (MSVC compatible)
- `x86_64-apple-darwin` → macOS x86_64
- `x86_64-unknown-linux-gnu` → Linux x86_64 (GNU)
- `aarch64-unknown-linux-gnu` → Linux ARM64

---

## LLVM Target Initialization

⚠️ **Important:** LLVM targets must be initialized **once per process** before using TargetMachine:

```rust
Target::initialize_x86();
Target::initialize_aarch64();
```

This is handled in `Codegen::with_target()` but important to remember if refactoring.

---

## Linking

The native executable is created by linking:
1. **Generated object file** (from IR compilation)
2. **Runtime library** (`libaxle_runtime.a` or `.lib`)
3. **Standard library** (system libc, math libraries, etc.)
4. **Axle stdlib** (custom standard library functions)

Paths are resolved from environment variables:
- `AXLE_STDLIB_PATH` — path to stdlib
- `AXLE_RUNTIME_PATH` — path to runtime library
- Falls back to `AXLE_LIB_DIR` if not set

---

## Error Handling

Common errors:
- `EmitError` — LLVM compilation failed (malformed IR)
- `LlvmError` — target machine creation failed
- File I/O errors — disk full, permission denied, etc.

All errors include file paths and LLVM error messages for debugging.

---

## Performance

- Compilation: Fast (single-pass LLVM backend)
- Linking: Medium (depends on stdlib size)
- Total: Typically 1-3 seconds for small programs on modern hardware

No fancy optimizations enabled by default (O0 codegen). Clients can request O2/O3 by modifying the TargetMachine configuration.
