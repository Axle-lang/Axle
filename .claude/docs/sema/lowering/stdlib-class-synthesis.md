# Stdlib class synthesis

`hir_builder/stdlib_class/` synthesises `HirType` for stdlib classes referenced by user code without explicit `use`. Split into role-specific sub-modules:

```
stdlib_class/
├── mod.rs                   — entry / dispatch
├── free_function.rs         — synthesise prelude free functions
├── native_fn.rs             — wrap `#[axle_native]` declarations
├── register.rs              — register synthesised types into the IdTable
├── synthesize.rs            — build the HirTypeDef from metadata
├── type_ref.rs              — turn `HirTypeRef` (metadata) into `HirType`
└── instantiate/
    ├── mod.rs               — `try_instantiate` orchestrator
    ├── method_clone.rs      — clone a method body per mono dim
    └── subst.rs             — substitute type params in signatures
```

## The need

Java-style exceptions (`IOException`, `NullPointerException`, …) are declared in `std/lang.axle`. User code writes:

```axle
fn main() throws IOException { ... }
```

without `use std::lang::IOException`. Sema must therefore synthesise a class reference on the fly.

Same for auto-imported classes (`Console`, `Math`, `Random`, etc.) listed in `prelude.toml::[builtin_classes]`.

## How it works

1. When `resolve_type` or a `catch (X e)` encounters a `Named { "IOException" }` not resolved locally, it checks `stdlib_meta.lookup_class_any_module("IOException")`.
2. If found, `stdlib_class::try_instantiate` synthesises a `HirTypeDef::Class` in the current program, registers it in the `IdTable` at a new `TypeId`, and returns `HirType::User(id)`.
3. The resulting HIR is indistinguishable from a locally-declared class — codegen can emit `__ctor` / `__dtor` / method calls normally.

## Generic instantiation (Phase 2 mono)

For generic classes like `ArrayList<T>`, sema clones methods per instantiation:
- `ArrayList<i32>.add(i32)` → new `FunctionId` cloned from template, signature substituted
- `ArrayList<string>.add(string)` → another `FunctionId` cloned, another signature

Concrete types collapse to the 4 mono dims (`i32` / `i64` / `f64` / `string`); a `MyUserClass` collapses to `i32` (user classes are represented as `i32` handles at the runtime ABI).

The `LowerCtx::generic_instances` cache (keyed by `(template_id, mono_dims)`) ensures `ArrayList<MyClass>` and `ArrayList<i32>` share the same instantiated `TypeId`.

A `LowerCtx::instantiate_depth` counter bounds `try_instantiate` recursion at 64 levels — a self-referential generic such as `class Bad<T> { x: Bad<Box<T>>; }` is rejected with `E0001 generic_instantiation_too_deep` before it blows the stack, instead of recursing forever.

## Interfaces

`StdlibMetadata.modules[*].hir.interfaces: Vec<HirInterfaceExport>` carries every stdlib interface declaration (`Runnable`, `Closeable`, …) and is reachable through `lookup_interface(module, name)` / `find_interface_any_module(name)`. Implementing-class metadata holds the interface names in `HirClassExport.implements`, so `class X implements Runnable` can be validated against the actual stdlib `Runnable` signature rather than treated as opaque.

## FFI mangling

Cloned methods carry the mangled name `__axle_stdlib_<mod>_<Class>_<dim>_<method>`. See `crates/axle_stdlib/README.md` (step 2) for FFI detail.

## See also

- [`type-resolution.md`](type-resolution.md) — IdTable + ScopeEnv (main path)
- `crates/axle_stdlib/README.md` — FFI mangling + prelude.toml
- [`../../hir/`](../../hir/) — HirType::User + HirTypeDef::Class (step 2)
