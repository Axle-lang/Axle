# ⚠️ CROSS-MODULE ARCHITECTURAL BREAKDOWN

**Severity**: **CRITICAL** — Blocks all integration

**Date**: 2026-04-06  
**Reviewer**: @coherence architectural agent

---

## Executive Summary

The three modules (codegen, runtime, stdlib) have **broken linkage and missing dependencies**. The declared architectural contracts don't match the actual code:

1. **axle_codegen expects symbols from axle_runtime, but they're in axle_stdlib**
2. **axle_codegen doesn't depend on either, so symbols won't be linked**
3. **The FFI bridge between codegen and stdlib is completely untyped**
4. **Printf format specifiers in codegen don't match printf implementations in stdlib**

**Result**: A compiled Axle program cannot link and will fail with undefined symbol errors.

---

## X-001: Runtime FFI Symbol Ownership Is Broken

**The Contract** (declared):

`axle_codegen/src/runtime.rs` declares that the runtime provides these symbols:

```rust
// axle_codegen/src/runtime.rs, lines 130, 137
pub fn declare_sleep(&self) -> FunctionValue {
    self.module.add_function("__axle_sleep", sleep_fn_type)
}

pub fn declare_now(&self) -> FunctionValue {
    self.module.add_function("__axle_now", now_fn_type)
}
```

**The Reality**:

These symbols are defined in `axle_stdlib/src/ffi.rs`, NOT in `axle_runtime`:

```rust
// axle_stdlib/src/ffi.rs, lines 48–60
#[no_mangle]
pub extern "C" fn __axle_sleep(millis: i64) {
    std::thread::sleep(Duration::from_millis(millis as u64));
}

#[no_mangle]
pub extern "C" fn __axle_now() -> i64 {
    // ...
}
```

**The Dependency Graph**:

```
axle_codegen ──(declares symbols)──→ [nobody] ✗
                                    axle_runtime ✗ (empty, doesn't provide them)
                                    axle_stdlib ✓ (has them, not declared as a dep)

Linking failure:
$ axle compile program.axle
error: undefined reference to '__axle_sleep'
error: undefined reference to '__axle_now'
```

**Fix**: Move these symbols to axle_runtime:

```bash
mv crates/axle_stdlib/src/ffi.rs crates/axle_runtime/src/ffi.rs
```

Update `axle_stdlib/Cargo.toml`:

```toml
[dependencies]
axle_runtime = { path = "../axle_runtime" }
```

Update `axle_codegen/Cargo.toml`:

```toml
[dependencies]
axle_runtime = { path = "../axle_runtime" }
```

---

## X-002: The FFI Bridge Is Entirely Untyped

**Location**: `axle_codegen/src/stdlib_ffi.rs`, function `generate_extern_fn`

**Current Implementation**:

```rust
pub fn generate_extern_fn(
    context: &Context,
    module: &Module,
    name: &str,
    // No type information whatsoever
) -> FunctionValue {
    // Assume all stdlib functions take (ptr, ptr) → ptr
    let fn_type = {
        let param_types = [
            context.i64_type().into(),
            context.i64_type().into(),
        ];
        context.i64_type().fn_type(&param_types, false)
    };
    module.add_function(name, fn_type, None)
}
```

**The Problem**:

This generates the **same signature for every stdlib function**, regardless of what it actually does. Examples:

| Function | Actual Signature | Generated Signature |
|----------|------------------|-------------------|
| `file_read_all(path: string)` | `string → string?` | `(i64, i64) → i64` ✗ |
| `http_get(url: string)` | `string → string?` | `(i64, i64) → i64` ✗ |
| `sleep(millis: long)` | `long → void` | `(i64, i64) → i64` ✗ |
| `random_int(min, max)` | `(long, long) → long` | `(i64, i64) → i64` ✓ (by accident) |

The codegen will emit calls with **completely wrong calling conventions**. A call to `file_read_all("test.txt")` becomes a call to a function that expects two i64 arguments and returns an i64.

