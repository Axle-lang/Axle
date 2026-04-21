# Integration Tests for Module Imports and Cross-File Declarations

This directory contains comprehensive integration tests for the Axle compiler's module import system and cross-file function/class/type declarations.

## Test Structure

### Basic Relative Imports
- **`lib.axle`** and **`main.axle`**: Test basic relative file imports (`./<name>`)
  - Exports simple utility functions: `add`, `multiply`, `greet`, `is_even`
  - Main imports and calls all exported functions
  - Tests: Function export, single-file import, basic function calls

- **`main_with_utils.axle`** and **`utils/math_helpers.axle`**: Test nested relative imports (`./subdir/<name>`)
  - Utility module in subdirectory exports: `square`, `double`, `abs`, `factorial`
  - Main imports from nested path and uses all functions
  - Tests: Nested path resolution, deep relative imports

### Complex Module Dependencies
- **`complex/` directory**: Tests multi-level imports with re-exports
  - `string_utils.axle`: Base module exporting string functions
  - `formatting.axle`: Intermediate module that imports from string_utils and re-exports wrapped functions
  - `main.axle`: Top-level module that imports from formatting
  - Tests: Import chains, function wrapping, transitive imports

### Aliased Imports
- **`aliases/` directory**: Tests import aliasing with `as` keyword
  - `operations.axle`: Exports basic math operations
  - `main.axle`: Imports with aliases (e.g., `sum as add`, `product as multiply`)
  - Tests: Single and multiple aliases, alias shadowing safety

### Object-Oriented Imports
- **`oop_import/` directory**: Tests importing classes across files
  - `person.axle`: Exports classes `Person` and `Company` with methods
  - `main.axle`: Imports classes and instantiates objects
  - Tests: Class export/import, method calls on imported classes, instance creation

### Type Imports
- **`types_import/` directory**: Tests importing structs and enums across files
  - `data_types.axle`: Exports types `Point`, `Rectangle`, `Color`, `Status`
  - `main.axle`: Imports types and uses them in pattern matching and construction
  - Tests: Struct field initialization, enum pattern matching, type usage

## Compilation Expectations

### Compile Pass Tests (`compile_pass/`)
All files in `compile_pass/imports/` and subdirectories should compile successfully:
- `helpers.axle` + `multi_import.axle`: Basic multi-item import
- `helpers.axle` + `subdir/nested.axle`: Parent directory imports with `../`

All files in `08_modules/` should parse and analyze successfully (though some may not fully resolve at link time due to local import resolution not yet being implemented).

### Compile Fail Tests (`compile_fail/`)
- `import_errors/undefined_import.axle`: Importing from non-existent file
- `import_errors/undefined_symbol.axle`: Importing undefined symbol from valid module

## What Gets Tested

### Lexer/Parser Phase
✅ All import syntax:
- Named imports: `import { name } from "..."`
- Multiple imports: `import { a, b, c } from "..."`
- Aliased imports: `import { name as alias } from "..."`
- Mixed aliases: `import { a as x, b, c as z } from "..."`
- Relative paths: `"./file"`, `"../sibling"`, `"./subdir/file"`
- Stdlib imports: `"std/io"`, `"std/system"`

### Semantic Analysis Phase
✅ Symbol resolution:
- Function definitions and exports
- Class definitions with methods
- Struct definitions
- Enum definitions
- Function calls on imported symbols
- Type checking with imported types
- Variadic function support with imports

🚧 Not yet implemented (Phase XX):
- Local file loading and parsing (currently falls back to opaque imports)
- Full resolution of relative imports to actual declarations
- Circular dependency detection
- Export-only declarations (currently treat as regular declarations)

## Usage in Tests

To run semantic analysis on these samples:
```bash
cargo test -p axle_sema -- test_import
```

To verify lexer/parser on all samples:
```bash
cd tests && cargo test test_samples_lexer
```

## Future Enhancements

1. **Local Import Resolution**: Implement Phase XX to load and parse `.axle` files referenced in local imports
2. **Circular Dependency Detection**: Detect and report cycles in module dependencies
3. **Export Keywords**: Add `export` keyword support for more explicit APIs
4. **Module Visibility**: Support private/public access control across module boundaries
5. **Namespace Exports**: Support `import * as module from "..."`
6. **Re-exports**: Support `export { symbol } from "..."`
