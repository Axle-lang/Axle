# Stdlib class synthesis

`hir_builder/stdlib_class/` synthesises `HirType` for stdlib classes referenced by user code without explicit `use`. Split into role-specific sub-modules:

```
stdlib_class/
├── mod.rs                   — entry / dispatch (also: `synthesize_module_namespace`
│                              for `use std::module` reachability)
├── free_function.rs         — synthesise prelude free functions
├── generic_template.rs      — rebuild a generic class template from carried bodies
├── body_remap.rs            — remap carried-body ids onto the user program
│                              (`remap_stdlib_body` + `MethodSlotRemapper`)
├── native_fn.rs             — wrap `#[axle_native]` declarations
├── register.rs              — register synthesised types into the IdTable
├── register_methods.rs      — register each synthesised class's methods as functions
├── synthesize.rs            — build the HirTypeDef::Class / ::Exception from metadata
├── synthesize_trait.rs      — build the HirTypeDef::Trait from metadata
├── type_ref.rs              — turn `HirTypeRef` (metadata) into `HirType`
└── instantiate/
    ├── mod.rs               — `try_instantiate` orchestrator + `mono_dimension_in`
    ├── queries.rs           — `method_substitution`, `wrap_class_or_handle`
    ├── method_clone.rs      — clone a method body per instantiation
    ├── body_subst.rs        — `BodySubstituter`: substitute type params inside a body
    ├── match_type_fold.rs   — collapse now-concrete `match type` nodes
    ├── element_ownership.rs — per-instance element co-ownership / reclaim rewrites
    ├── free_fn.rs           — generic free-function monomorphisation
    ├── bounds.rs            — bound enforcement (E0601) + the E0604 gate
    ├── table_rebuild.rs     — rebuild the instance's method table
    ├── when_materialise.rs  — instantiation-trigger decision
    └── subst.rs             — substitute type params in signatures
```

## The need

Checked exceptions (`IOException`, `NullPointerException`, …) are declared in `std/lang.axle`. User code writes:

```axle
fn main() : void ! IOException { ... }
```

without `use std::lang::IOException`. Sema must therefore synthesise a class reference on the fly.

Same for auto-imported classes (`Console`, `Math`, `Random`, etc.) listed in `prelude.toml::[builtin_classes]`.

## How it works

1. When `resolve_type` or a `catch e : X` encounters a `Named { "IOException" }` not resolved locally, `type_ref::lower_type_ref` checks `stdlib_meta.find_class_any_module("IOException")`.
2. If found, `synthesize::synthesize` materialises a type-def in the current program — a `HirTypeDef::Exception` when the export carries `is_exception` (or its parent is already throwable), a `HirTypeDef::Class` otherwise — registers it in the `IdTable` at a new `TypeId`, and returns `HirType::User(id)`. The flag is the `exception` keyword's verdict, written by the stdlib / runtime build; the circuit is read, never re-derived from the class's name. `HirProgram::class_is_throwable` reads the variant directly.
3. If no class matches, the same path falls back to `stdlib_meta.find_trait_any_module(name)` and calls `synthesize_trait::synthesize_trait` — stdlib functions taking a trait receiver (`ThreadPoolExecutor.execute(Runnable)`, `try-with-resources` on `Closeable`, …) reach this fallback. Only after both lookups miss does sema raise `stdlib_metadata_unknown_type`.
4. **Inheritance.** `synthesize` always prepends the immediate base class's field layout to the child's own (re-declared names dedupe, own shadows inherited) — `synthesize` short-circuits on `lookup_type`, so the parent walk is idempotent. This matters as soon as a child declares its own fields *and* subclasses a parent that has fields : `exception HttpException : IOException { code: i32, … }` builds `[message, code]` rather than dropping the inherited `message`. Inherited entries are attributed to the call-site span (the user reference that triggered synthesis), not the parent class's source span.
5. The resulting HIR is indistinguishable from a locally-declared class — codegen can emit `__ctor` / `__dtor` / method calls normally. Traits yield a `HirTypeDef::Trait` with method signatures only ; bodies live in the implementing class.

### Class shapes (handle / exception-heap / regular-heap)

A field-bearing stdlib class is synthesised in one of three shapes. The
handle-vs-regular verdict is `declares_native_instance_method` — see
§"The handle discriminator" below; it drives the allocation, so an error
in *either* direction miscompiles.

- **Native handle class** — declares at least one `native fn m(self, …)`.
  Added to `stdlib_handle_classes`, so the instance lowers to an `i64`
  registry handle; `new C()` calls the native factory
  `__axle_stdlib_<stem>_C_new` (`register_synthetic_ctor`), each method calls
  `__axle_stdlib_<stem>_C_<m>(handle, …)`. Backed by Rust `#[axle_native]`.