**Result**: Runtime crashes, data corruption, or undefined behavior.

**Fix**: Create a manifest of stdlib function signatures:

```rust
// axle_codegen/src/stdlib_ffi.rs

pub struct StdlibFunctionSignature {
    pub name: &'static str,
    pub param_types: &'static [AxleType],
    pub return_type: AxleType,
}

pub const STDLIB_FUNCTIONS: &[StdlibFunctionSignature] = &[
    StdlibFunctionSignature {
        name: "file_read_all",
        param_types: &[AxleType::String],
        return_type: AxleType::String,
    },
    StdlibFunctionSignature {
        name: "http_get",
        param_types: &[AxleType::String],
        return_type: AxleType::String,
    },
    StdlibFunctionSignature {
        name: "sleep",
        param_types: &[AxleType::I64],
        return_type: AxleType::Void,
    },
    // ... etc
];

pub fn generate_extern_fn(
    context: &Context,
    module: &Module,
    name: &str,
    type_mapper: &TypeMapper,
) -> Result<FunctionValue, CodegenError> {
    let sig = STDLIB_FUNCTIONS
        .iter()
        .find(|f| f.name == name)
        .ok_or(CodegenError::UnknownFunction { name: name.to_string() })?;
    
    let param_llvm_types: Vec<_> = sig.param_types
        .iter()
        .map(|t| type_mapper.map_type(t).into())
        .collect();
    
    let return_llvm_type = type_mapper.map_type(&sig.return_type);
    
    let fn_type = return_llvm_type.fn_type(&param_llvm_types, false);
    Ok(module.add_function(name, fn_type, None))
}
```

---

## X-003: Build-Level Dependency Is Missing

**Location**: `axle_codegen/Cargo.toml`

**The Problem**:

The print/println builtins emit calls to `axle_printf_s`, `axle_printf_d`, `axle_printf_f`, `axle_printf_0`. These are defined in `axle_stdlib/src/ffi.rs`. But `axle_codegen` has no dependency on `axle_stdlib`:

```toml
# axle_codegen/Cargo.toml — NO axle_stdlib dependency
[dependencies]
inkwell = "0.5"
logos = "0.14"
# ... etc
# Missing: axle_stdlib = { path = "../axle_stdlib" }
```

**Consequence**: When linking an Axle program, the linker has no guarantee that the `axle_printf_*` symbols are available. If axle_stdlib is not explicitly linked, the build fails with undefined symbol errors.

**Fix**: Add the dependency:

```toml
[dependencies]
axle_stdlib = { path = "../axle_stdlib" }
```

Or (better): move printf to axle_runtime and depend on that.

---

## X-004: Printf Format Specifiers Don't Match Implementation

**Location**: `axle_codegen/src/expressions.rs` (lines 570–603) + `axle_stdlib/src/ffi.rs` (lines 44–49)

**Codegen Emits**:

```rust
// For F64 values, use "%.15g" format
const FMT_F64_PRECISION: &str = "%.15g";
// ...
self.codegen_printf_call("axle_printf_f", format, value)?;
```

**Implementation Handles**:

```rust
// axle_stdlib/src/ffi.rs, format_and_print
match format_char {
    's' => // ... handle %s
    'd' => // ... handle %d
    'f' => // ... handle %f
    // Missing: 'g' — does NOT handle %.15g
    _ => { /* print the literal characters */ }
}
```

**Result**:

When printing a float with format "%.15g", the codegen emits the printf call with that format string. But `format_and_print` sees the '%' and 'g' characters and has no handler for 'g', so it prints the literal format string instead of the formatted number.

**Impact**: Floats don't print correctly.

**Fix**: Extend format_and_print to handle 'g' and precision modifiers:

