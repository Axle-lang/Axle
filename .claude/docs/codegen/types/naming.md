# Naming — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`

**What.** The helpers that build every mangled name codegen and sema share: HIR keys, synthetic constructor and destructor names, LLVM symbols and async-frame names.

**Why.** A name built in two places drifts. A convention change (say `__ctor` to `__init`) must land in one function.

**How.** Call the factory; never format the string at the call site. The two separators below are deliberately different.

`axle_hir::naming` (`crates/0-base/axle_hir/src/naming.rs`) carries the name
mangling helpers shared by sema and codegen. Its sibling
`crates/0-base/axle_hir/src/naming/handles.rs` carries the compiler-recognised
method and trait names of stdlib handle classes (`THREAD_RUN_METHOD`,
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
| `ctor_of(class)` | `"Box"` | `"Box::__ctor"` | Synthetic constructor key (the first constructor of a class) |
| `ctor_of_indexed(class, idx)` | `("Box", 1)` | `"Box$1::__ctor"` | Constructor key for the `idx`-th constructor in declaration order; index 0 is `ctor_of` |
| `dtor_of(class)` | `"Box"` | `"Box::__dtor"` | Synthetic destructor key |
| `llvm_name(class, member)` | `("Counter", "inc")` | `"Counter.inc"` | LLVM symbol for a class method, and the name sema gives a method's `HirFunction` |
| `qualified_method_key(class, method)` | `("Counter", "inc")` | `"Counter.inc"` | The `Class.method` stdlib **export-key** convention (`.` separator — distinct from `qualify`'s `::` HIR key) |
| `is_qualified_method_key(name)` | `"Counter.inc"` | `true` | Detects the export-key form above |
| `impl_method_fn(trait_name, method, block_idx)` | `("Show", "hash", 0)` | `"Show$impl$hash$0"` | HIR key for an impl-block arm; consumed by `type_def::TraitImplLowering` and `prim_bound_dispatch::Retargeter` |
| `trait_box_class(trait, prim)` / `trait_box_shim(box, method)` | `("Doubler", "i32")` / `("__box$Doubler$i32", "double")` | `"__box$Doubler$i32"` / `"__box$Doubler$i32$unbox$double"` | Primitive→trait coercion box and its unbox shim (field `TRAIT_BOX_FIELD` = `"value"`) |
| `is_internal(name)` | `"__ctor"` | `true` | Synthetic `__`-prefixed name |
| `is_synthetic_function(name)` | `"Box::__ctor"` | `true` | Ctor/dtor, by terminal suffix; completion, call hierarchy and semantic tokens hide these |
| `member_name` (on `HirFunction`) | `"Counter.inc"` | `"inc"` | The member a method declares, through `short_method_name` |

A **method's `HirFunction::name` is the `Class.member` form** (the LLVM
separator), without exception: a user declaration and an Axle-bodied stdlib
method are minted with `naming::llvm_name`, and `synthesise_native_fn`
(`hir_builder/stdlib_class/native_fn.rs`) mints the stub of an FFI one with
`qualified_method_key` — the same spelling the metadata carries, while
`link_symbol` holds the mangled symbol. A free function's name is its source
spelling. A bare method name would name a *different* member than a user
function of that name while looking exactly like it, and every scan of
`program.functions` keyed on the name reads the first hit. So a reader that
means the member calls `HirFunction::member_name`, and nothing compares a bare
name against the whole table.

More factories, all for names the compiler mints itself:

- Frame and temporary names: `async_frame_name(fn)` → `"__AsyncFrame$<fn>"`,
  `async_pend_field_name(i)` → `"__pend_<i>"`, `async_await_temp_name(id)` →
  `"__aw_<id>"`, `async_throw_temp_name(id)` → `"__thw_<id>"`,
  `string_temp_name(id)` → `"__strtmp<id>"`, `return_temp_name(id)` →
  `"__ret<id>"`, `own_argument_temp(local)` → `"own$arg$<id>"`,
  `own_tail_temp(local)` → `"own$tail$<id>"`.
- Outlined and static names: `outlined_tail(parent)` → `"<parent>$tail"`
  (`axle_sema::hir_passes::branch_outline`), `static_field_of(class, field)`.
- Fallback labels for a name nothing recorded: `fallback_local_label(id)` →
  `"local#<id>"`, `fallback_param_label(id)` → `"param#<id>"`,
  `fallback_field_label(i)` → `"field#<i>"`, `synthetic_arg_name(i)` → `"arg<i>"`.

Constants: `CTOR_SUFFIX` (`"::__ctor"`), `CTOR_NAME` (`"__ctor"`),
`DTOR_SUFFIX` (`"::__dtor"`), `DTOR_NAME` (`"__dtor"`), `QUALIFIED_SEP`
(`"::"`), `LLVM_SEP` (`"."`), `INTERNAL_PREFIX` (`"__"`, re-exported from
`axle_common::abi::stdlib_naming`), `TRAIT_BOX_FIELD` (`"value"`),
`SELF_PARAM_NAME` (`"self"` — the implicit receiver param, matched
verbatim by `hir_codegen::functions` to locate `current_self`),
`FUTURE_TYPE_NAME` / `SHARED_TYPE_NAME` / `WEAK_TYPE_NAME` (`"Future"`,
`"Shared"`, `"Weak"` — the built-in generic wrappers), and `THREAD_TYPE_NAME`
(`"Thread"`, the surface spelling of the stdlib `Thread` class, beside
`handles.rs`'s `THREAD_RUN_METHOD` / `THREAD_CREATE_METHOD` /
`THREAD_JOIN_METHOD`). The launch recogniser
(`hir_builder/expr/dispatch/calls/thread_call.rs`) keys on the stdlib class
identity, not on this spelling.

**Exception and resource constants.** `STDLIB_EXCEPTION_NAMES` is the closed
list of stdlib exception names an unresolved stdlib-mode throwable may degrade
to `Unit` under `UnknownExceptionPolicy::Degrade`
(`hir_builder/types/resolve_ctx.rs`), so a typo cannot be absorbed. It decides
nothing about throwability: that is the stamped `HirTypeDef::Exception` variant
(read by `HirProgram::class_is_throwable`), carried across the crate boundary by
`HirClassExport::is_exception`.
`CLOSEABLE_TRAIT_NAME` (`"Closeable"`) and `CLOSEABLE_RELEASE_METHOD`
(`"close"`) are the reserved names the E0511 leak check
(`hir_checks/ownership/closeable_check.rs`) resolves by.

Async-frame naming (the `async fn` → coroutine-frame lowering) lives here too:
`ASYNC_STATE_FIELD` (`"__state"`), `ASYNC_STATE_FIELD_INDEX` (`0` — the frame
field index of `__state`, read by frame synthesis, the state-store rewrite and
the dispatch's `__state == k` read), `ASYNC_FRAME_PARAM_NAME` (`"__frame"`).

## Why centralise

If mangling were hand-typed at each call site (`format!("{}::__ctor", class)`), a convention refactor (e.g. changing `__ctor` to `__init`) would require modifying dozens of sites with risk of omission.

With `axle_hir::naming::ctor_of`, the change is local to one function. Today a
`grep` for the literal `::__ctor` finds `naming.rs` and, beside it, doc comments
and test fixtures that spell a constructor name; nothing runs that grep.

## Convention enforcement

Hand-typed mangling patterns (a literal `"::__ctor"`, an inline `format!("{}::…", class)`) are caught in review: `@reviewer` flags any call site that builds a mangled name itself instead of going through an `axle_hir::naming::*` factory. No gate checks for them.

The rule that a name is not an identity is a gate, though. `axle_internal_lint`'s
confinement table holds it as `Rule::FunctionNameAsIdentity`
(`passes/confine/table.rs`): a comparison of a function table entry's `name`
against a bare spelling is a finding, and the remedy it prints is
`HirFunction::member_name` or the `FunctionId`.

## See also

- [`type-mapping.md`](type-mapping.md) — how User types are declared (Pass 1)
- [`labels.md`](labels.md) — another centralised constant family
- [`../runtime-interface/ffi-resolver.md`](../runtime-interface/ffi-resolver.md) — runtime symbol resolution

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A hand-built mangled name is caught only in review, not by a gate | Review-only | A confinement row in `axle_internal_lint/src/passes/confine/table.rs` for the `::__ctor` and `$`-joined spellings outside `axle_hir::naming` |
| The `"::__ctor"` literal is checked by a manual `grep`, not by a watchdog | Manual check | A `tools/watchdogs/check_*.sh` gate with a fixture that must be rejected |
| `ctor_of` and `ctor_of_indexed` have no separate gate that a constructor key is built only through them | Covered by unit tests in `naming.rs` | A confinement row over the constructor key spelling |
