# Naming — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`

`axle_hir::naming` (`crates/axle_hir/src/naming.rs`) carries the name
mangling helpers shared by sema and codegen. **Never hand-mangled** at
the call site.

Two separators, deliberately distinct: the **HIR key** uses `::`
(`QUALIFIED_SEP`); the **LLVM symbol** uses `.` (`LLVM_SEP`). A class
method's HIR lookup key is `"Counter::inc"`, its LLVM symbol is
`"Counter.inc"`.

## Functions

| Helper | Input | Output | Use |
|---|---|---|---|
| `qualify(class, member)` | `("Counter", "inc")` | `"Counter::inc"` | HIR key for a class member |
| `ctor_of(class)` | `"Box"` | `"Box::__ctor"` | Synthetic constructor key |
| `dtor_of(class)` | `"Box"` | `"Box::__dtor"` | Synthetic destructor key |
| `llvm_name(class, member)` | `("Counter", "inc")` | `"Counter.inc"` | LLVM symbol for a class method |
| `is_internal(name)` | `"__ctor"` | `true` | Synthetic `__`-prefixed name |
| `is_synthetic_function(name)` | `"Box::__ctor"` | `true` | Ctor/dtor (LSP hides these) |

Constants: `CTOR_SUFFIX` (`"::__ctor"`), `CTOR_NAME` (`"__ctor"`),
`DTOR_SUFFIX` (`"::__dtor"`), `DTOR_NAME` (`"__dtor"`), `QUALIFIED_SEP`
(`"::"`), `LLVM_SEP` (`"."`), `INTERNAL_PREFIX` (`"__"`),
`SELF_PARAM_NAME` (`"self"` — the implicit receiver param, matched
verbatim by `hir_codegen::functions` to locate `current_self`),
`TASK_TYPE_NAME` / `FUTURE_TYPE_NAME` / `SHARED_TYPE_NAME` /
`WEAK_TYPE_NAME` (the built-in generic wrappers).

Async-frame naming (the `async fn` → coroutine-frame lowering) lives
here too: `async_frame_name(fn_name)` (`"__AsyncFrame$<fn>"`),
`ASYNC_STATE_FIELD` (`"__state"`), `ASYNC_FRAME_PARAM_NAME`
(`"__frame"`), `async_pend_field_name(i)`, `async_await_temp_name(id)`.
Temp/label helpers: `string_temp_name(id)`, `fallback_local_label(id)`.

## Why centralise

If mangling were hand-typed at each call site (`format!("{}::__ctor", class)`), a convention refactor (e.g. changing `__ctor` to `__init`) would require modifying dozens of sites with risk of omission.

With `axle_hir::naming::ctor_of`, the change is local to one function. `grep` validates no call site uses a literal `"::__ctor"`.

## Convention enforcement

Hand-typed mangling patterns (a literal `"::__ctor"`, an inline `format!("{}::…", class)`) are caught in review: `@reviewer` flags any call site that builds a mangled name itself instead of going through an `axle_hir::naming::*` factory. A roadmap item in `.claude/roadmap/remaining.md` tracks promoting this to a mechanical grep-gate.

## See also

- [`type-mapping.md`](type-mapping.md) — how User types are declared (Pass 0)
- [`labels.md`](labels.md) — another centralised constant family
- [`../runtime-interface/ffi-resolver.md`](../runtime-interface/ffi-resolver.md) — runtime symbol resolution
