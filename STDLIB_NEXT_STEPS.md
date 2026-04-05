# Stdlib System - Next Steps

## What's Implemented (MVP Complete)

✅ **Stdlib Module Loading**
- `StdlibLoader` loads, parses, and caches `.nx` files from stdlib
- Path resolution: `"std/io"` → `crates/axle_stdlib/src/io.nx`
- Error handling for missing modules and parse failures

✅ **Symbol Injection**
- Analyzer extracts declarations from loaded modules
- Real `Symbol::Class`, `Symbol::Function`, `Symbol::Interface` entries injected
- Symbol table now contains stdlib symbols, not phantom imports

✅ **FFI Declaration**
- Pass 0 of codegen declares LLVM extern functions
- Naming convention: `__axle_stdlib_{module}_{function}`
- Each import gets a corresponding extern decl

✅ **Void Function Calls**
- Fixed codegen to handle void functions in expression statements
- `foo();` compiles correctly even if `foo()` returns void

✅ **Comprehensive Tests**
- 3 new stdlib import integration tests (all pass)
- 3 stdlib_loader unit tests (path resolution)
- 3 stdlib_ffi unit tests (FFI naming)
- 31/31 total integration tests pass

✅ **Real Implementations**
- `io.rs` — File read/write using Rust std::fs
- `net.rs` — HTTP client (basic GET/POST/PUT/DELETE)
- `concurrent.rs` — Atomics, threads, channels
- `collections.rs` — Stubs for List, Map, Set

---

## What's NOT Yet Implemented (Future Phases)

### Phase 1: Method Calls
**Goal:** Enable `file.read()` syntax to call FFI functions

**What's Needed:**
1. Add `ExpressionKind::MethodCall { object, method, args }` to AST
2. Modify parser to recognize `.method()` syntax
3. Modify semantic analyzer to resolve method names to FFI functions
4. Generate LLVM calls in codegen

**Example:**
```axle
import { File } from "std/io";
function main(): void {
    File file = new File("test.txt");
    // file.read() should call __axle_stdlib_io_file_read_all()
}
```

**Effort:** ~8 hours (requires parser + analyzer + codegen changes)

### Phase 2: Type Marshalling
**Goal:** Convert between Axle and C types automatically

**Conversions Needed:**
- `String` → `*const c_char` (pointer to null-terminated bytes)
- `Array<T>` → `*T` + `length` (two-pointer ABI)
- Custom objects → `*c_void` (opaque handles)
- Return values: reverse conversions

**Example:**
```axle
import { File } from "std/io";
function main(): void {
    string path = "test.txt";
    string content = File.read(path);  // marshals path→ptr, unmarshals ptr→string
}
```

**Effort:** ~12 hours (requires type mapper updates, helper functions)

### Phase 3: Object Allocation
**Goal:** Enable `new File()` to allocate and initialize objects

**What's Needed:**
1. Allocate memory for object (using Rust Box or similar)
2. Call constructor FFI function if exists
3. Store pointer in variable
4. Implement `delete obj` to free memory

**Example:**
```axle
import { File } from "std/io";
function main(): void {
    File file = new File("test.txt");  // allocates, calls constructor
    string data = file.read_all();      // calls method
    delete file;                        // frees memory
}
```

**Effort:** ~10 hours (requires memory management integration)

### Phase 4: Proper Linking
**Goal:** Link with actual compiled `axle_stdlib.rlib`

**Current State:** Uses lli interpreter wrapper (fallback when linking fails)

**What's Needed:**
1. Build `axle_stdlib` as static library or rlib
2. Update linker invocation to include `-laxle_stdlib`
3. Handle symbol resolution correctly
4. Test on multiple platforms (Linux, macOS, Windows)

**Example:**
```bash
# Current (fallback):
$ cargo run samples/test.nx
Building samples/test.nx → a.out
Warning: Linking failed. Creating lli wrapper script instead.
✓ Build successful

# After Phase 4:
$ cargo run samples/test.nx
Building samples/test.nx → a.out
Linking with axle_stdlib...
✓ Build successful
```