```rust
pub fn format_and_print(format: &str, args: &[&dyn Display]) -> String {
    let mut result = String::new();
    let mut chars = format.chars().peekable();
    
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.peek() {
                Some('.') => {
                    // Handle %.Ng format
                    chars.next(); // consume '.'
                    let precision: String = chars.by_ref()
                        .take_while(|c| c.is_numeric())
                        .collect();
                    if let Some('g') = chars.next() {
                        // Format with precision g notation
                        // ... implement
                    }
                }
                Some('s') => { /* string */ }
                Some('d') => { /* integer */ }
                Some('f') => { /* float */ }
                Some('g') => { /* new case */ }
                _ => result.push(ch),
            }
        } else {
            result.push(ch);
        }
    }
    result
}
```

---

## X-005: Escape Sequence Handling Has Redundant Path (Latent Bug)**

**Location**: `axle_codegen/src/expressions.rs` (emit printf) + `axle_stdlib/src/ffi.rs` (format_and_print)

**The Problem**:

The codegen emits `println` as two separate printf calls:

```rust
// Print the value with its format
self.codegen_printf_call(printf_fn, format, value)?;

// Print a newline as a separate call
self.codegen_printf_call("axle_printf_0", "\n")?;
```

The "\n" is a **Rust string literal**, so it contains an actual newline byte (byte 0x0A), not the two-character escape sequence backslash-n.

The `format_and_print` function in ffi.rs has a fallback escape handler:

```rust
// axle_stdlib/src/ffi.rs, lines 62–75
match byte {
    b'\\' => {
        // Handle escape sequences like \n, \t
        if let Some(next) = chars.next() {
            match next {
                b'n' => result.push('\n'),
                b't' => result.push('\t'),
                // ...
            }
        }
    }
    // ...
}
```

This handler expects escape sequences to be **literal backslash-n characters** in the string, not actual newline bytes. But the Rust string literal "\n" is compiled to a real newline byte. This is a **latent correctness issue** — the codegen is correct, but the escape handler will never see the escape sequences it's designed to handle.

If a user writes code that includes a literal backslash-n in a string, the escape handler will interpret it correctly. But the codegen's hardcoded "\n" bypasses it entirely.

**Risk**: Any future change to how the codegen constructs the format string could trigger this latent bug.

**Fix**: Be explicit about what the codegen does:

- Option 1: The codegen should emit "\\n" (literal backslash-n) if format_and_print is the consumer:

```rust
// codegen.rs
self.codegen_printf_call("axle_printf_0", "\\n")?;  // Literal \n
```

- Option 2: The printf should accept actual newline bytes directly (simpler):

```rust
// ffi.rs
// The printf handler doesn't need to interpret escape sequences
// if the codegen passes actual newline bytes
```

Document the contract: "The codegen compiles Rust string literals to their actual byte sequences (\\n → 0x0A). The printf handler receives actual bytes, not escape sequences."

---

## Integration Checklist

Before any integration testing, verify:

- [ ] axle_codegen depends on axle_runtime
- [ ] axle_stdlib depends on axle_runtime
- [ ] __axle_sleep, __axle_now, exit are defined in axle_runtime (not stdlib)
- [ ] STDLIB_FUNCTIONS manifest is complete and accurate
- [ ] generate_extern_fn uses the manifest to create typed function signatures
- [ ] axle_printf_* implementations handle all format specifiers used by codegen
- [ ] Escape sequence handling is documented
- [ ] `cargo build --workspace` succeeds
- [ ] Linker finds all symbols: __axle_sleep, __axle_now, exit, axle_printf_*
- [ ] A simple Axle program that calls print/sleep/now compiles and runs

---

## Recommended Fix Order

1. **Move FFI symbols to axle_runtime** (X-001) — unblock the build
2. **Add dependencies** (X-003) — let the linker see the symbols
3. **Create STDLIB_FUNCTIONS manifest** (X-002) — fix calling conventions
4. **Extend printf handlers** (X-004) — fix format specifier matching
5. **Document escape sequence contract** (X-005) — prevent future bugs

---

**Generated by**: @coherence architectural audit  
**Blocking**: All integration-level testing
**Recommended Action**: Fix in order above before proceeding to integration tests
