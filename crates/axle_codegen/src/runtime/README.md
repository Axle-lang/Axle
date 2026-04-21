# runtime/ — Runtime Function Declarations

## Purpose

This module declares all **runtime functions** that the compiled Axle program will call at runtime. These are the FFI (Foreign Function Interface) entry points to the Axle runtime library.

The runtime functions are C functions defined in `crates/axle_runtime/` and Axle stdlib functions defined in `crates/axle_stdlib/`.

---

## Modules

### `functions.rs` (129 lines)

**Function:** `pub fn declare_runtime_functions(context, module)`

**What it does:**
1. Iterate through all 23+ runtime functions defined in `axle_common::abi::RUNTIME_FUNCTIONS`
2. For each runtime function:
   - Map its parameter types (`ParamTy`) and return type (`ReturnTy`) to LLVM types
   - Create an LLVM function declaration (signature only, no body)
   - Insert into the `Codegen.runtime_fns` map
3. Return the populated function map

**Runtime functions declared (by category):**

| Category | Functions | Used for |
|---|---|---|
| Memory | `malloc`, `free` | Heap allocation |
| Printing | `print`, `println` | Output |
| Strings | `string_concat`, `string_equals`, `int_to_string`, `float_to_string`, `char_to_string`, `bool_to_string` | String ops |
| Concurrency | `spawn`, `future_get`, `future_get_timeout`, `future_free`, `mutex_lock`, `mutex_unlock`, `async_wake` | Async/threads |
| Runtime | `runtime_init`, `runtime_shutdown` | Startup/cleanup |
| Arena | `arena_allocate` | Arena allocation |
| Refcount | `refcount_increment`, `refcount_decrement` | Reference counting |

---

### `stdlib_ffi.rs` (121 lines)

**Function:** `pub fn declare_stdlib_imports(program, context, module)`

**What it does:**
1. Scan the input `Program` for `Import` declarations
2. For each import with source starting with `std/`:
   - Extract the module name (e.g., `std/collections` → `collections`)
   - For each imported item (e.g., `ArrayList`):
     - Create an opaque function signature: `(ptr, ptr) → ptr`
     - Name it `__axle_stdlib_{module}_{item}` (e.g., `__axle_stdlib_collections_ArrayList`)
     - Insert into the module's externs
3. Return the list of declared FFI functions

**Pattern:** All stdlib functions are opaque `(ptr, ptr) → ptr` to handle generic types uniformly.

---

## Naming Convention

### Runtime Functions
Use keys from `axle_common::abi::fn_name`:
- `fn_name::MALLOC` → LLVM symbol: `"__axle_malloc"`
- `fn_name::PRINT` → LLVM symbol: `"__axle_print"`
- `fn_name::STRING_CONCAT` → LLVM symbol: `"__axle_string_concat"`
- etc.

Mapping in `runtime/functions.rs` converts the human-readable key to the LLVM symbol.

### Stdlib FFI Functions
Generated as: `__axle_stdlib_{module_name}_{function_name}`

Example:
- Axle import: `import ArrayList from std/collections`
- LLVM symbol: `__axle_stdlib_collections_ArrayList`
- Signature: `(ptr, ptr) → ptr` (opaque for type erasure)

---

## Integration with Codegen

These functions are declared in **Pass 0** of the codegen pipeline:

```
Codegen::compile(program)
  ├─ Pass 0: declare_runtime_functions(context, module)
  │           ↓ creates all 23+ runtime fn declarations
  │
  ├─ Pass 0b: declare_stdlib_imports(program, context, module)
  │            ↓ creates FFI wrappers for imported stdlib items
  │
  ├─ Pass 1: declare_struct_type / declare_class_type
  ├─ Pass 2: declare_function
  └─ Pass 3: codegen_function (calls these runtime functions)
```

When Pass 3 encounters a call to `print()` or `spawn()`, it looks them up in the `runtime_fns` map (populated by Pass 0) and emits a `builder.build_call()`.

---

## Error Handling

If a runtime function is used but not declared:
- `Codegen.resolve_and_call()` returns `CodegenError::UndefinedFunction`
- Error includes function name and span for user-friendly reporting

---

## Future Extensions

- **Async runtime expansion** — more concurrency primitives (channels, semaphores)
- **Memory tracking** — hook malloc/free for profiling
- **Exception runtime** — throw/catch mechanism (Phase 4+)
- **Generics dispatch** — runtime polymorphism for generic functions
