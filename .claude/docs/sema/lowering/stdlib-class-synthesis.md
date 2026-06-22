# Stdlib class synthesis

`hir_builder/stdlib_class/` synthesises `HirType` for stdlib classes referenced by user code without explicit `use`. Split into role-specific sub-modules:

```
stdlib_class/
├── mod.rs                   — entry / dispatch (also: `synthesize_module_namespace`
│                              for `use std::module` reachability)
├── free_function.rs         — synthesise prelude free functions
├── native_fn.rs             — wrap `#[axle_native]` declarations
├── register.rs              — register synthesised types into the IdTable
├── register_methods.rs      — register each synthesised class's methods as functions
├── synthesize.rs            — build the HirTypeDef::Class from metadata
├── synthesize_interface.rs  — build the HirTypeDef::Interface from metadata
├── type_ref.rs              — turn `HirTypeRef` (metadata) into `HirType`
└── instantiate/
    ├── mod.rs               — `try_instantiate` orchestrator + `mono_dimension_in`
    ├── queries.rs           — `method_substitution`, `wrap_class_or_handle`
    ├── method_clone.rs      — clone a method body per mono dim
    ├── body_subst.rs        — substitute type params inside a method body
    └── subst.rs             — substitute type params in signatures
```

## The need

Checked exceptions (`IOException`, `NullPointerException`, …) are declared in `std/lang.axle`. User code writes:

```axle
fn main() throws IOException { ... }
```

without `use std::lang::IOException`. Sema must therefore synthesise a class reference on the fly.

Same for auto-imported classes (`Console`, `Math`, `Random`, etc.) listed in `prelude.toml::[builtin_classes]`.

## How it works

1. When `resolve_type` or a `catch e : X` encounters a `Named { "IOException" }` not resolved locally, `type_ref::lower_type_ref` checks `stdlib_meta.find_class_any_module("IOException")`.
2. If found, `synthesize::synthesize` materialises a `HirTypeDef::Class` in the current program, registers it in the `IdTable` at a new `TypeId`, and returns `HirType::User(id)`.
3. If no class matches, the same path falls back to `stdlib_meta.find_interface_any_module(name)` and calls `synthesize_interface::synthesize_interface` — stdlib functions taking an interface receiver (`ThreadPoolExecutor.execute(Runnable)`, `try-with-resources` on `Closeable`, …) reach this fallback. Only after both lookups miss does sema raise `stdlib_metadata_unknown_type`.
4. **Inheritance.** `synthesize` always prepends the immediate base class's field layout to the child's own (re-declared names dedupe, own shadows inherited) — `synthesize` short-circuits on `lookup_type`, so the parent walk is idempotent. This matters as soon as a child declares its own fields *and* extends a parent that has fields : `exception HttpException extends IOException { code: i32, … }` builds `[message, code]` rather than dropping the inherited `message`. Inherited entries are attributed to the call-site span (the user reference that triggered synthesis), not the parent class's source span.
5. The resulting HIR is indistinguishable from a locally-declared class — codegen can emit `__ctor` / `__dtor` / method calls normally. Interfaces yield a `HirTypeDef::Interface` with method signatures only ; bodies live in the implementing class.

### Class shapes (handle / exception-heap / regular-heap)

A field-bearing stdlib class is synthesised in one of three shapes:

- **Native handle class** — methods are all `native fn` (`is_native`).
  Added to `stdlib_handle_classes`, so the instance lowers to an `i64`
  registry handle; `new C()` calls the native factory
  `__axle_stdlib_<stem>_C_new` (`register_synthetic_ctor`), each method calls
  `__axle_stdlib_<stem>_C_<m>(handle, …)`. Backed by Rust `#[axle_native]`.
- **Exception heap class** — in the Throwable hierarchy (`is_exception_heap`).
  A heap struct; `register_exception_ctor` synthesises a real
  `this.message = message` ctor body so `super(message)` links.