**Effort:** ~6 hours (linker configuration, platform testing)

---

## Recommended Implementation Order

1. **Phase 1 (Method Calls)** — Unlocks the most immediate use cases
2. **Phase 2 (Type Marshalling)** — Makes stdlib functions actually useful
3. **Phase 3 (Object Allocation)** — Enables full OOP stdlib usage
4. **Phase 4 (Proper Linking)** — Production-ready implementation

Total estimated effort: ~36 hours for full feature completeness

---

## Testing Strategy

### Unit Tests (Per Phase)
```bash
# Phase 1
cargo test -p axle_parser method_call
cargo test -p axle_sema method_resolution

# Phase 2
cargo test -p axle_codegen type_marshalling

# Phase 3
cargo test -p axle_codegen object_allocation

# Phase 4
cargo test --all  # No functional changes, only linker config
```

### Integration Tests
```bash
# After each phase
cargo test -p axle_cli --test integration
# Should add new tests for each phase capability
```

### End-to-End Tests
```bash
# Example: Read file from disk and print contents
# Sample: samples/e2e_file_read.nx
import { File } from "std/io";
function main(): void {
    string content = File.read("test.txt");  // Phase 2
    print(content);
}
```

---

## Architecture Notes for Next Phases

### For Method Calls
- Store FFI function mappings in `SymbolKind::Class`
- Example: `SymbolKind::Class { methods: vec![("read_all", "__axle_stdlib_io_file_read_all")] }`

### For Type Marshalling
- Extend `TypeMapper` to include marshalling functions
- Generate helper functions: `marshal_string()`, `unmarshal_string()`, etc.
- Insert marshalling code around FFI calls

### For Object Allocation
- Require FFI constructor functions: `__axle_stdlib_io_file_new()`
- Store object lifetime in defer stack for automatic cleanup
- Ensure memory safety with proper deallocation

### For Proper Linking
- Add axle_stdlib to link-time search path
- Handle both static and dynamic linking
- Test with `cargo build --release` (optimized linking)

---

## Current Status

**Commit:** `93f9ea5` — "Implement complete stdlib loading + FFI integration pipeline"

**Tests Passing:**
- ✅ 31/31 integration tests (28 existing + 3 new stdlib)
- ✅ 3/3 stdlib_loader tests
- ✅ 3/3 stdlib_ffi tests
- ✅ Full workspace builds

**Known Working:**
```axle
// ✅ Works now
import { File } from "std/io";
import { AtomicInteger } from "std/concurrent";

function helper(): void { }

function main(): void {
    helper();  // void calls work
}
```

**Not Yet Working:**
```axle
// ❌ Method calls (Phase 1)
File file = new File("test.txt");
string data = file.read_all();

// ❌ Type marshalling (Phase 2)
string path = "test.txt";
file.read(path);  // would need String → *c_char conversion

// ❌ Object allocation (Phase 3)
File file = new File(...);

// ❌ Real linking (Phase 4)
// Currently creates lli interpreter wrapper; would use actual stdlib.rlib
```

---

## Low-Hanging Fruit (Quick Wins)

If you want to extend this further before Phase 1:

1. **Add more stdlib modules** — Create new `.nx` + `.rs` pairs
   - `std/strings` — String manipulation
   - `std/math` — Math functions
   - Estimated: 2-3 hours per module

2. **Improve error messages** — Better diagnostics when stdlib not found
   - Estimated: 1 hour

3. **Add stdlib documentation** — Docstrings for .nx files
   - Estimated: 2 hours

4. **Performance optimization** — Cache stdlib modules at build time
   - Estimated: 3 hours

---

## Summary

The stdlib + FFI foundation is **complete and tested**. All the plumbing is in place:
- ✅ Modules load and parse correctly
- ✅ Symbols are real, not phantom
- ✅ FFI declarations are emitted
- ✅ Code compiles without errors

To make it **truly functional** (Phase 1-4), you need to add method calls, type marshalling, object allocation, and proper linking. This is straightforward, incremental work that builds on the solid foundation we've created.
