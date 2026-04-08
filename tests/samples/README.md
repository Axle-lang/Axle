# Axle Compiler Test Samples

Unified test sample directory for the Axle compiler. All `.axle` files are written in TypeScript-like syntax with colon-separated type annotations.

## Directory Structure

### 01_basics/
Fundamental language features:
- `hello.axle` - Hello World program
- `variables.axle` - Variable declarations (let, const)
- `characters.axle` - Character literals
- `booleans.axle` - Boolean values and operations
- `primitive_literals.axle` - Number literals (decimal, hex, binary, octal, scientific)

### 02_functions/
Function declarations and calls:
- `simple_function.axle` - Basic function definition and invocation
- `function_params.axle` - Functions with parameters and return types

### 03_arithmetic/
Arithmetic and logical operations:
- `operators.axle` - Basic arithmetic (+, -, *, /, %)
- `comparison.axle` - Comparison operators (==, !=, <, <=, >, >=)
- `bitwise.axle` - Bitwise operations (&, |, ^, ~, <<, >>)

### 04_control_flow/
Control flow structures:
- `if_else.axle` - Conditional branching
- `loops.axle` - while, for, do-while loops
- `match.axle` - Pattern matching with match expressions

### 05_types/
Type system and complex types:
- `arrays.axle` - Array declarations and access
- `strings.axle` - String literals and interpolation
- `pointers.axle` - Pointer types and dereferencing
- `generics.axle` - Generic types and functions

### 06_oop/
Object-oriented programming:
- `struct.axle` - Struct definitions and field access
- `class.axle` - Class definitions and inheritance
- `interface.axle` - Interface definitions and implementations
- `enums.axle` - Enum types and pattern matching

### 07_advanced/
Advanced language features:
- `exceptions.axle` - Exception handling (try/catch/throw)
- `async_await.axle` - Asynchronous functions
- `memory.axle` - Manual memory management (malloc/free)
- `annotations.axle` - Annotations/attributes
- `imports.axle` - Module imports
- `complex_patterns.axle` - Combined features example

### compile_pass/
Valid programs that should compile and run successfully:
- `hello.axle` - Simple Hello World
- `variables.axle` - Variable declarations
- `return_value.axle` - Function with return value

### compile_fail/
Programs with intentional errors (for testing error detection):
- `type_mismatch.axle` - Type mismatch errors

## Syntax

All files use TypeScript-like syntax:

```axle
// Function declaration: fn name(param : type) : returnType
fn add(a : i32, b : i32) : i32 {
    return a + b;
}

// Variable declaration: let name : type = value
let x : i32 = 42;
const PI : f64 = 3.14159;

// Struct: field : type
struct Point {
    x : f64,
    y : f64
}

// Interface: method(params : type) : returnType
interface Drawable {
    draw() : void;
}
```

## Testing Strategy

Each `.axle` file can be tested against:
1. **Lexer** (`axle_lexer`): Tokenization must succeed
2. **Parser** (`axle_parser`): Syntax parsing must succeed
3. **Semantic Analysis** (`axle_sema`): Type checking must pass
4. **Code Generation** (`axle_codegen`): LLVM IR generation must succeed

Test files in `compile_pass/` should pass all phases.
Test files in `compile_fail/` should fail at semantic analysis or later.

## Contributing

When adding new test samples:
1. Choose the appropriate subdirectory based on feature being tested
2. Use consistent TypeScript-like syntax with colon separators
3. Keep examples focused and minimal
4. Add a comment describing what is being tested
5. Update this README if adding new categories
