# Stdlib + FFI Implementation

This document describes the implementation of the Axle standard library loading and FFI (Foreign Function Interface) system.

## Overview

The Axle compiler now supports importing and using standard library modules written in `.nx` files. These modules define Axle classes, functions, and interfaces that link to real Rust implementations via FFI.

## Architecture

### 1. Stdlib Module Files

Located in `crates/axle_stdlib/src/`, each `.nx` file defines the Axle interface:

- **`io.nx`** — File I/O (File class with read/write methods)
- **`net.nx`** — HTTP networking (HttpClient class)
- **`concurrent.nx`** — Concurrency primitives (Thread, AtomicInteger, Channels)
- **`collections.nx`** — Collections (List, Map, Set)

These files are NOT compiled by Rust; they are parsed by the Axle compiler to extract declarations.

### 2. Rust Implementations

`crates/axle_stdlib/src/` also contains Rust implementations:

- **`io.rs`** — Actual File reading/writing using std::fs
- **`net.rs`** — HTTP via reqwest or similar
- **`concurrent.rs`** — Threads, atomics, channels
- **`collections.rs`** — Rust HashMap, Vec, HashSet wrappers
- **`ffi.rs`** — C-compatible exports (`extern "C"`, `#[no_mangle]`)

### 3. Compilation Pipeline

```
┌─────────────────────────────────────────────────────────────────┐
│ 1. PARSE AXLE SOURCE (+ parse io.nx, concurrent.nx, etc.)     │
├─────────────────────────────────────────────────────────────────┤
│ 2. SEMANTIC ANALYSIS                                            │
│    - For import { File } from "std/io":                        │
│      1. Load io.nx using StdlibLoader                          │
│      2. Parse to Program                                        │
│      3. Extract declarations (File class, methods)              │
│      4. Inject real Symbol entries into symbol table            │
├─────────────────────────────────────────────────────────────────┤
│ 3. CODEGEN (LLVM IR)                                           │
│    - Pass 0: Declare stdlib FFI imports                         │
│      - Emit: extern void @__axle_stdlib_io_file_read_all(...)  │
│    - Pass 1-3: Generate normal code                            │
├─────────────────────────────────────────────────────────────────┤
│ 4. LLVM COMPILATION (llc → object file)                        │
├─────────────────────────────────────────────────────────────────┤
│ 5. LINKING (with axle_stdlib.rlib)                             │
│    - lld-link module.o axle_stdlib.rlib -o a.out               │
└─────────────────────────────────────────────────────────────────┘
```

## Key Components

### `stdlib_loader.rs` (axle_sema)

Loads and caches `.nx` stdlib files.

```rust
pub struct StdlibLoader {
    cache: HashMap<String, Program>,
    stdlib_dir: PathBuf,
}

impl StdlibLoader {
    pub fn load_module(&mut self, source: &str) -> Result<&Program, StdlibLoadError>;
    pub fn extract_declarations(program: &Program) -> Vec<StdlibDecl>;
}
```

**Path Resolution:**
- `"std/io"` → `$AXLE_STDLIB_DIR/io.nx` (default: `crates/axle_stdlib/src/io.nx`)
- `"std/concurrent"` → `crates/axle_stdlib/src/concurrent.nx`

### `analyzer.rs` Modifications (axle_sema)

When an import is encountered:

1. **`collect_import()`** dispatches to stdlib or opaque imports
2. **`collect_stdlib_import()`** loads the `.nx` file, extracts declarations, injects symbols
3. **`decl_to_symbol_kind()`** converts `StdlibDecl` → `SymbolKind::Class/Function/Interface`

### `stdlib_ffi.rs` (axle_codegen)

Declares LLVM extern functions for all stdlib imports.

```rust
pub fn declare_stdlib_imports<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    program: &Program,
) -> HashMap<String, FunctionValue<'ctx>>;

fn ffi_symbol_name(source: &str, item: &str) -> String;
// "std/io" + "file_read_all" → "__axle_stdlib_io_file_read_all"
```

### `ffi.rs` (axle_stdlib)

