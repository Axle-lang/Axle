# Naming — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`

`axle_hir::naming` carries LLVM-name mangling helpers. **Never hand-mangled** at the call site.

## Functions

| Helper | Input | Output | Use |
|---|---|---|---|
| `qualify(class, method)` | `("MyClass", "foo")` | `"MyClass::foo"` | Class methods |
| `ctor_of(class)` | `"MyClass"` | `"MyClass::__ctor"` | Synthetic constructor |
| `dtor_of(class)` | `"MyClass"` | `"MyClass::__dtor"` | Synthetic destructor |
| `llvm_name(fn_id, hir)` | `(fid, &hir)` | `"function_name"` or `"MyClass::method"` | Generic fallback |
| `SELF_PARAM_NAME` | const | `"this"` | Self param name |

## Why centralise

If mangling were hand-typed at each call site (`format!("{}::__ctor", class)`), a convention refactor (e.g. changing `__ctor` to `__init`) would require modifying dozens of sites with risk of omission.

With `axle_hir::naming::ctor_of`, the change is local to one function. `grep` validates no call site uses a literal `"::__ctor"`.

## Convention enforcement

A `tools/check_no_hand_mangle.sh` linter (roadmap) greps for hand-typed patterns and fails on hits. Until then, `@reviewer` flags any occurrence.

## See also

- [`type-mapping.md`](type-mapping.md) — how User types are declared (Pass 0)
- [`labels.md`](labels.md) — another centralised constant family
- [`../runtime-interface/ffi-resolver.md`](../runtime-interface/ffi-resolver.md) — runtime symbol resolution
