# Naming — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`

`axle_hir::naming` (`crates/0-base/axle_hir/src/naming.rs`) carries the name
mangling helpers shared by sema and codegen. Its sibling
`crates/0-base/axle_hir/src/naming/handles.rs` carries the compiler-recognised
method names of stdlib handle classes (`THREAD_RUN_METHOD`,
`CLOSEABLE_TRAIT_NAME`, …), re-exported through `naming` so a caller never
names the sibling. **Never hand-mangled** at the call site.

Two separators, deliberately distinct: the **HIR key** uses `::`
(`QUALIFIED_SEP`); the **LLVM symbol** uses `.` (`LLVM_SEP`). A class
method's HIR lookup key is `"Counter::inc"`, its LLVM symbol is
`"Counter.inc"`.

## Functions

| Helper | Input | Output | Use |
|---|---|---|---|
| `qualify(class, member)` | `("Counter", "inc")` | `"Counter::inc"` | HIR key for a class member |
| `crate_qualify(krate, item)` | `("std", "print")` | `"std::print"` | Crate-qualified HIR resolution key (cross-crate registration) |
| `short_method_name(full)` | `"Counter::inc"` / `"Counter.inc"` | `"inc"` | Strips the class qualifier (either separator) — SSOT both the stdlib build and generic-method-slot remap key on |
| `ctor_of(class)` | `"Box"` | `"Box::__ctor"` | Synthetic constructor key |
| `dtor_of(class)` | `"Box"` | `"Box::__dtor"` | Synthetic destructor key |
| `llvm_name(class, member)` | `("Counter", "inc")` | `"Counter.inc"` | LLVM symbol for a class method |
| `qualified_method_key(class, method)` | `("Counter", "inc")` | `"Counter.inc"` | The `Class.method` stdlib **export-key** convention (`.` separator — distinct from `qualify`'s `::` HIR key) |

A **method's `HirFunction::name` is that qualified form**, without exception: a
user declaration and an Axle-bodied stdlib method are minted with
`naming::llvm_name`, and `synthesise_native_fn` mints the stub of an FFI one with
`qualified_method_key` — the same spelling the metadata carries, while
`link_symbol` holds the mangled symbol. A bare method name would name a *different*
member than a user function of that name while looking exactly like it, and every
scan of `program.functions` keyed on the name reads the first hit. So a reader
that means the member calls `HirFunction::member_name` (which is
`short_method_name`), and nothing compares a bare name against the whole table.
| `is_qualified_method_key(name)` | `"Counter.inc"` | `true` | Detects the export-key form above |
| `impl_self_fn(trait_name, idx)` | `("Show", 0)` | HIR key for a trait's `impl Self` branch | consumed by `hir_builder::…::trait_fallback::impl_self_fn_for` |
| `trait_box_class(trait, prim)` / `trait_box_shim(box, method)` | — | primitive→trait coercion box naming (field `TRAIT_BOX_FIELD` = `"value"`) | primitive boxing into a trait object |
| `is_internal(name)` | `"__ctor"` | `true` | Synthetic `__`-prefixed name |
| `is_synthetic_function(name)` | `"Box::__ctor"` | `true` | Ctor/dtor (LSP hides these) |

Constants: `CTOR_SUFFIX` (`"::__ctor"`), `CTOR_NAME` (`"__ctor"`),
`DTOR_SUFFIX` (`"::__dtor"`), `DTOR_NAME` (`"__dtor"`), `QUALIFIED_SEP`
(`"::"`), `LLVM_SEP` (`"."`), `INTERNAL_PREFIX` (`"__"`),
`TRAIT_BOX_FIELD` (`"value"`),
`SELF_PARAM_NAME` (`"self"` — the implicit receiver param, matched
verbatim by `hir_codegen::functions` to locate `current_self`),
`FUTURE_TYPE_NAME` / `SHARED_TYPE_NAME` /
`WEAK_TYPE_NAME` (the built-in generic wrappers), `THREAD_TYPE_NAME`
(`"Thread"` — the class whose `run` / `create` statics the launch recogniser
matches, beside `handles.rs`'s `THREAD_RUN_METHOD` / `THREAD_CREATE_METHOD` /
`THREAD_JOIN_METHOD`).

**Checked-exception / cross-crate-resolution constants** (drive the sema
exception checks, not codegen mangling): `CLOSEABLE_TRAIT_NAME`
(`"Closeable"`) and `STDLIB_EXCEPTION_NAMES`.
That list does not decide throwability — that is the stamped
`HirTypeDef::Exception` variant, carried across the crate boundary by
`HirClassExport::is_exception`. `STDLIB_EXCEPTION_NAMES` is only the closed
set of names the stdlib self-build may fail to resolve across the
stdlib / runtime boundary.

Async-frame naming (the `async fn` → coroutine-frame lowering) lives
here too: `async_frame_name(fn_name)` (`"__AsyncFrame$<fn>"`),
`ASYNC_STATE_FIELD` (`"__state"`), `ASYNC_STATE_FIELD_INDEX` (`0` — the
frame field index of `__state`, read by frame synthesis),
`ASYNC_FRAME_PARAM_NAME` (`"__frame"`), `async_pend_field_name(i)`,
`async_await_temp_name(id)`. Temp/label helpers: `string_temp_name(id)`,
`fallback_local_label(id)`, `fallback_param_label(id)`,
`synthetic_arg_name(i)`.

## Why centralise

If mangling were hand-typed at each call site (`format!("{}::__ctor", class)`), a convention refactor (e.g. changing `__ctor` to `__init`) would require modifying dozens of sites with risk of omission.

With `axle_hir::naming::ctor_of`, the change is local to one function. `grep` validates no call site uses a literal `"::__ctor"`.

## Convention enforcement

Hand-typed mangling patterns (a literal `"::__ctor"`, an inline `format!("{}::…", class)`) are caught in review: `@reviewer` flags any call site that builds a mangled name itself instead of going through an `axle_hir::naming::*` factory. No mechanical gate holds it.

## See also

- [`type-mapping.md`](type-mapping.md) — how User types are declared (Pass 1)
- [`labels.md`](labels.md) — another centralised constant family
- [`../runtime-interface/ffi-resolver.md`](../runtime-interface/ffi-resolver.md) — runtime symbol resolution