- **Regular heap class** — has fields **and** at least one Axle-body method
  (`is_native == false`, body compiled into `stdlib.bc`). Not a handle: the
  instance is a heap struct pointer, `new C()` runs the standard
  `lower_alloc` + `invoke_ctor` path, and `register_external_ctor` registers
  an **extern** `Constructor` bound to the `__ctor` symbol `stdlib.bc` exports.
  Methods reuse `synthesise_native_fn` (the mangled extern resolves against the
  compiled body). `StringBuilder` (`axle/text/text.axle`) is the first such
  class. Two enablers make the symbols line up: `build.rs::rewrite_stdlib_names`
  mangles a non-generic `Class::__ctor` through `mangle_method`, and
  `type_ref::lower_type_ref` collapses a doubled `HeapOwned` (a class name
  already resolves to `HeapOwned(User)`, so a metadata `HeapOwned<Class>`
  return must not stack a second wrapper). The external-ctor path covers
non-generic classes; a generic class with a compiled body is synthesised
through the Phase 2 monomorphisation path below.

### Module-namespace reachability (`use std;` / `use std::concurrent;`)

`synthesize_module_namespace` (in `mod.rs`) walks every function the namespace covers and pulls a function in iff **every** user-type reference in its signature is synthesisable — i.e. resolves to a stdlib class **or** a stdlib interface. Functions whose signatures bottom out in something we can't materialise (enums, type aliases) stay reachable only through an explicit `use std::module::fn;`.

## Generic instantiation (Phase 2 mono)

For generic classes like `ArrayList<T>`, sema clones methods per instantiation:
- `ArrayList<i32>.add(i32)` → new `FunctionId` cloned from template, signature substituted
- `ArrayList<string>.add(string)` → another `FunctionId` cloned, another signature

Concrete types collapse to the 4 FFI mono dims (`i32` / `i64` / `f64` / `string`) via `mono_dimension_in`. Every **class** type-arg — whether an `i64`-handle stdlib class or an 8-byte heap pointer — collapses to the `i64` dimension, because both are 64-bit-wide values at the ABI level. A handle class MUST route through `i64`, never `i32`: a 64-bit raw pointer through the `_i32` shim would truncate every store at the call boundary.

The `LowerCtx::generic_instances` cache (keyed by `(template_id, mono_dims)`) ensures two instantiations whose type-args share an ABI dimension reuse one instantiated `TypeId`: `ArrayList<File>` and `ArrayList<Socket>` both collapse to `["i64"]`, so the second reuses the first's instance (and its frozen `type_args`, which `method_substitution` returns to type generic-method returns). `ArrayList<i32>` stays a distinct `i32`-dimension instance.

A `LowerCtx::instantiate_depth` counter bounds `try_instantiate` recursion at 64 levels — a self-referential generic such as `class Bad<T> { x: Bad<Box<T>>; }` is rejected with `E0001 generic_instantiation_too_deep` before it blows the stack, instead of recursing forever.

## Interfaces

`StdlibMetadata.modules[*].hir.interfaces: Vec<HirInterfaceExport>` carries every stdlib interface declaration (`Runnable`, `Closeable`, …) and is reachable through `lookup_interface(module, name)` / `find_interface_any_module(name)`. Implementing-class metadata holds the interface names in `HirClassExport.implements`, so `class X implements Runnable` can be validated against the actual stdlib `Runnable` signature rather than treated as opaque.

`synthesize_interface` mirrors the class synthesis path : it reserves the `TypeId` and registers the name early so recursive method-signature lowering can resolve self-references, lowers each method through `with_saved_fn_counters` (param-id allocation is local to the method — see also `register::register_synthetic_ctor` and `native_fn::synthesise_native_fn` for the same shape), then back-fills the `methods` + `extends` slots once every nested signature is resolved. Parent interfaces are recursed transitively ; each recursive call is idempotent and counter-safe.

## FFI mangling

Cloned methods carry the mangled name `__axle_stdlib_<mod>_<Class>_<dim>_<method>`. See `crates/axle_stdlib/README.md` (step 2) for FFI detail.

## See also

- [`type-resolution.md`](type-resolution.md) — IdTable + ScopeEnv (main path)
- `crates/axle_stdlib/README.md` — FFI mangling + prelude.toml
- `crates/axle_hir/README.md` — HirType::User + HirTypeDef::Class (step 2)