- **Exception heap class** — declared with the `exception` keyword (`is_exception_heap`),
  stamped as the distinct `HirTypeDef::Exception` variant. A heap struct;
  `register_exception_ctor` synthesises a real `self.message = message` ctor
  body so `super(message)` links.
- **Regular heap class** — declares **no** native instance method; its ctor
  and methods are Axle bodies compiled into `stdlib.bc`. Not a handle: the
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

### The handle discriminator

`synthesize` reads the class's **native instance surface**: a class is a
native handle class iff it declares at least one `native fn m(self, …)`
(`is_native && !is_static` on the method's `HirFunctionExport`). That
declaration *is* the handle receiver ABI — the paired Rust shim takes the
`handle : i64` as its first parameter, and the FFI coherence check in
`axle_stdlib`'s build fails otherwise — so such a class cannot have struct
instances. The verdict is stamped once, on `HirProgram::stdlib_handle_classes`;
codegen only reads it (CONV-001).

Two discriminators are wrong, in the two opposite dangerous directions:

- *"has no Axle-body method"* misses in the **regular→handle** direction: a
  pure-Axle façade over a sibling `native fn …Raw` (the shape an enum-typed
  builder needs — `setMethod(m : HttpMethod)` delegating to
  `setMethodRaw(m : i32)`) is an Axle body, so it would flip a handle class
  onto the struct-alloc path and let `new C()` hand codegen a struct whose
  handle slot is never written by the native factory. `static fn` bodies are
  the same trap: `Process` pairs eight native instance methods with two
  `static fn` delegates.
- *the field shape* misses in the **handle→regular** direction: a regular
  class may itself carry a lone `handle : i64` — `FileInputStream` holds its
  libc `FILE*` there — while every method is a compiled Axle body.

A `static native fn` (`HttpClient::getAsync`) is not evidence either: it
carries no receiver, so it says nothing about how an instance crosses the FFI.

What it still misses: a handle class whose *entire* instance surface is
Axle façades (no `native fn` left to key on) reads as regular. Nothing in
the metadata could distinguish it — the fact lives in the Rust side's
`_new` shim, which `HirClassExport` does not carry — and no such class can
be written today, since a façade needs a native instance method to delegate
to.

### The ctor table key (`"new"` vs `"__ctor"`)

Every ctor synthesiser routes its `method_tables` key through the single
`register::ctor_table_key`, so the dual-key convention can never silently
disagree across the ctor forms. A **handle class** has no mangled `__ctor`
— only a native `_new` symbol — so its ctor keys under
`abi::stdlib_naming::CTOR_METHOD_KEY` (`"new"`), the slot the handle-`new`
lowering probes. Every other class (exception roots, body-bearing regular
heap classes, generic reconstructions) keys under `naming::CTOR_NAME`
(`"__ctor"`), consulted by `invoke_ctor` / `check_ctor_signature`. Deciding
by handle-class-ness mirrors `ctor_self_param`: a heap ctor keyed under
`"new"` (or vice versa) would make `new Class(args)` unresolvable.

### Module-namespace reachability (`use std;` / `use std::concurrent;`)

`synthesize_module_namespace` (in `mod.rs`) walks every function the namespace covers and pulls a function in iff **every** user-type reference in its signature is synthesisable — i.e. resolves to a stdlib class **or** a stdlib trait. Functions whose signatures bottom out in something we can't materialise (enums, type aliases) stay reachable only through an explicit `use std::module::fn;`.

## Generic instantiation — full monomorphisation

For generic classes like `ArrayList<T>`, sema clones methods per instantiation:
- `ArrayList<i32>.add(i32)` → new `FunctionId` cloned from template, signature substituted
- `ArrayList<string>.add(string)` → another `FunctionId` cloned, another signature

The `LowerCtx::generic_instances` cache is keyed on the **concrete
type-argument tuple**, not an ABI dimension: `ArrayList<File>` and
`ArrayList<Socket>` are **distinct instances**, each with its own real
`type_args` (the value `method_substitution` returns to type generic-method
returns). Nothing collapses to a shared `_i64` instance, and the return type
is never frozen across uses. FFI mangling maps each arg to a
mono dimension *for the symbol name only*; the instance identity is the
concrete type-argument tuple.

For the **pure-Axle generic stdlib classes** (`HashMap`/`HashSet`/`ArrayList`)
the cloned methods are not stub signatures linking precompiled `stdlib.bc`
symbols: their full bodies travel in the metadata and are monomorphised +
emitted into the user module locally. See
[`stdlib-generic-monomorphisation.md`](stdlib-generic-monomorphisation.md).

A `LowerCtx::instantiate_depth` counter bounds `try_instantiate` recursion at
`axle_common::limits::MAX_INSTANTIATE_DEPTH` (64) — a self-referential generic
such as `class Bad<T> { x: Bad<Box<T>>; }` is rejected with
`E0001 generic_instantiation_too_deep` before it blows the stack.

## Traits

`StdlibMetadata.modules[*].hir.traits: Vec<HirTraitExport>` carries every stdlib trait declaration (`Runnable`, `Closeable`, …) and is reachable through `lookup_trait(module, name)` / `find_trait_any_module(name)`. Implementing-class metadata holds the trait names in `HirClassExport.implements`, so `class X : Runnable` can be validated against the actual stdlib `Runnable` signature rather than treated as opaque.

`synthesize_trait` mirrors the class synthesis path : it reserves the `TypeId` and registers the name early so recursive method-signature lowering can resolve self-references, lowers each method through `with_saved_fn_counters` (param-id allocation is local to the method — see also `register::register_synthetic_ctor` and `native_fn::synthesise_native_fn` for the same shape), then back-fills the `methods` + `extends` slots once every nested signature is resolved. Parent traits are recursed transitively ; each recursive call is idempotent and counter-safe.

## FFI mangling

Cloned methods carry the mangled name
`__axle_stdlib_<mod>_<Class>_<dim>_<method>`, where `<dim>` is one of the
mono-dimension tags `axle_hir::ty::dimension::MONO_DIM_{I32,I64,F64,STRING}`
(mirrored by `axle_common::abi::stdlib_symbol::MONO_DIMS`) — the dimension
keys the *symbol name only*; the instance identity is the concrete
type-argument tuple (see the generic-instantiation section above). The
qualified `"Class.method"` export/resolution key goes through the
`axle_hir::naming` helpers (`qualified_method_key`), never a hand-spliced
string. See `crates/5-stdlib/axle_stdlib/README.md` (step 2) for FFI detail.

## See also

- [`type-resolution.md`](type-resolution.md) — IdTable + ScopeEnv (main path)
- `crates/5-stdlib/axle_stdlib/README.md` — FFI mangling + prelude.toml
- `crates/0-base/axle_hir/README.md` — HirType::User + HirTypeDef::Class (step 2)