C-compatible exports of Rust stdlib functions.

```rust
#[no_mangle]
pub extern "C" fn __axle_stdlib_io_file_read_all(path_ptr: *const c_char) -> *mut c_char {
    // Real implementation using Rust File I/O
}
```

**Naming Convention:** `__axle_stdlib_{module}_{function}`

## Example: Importing File

**Axle Code:**
```axle
import { File } from "std/io";

function main(): void {
    // File is now a real symbol referencing the io.nx class definition
}
```

**What Happens:**

1. **Parser:** Sees `import { File } from "std/io"`
2. **Semantic Analysis:**
   - `StdlibLoader` loads `crates/axle_stdlib/src/io.nx`
   - Extracts `class File { ... }` declaration
   - Injects `Symbol::Class { name: "File", ... }` into symbol table
3. **Codegen:**
   - Pass 0 declares: `extern <ptr_type> @__axle_stdlib_io_file_read_all(...)`
   - User code can reference File (though method calls not yet implemented)
4. **LLVM Linking:**
   - Linker resolves `__axle_stdlib_io_file_read_all` to actual Rust implementation in `axle_stdlib.rlib`

## Testing

### Unit Tests

```bash
# Test stdlib loader (path resolution, parsing)
cargo test -p axle_sema stdlib_loader

# Test FFI symbol naming
cargo test -p axle_codegen stdlib_ffi
```

### Integration Tests

```bash
# Test stdlib imports in full pipeline
cargo test -p axle_cli --test integration stdlib
```

Sample tests:
- `stdlib_import_file` — Import File from std/io
- `stdlib_import_atomic_integer` — Import AtomicInteger from std/concurrent
- `stdlib_multiple_imports` — Multiple stdlib imports + void function calls

### Building Stdlib Code

```bash
# Check syntax + semantic analysis (stdlib imports loaded and validated)
cargo run -p axle_cli -- check samples/test_stdlib_import.nx

# Compile to LLVM IR (with FFI extern decls)
cargo run -p axle_cli -- build samples/test_stdlib_import.nx
```

## Known Limitations & Future Work

### Phase 2: Method Calls
Currently not implemented. To enable:
- Add `ExpressionKind::MethodCall` to AST
- Generate LLVM calls to FFI functions in codegen
- Example: `File.read_all()` → `call @__axle_stdlib_io_file_read_all(...)`

### Phase 3: Type Marshalling
Axle types ↔ C types conversion:
- String → `*const c_char`
- Array → pointer + length
- Custom objects → opaque `*c_void` handles

### Phase 4: Proper Linking
Currently uses LLVM IR wrapper. To link with actual `axle_stdlib.rlib`:
- Build axle_stdlib as static/dynamic library
- Pass to linker via `-laxle_stdlib`
- Ensure Rust ABI compatibility

## File Summary

| File | Lines | Purpose |
|------|-------|---------|
| `axle_sema/src/stdlib_loader.rs` | 182 | Load, parse, cache .nx files |
| `axle_sema/src/analyzer.rs` | +120 | Inject stdlib symbols into symbol table |
| `axle_codegen/src/stdlib_ffi.rs` | 97 | Declare LLVM extern functions |
| `axle_stdlib/src/ffi.rs` | 198 | C-compatible FFI exports |
| `axle_stdlib/src/io.rs` | 60+ | Real File I/O implementation |
| `axle_stdlib/src/net.rs` | 80+ | Real HTTP implementation |
| `axle_stdlib/src/concurrent.rs` | 90+ | Real threading implementation |

## Architecture Notes

The design separates concerns:

1. **Syntax/Parsing** — `.nx` files parsed like normal Axle code
2. **Symbol Resolution** — Symbol table injection happens in semantic analysis
3. **Code Generation** — FFI declarations, no marshalling yet (MVP)
4. **Runtime** — Rust implementations in `axle_stdlib` crate

This allows:
- Easy addition of new stdlib modules (just add `.nx` + Rust impl)
- Incremental feature development (parsing → symbols → calls → marshalling)
- Independent testing of each layer
