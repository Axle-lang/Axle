# Naming — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`

**What.** The helpers that build every mangled name codegen and sema share: HIR keys, synthetic constructor and destructor names, LLVM symbols and async-frame names.

**Why.** A name built in two places drifts. A convention change (say `__ctor` to `__init`) must land in one function.

**How.** Call the factory; never format the string at the call site. The two separators below are deliberately different.

**This page covers** the factories and constants of `axle_hir::naming`, grouped by what they name. LLVM value and block labels are a separate family: [`labels.md`](labels.md).

## Where the names live

`axle_hir::naming` (`crates/0-base/axle_hir/src/naming.rs`) is wiring: it declares five siblings under `crates/0-base/axle_hir/src/naming/` and re-exports every name flat, so a caller writes `naming::ctor_of` and never names a sibling.

| Sibling | Holds |
|---|---|
| `member_keys.rs` | the `Class::member` and `Class.member` keys, constructor / destructor keys, impl-arm, trait-box, trait-dispatcher and struct value-gesture names, and the predicates that recognise them |
| `temporaries.rs` | locals, fields and functions the compiler mints (async frames, lifted temporaries, outlined tails) and the fallback display labels |
| `lang_names.rs` | surface spellings the HIR must say without a token (`Future`, `Shared`, `Weak`, `Thread`, `Async`, `spawn`, `await`, `self`) and `STDLIB_EXCEPTION_NAMES` |
| `handles.rs` | method and trait names the compiler matches on stdlib handle classes (`THREAD_RUN_METHOD`, `CLOSEABLE_TRAIT_NAME`, …) and `COMPILER_STATICS` |
| `iteration.rs` | the `for … of` protocol names and the `$`-prefixed locals its lowering writes |

## Two separators

```text
  HIR key  (resolution)      Counter::inc      QUALIFIED_SEP  "::"
  LLVM / export key          Counter.inc       LLVM_SEP       "."
```

A class method's HIR lookup key is `"Counter::inc"`; its LLVM symbol is `"Counter.inc"`. A `$` in any produced key cannot appear in a source identifier, so no key collides with user code.

## Member keys and synthesised functions

All in `member_keys.rs`.

| Helper | Input | Output | Use |
|---|---|---|---|
| `qualify(class, member)` | `("Counter", "inc")` | `"Counter::inc"` | HIR key for a class member |
| `crate_qualify(krate, item)` | `("std", "print")` | `"std::print"` | Crate-qualified HIR resolution key (cross-crate registration) |
| `static_field_of(class, field)` | `("Config", "MAX")` | `"Config::MAX"` | Global key of a `static` class field |
| `short_method_name(full)` | `"Counter::inc"` / `"Counter.inc"` | `"inc"` | Strips the class qualifier (either separator); the stdlib build and the generic-method slot remap both key on it |
| `ctor_of(class)` | `"Box"` | `"Box::__ctor"` | Constructor key (the first constructor of a class) |
| `ctor_of_indexed(class, idx)` | `("Box", 1)` | `"Box$1::__ctor"` | Key of the `idx`-th constructor in declaration order; index 0 is `ctor_of` |
| `dtor_of(class)` | `"Box"` | `"Box::__dtor"` | Destructor key |
| `llvm_name(class, member)` | `("Counter", "inc")` | `"Counter.inc"` | LLVM symbol for a class method, and the name sema gives a method's `HirFunction` |
| `qualified_method_key(class, method)` | `("Counter", "inc")` | `"Counter.inc"` | The `Class.method` stdlib **export key**; same `.` separator, distinct from `qualify`'s `::` |
| `is_qualified_method_key(name)` | `"Counter.inc"` | `true` | Detects the export-key form |
| `impl_method_fn(trait, method, block_idx)` | `("Show", "hash", 0)` | `"Show$impl$hash$0"` | HIR key for an impl-block method; read by `type_def::TraitImplLowering` and `bound_dispatch::Retargeter` |
| `trait_box_class(trait, prim)` | `("Doubler", "i32")` | `"__box$Doubler$i32"` | Class boxing a primitive or value type for a trait slot (field `TRAIT_BOX_FIELD` = `"value"`) |
| `trait_box_shim(box, method)` | `("__box$Doubler$i32", "double")` | `"__box$Doubler$i32$unbox$double"` | Unbox shim for one contract method |
| `trait_call(trait, method)` | `("Widget", "measure")` | `"__axle_trait_call$Widget$measure"` | The one function dispatching a trait method for every call site |
| `trait_call_parts(symbol)` | the name above | `Some(("Widget", "measure"))` | Reads a `trait_call` name back, so a diagnostic names the call as written |
| `trait_destroy(trait)` | `"Widget"` | `"__axle_trait_destroy$Widget"` | The function releasing a `dyn <trait>` value |
| `value_copy_fn(type, slot)` | `("Buf", 41)` | `"__copy$Buf$41"` | Function `copy a` calls for a struct |
| `value_array_copy_fn(type, slot)` | `("Buf", 43)` | `"__copy_each$Buf$43"` | Array duplicator whose elements each need a copy |
| `value_transfer_fn(type, slot)` | `("Buf", 42)` | `"__own$Buf$42"` | Function `own a` calls for a struct |
| `is_internal(name)` | `"__ctor"` | `true` | Name starting with `__` or with the `$` of a synthetic loop local |
| `is_synthetic_function(name)` | `"Box::__ctor"` | `true` | Constructor or destructor key, by terminal suffix; completion, call hierarchy and semantic tokens hide these |

`slot` in the value-gesture names is the function's own index in the program, so two crates that each declare a struct of one name stay apart.

### A method's `HirFunction::name`

A **method's `HirFunction::name` is the `Class.member` form** (the LLVM separator), without exception:

- a user declaration and an Axle-bodied stdlib method are minted with `naming::llvm_name`;
- `synthesise_native_fn` (`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/native_fn.rs`) mints the stub of an FFI method with `qualified_method_key`, the spelling the metadata carries, while `link_symbol` holds the mangled symbol;
- a free function's name is its source spelling.

A bare method name would name a *different* member than a user function of that name while looking exactly like it, and every scan of `program.functions` keyed on the name reads the first hit. So a reader that means the member calls `HirFunction::member_name` (through `short_method_name`), and nothing compares a bare name against the whole table.

## Minted locals, fields and labels

All in `temporaries.rs`.

| Name kind | Builder | Example |
|---|---|---|
| Coroutine frame class | `async_frame_name(fn)` | `"__AsyncFrame$<fn>"` |
| Pending-handle slot per await site | `async_pend_field_name(i)` | `"__pend_<i>"` |
| Await normalisation temp | `async_await_temp_name(id)` | `"__aw_<id>"` |
| Hoisted frame field of a `throw` | `async_throw_temp_name(id)` | `"__thw_<id>"` |
| Hoisted owned string subexpression | `string_temp_name(id)` | `"__strtmp<id>"` |
| Return value held across scope-exit releases | `return_temp_name(id)` | `"__ret<id>"` |
| Entry binding of a sole-owner `own` parameter | `owned_param_binding_name(param)` | `"__owned_<param>"` |
| Lifted owned rvalue argument | `own_argument_temp(local)` | `"own$arg$<id>"` |
| Scalar operand evaluated ahead of a later lifted argument | `own_operand_temp(local)` | `"own$operand$<id>"` |
| Block value once a tail call needed statements | `own_tail_temp(local)` | `"own$tail$<id>"` |
| Heavy branch moved out of its parent | `outlined_tail(parent)` | `"<parent>$tail"` (`axle_sema::hir_passes::branch_outline`) |
| Local with no recorded source name | `fallback_local_label(id)` | `"local#<id>"` |
| Parameter with no recorded source name | `fallback_param_label(id)` | `"param#<id>"` |
| Field the type table cannot name | `fallback_field_label(i)` | `"field#<i>"` |
| Positional parameter with no source name | `synthetic_arg_name(i)` | `"arg<i>"` |

`ADDRESS_EXPRESSION_LABEL` (`"<address-expression>"`) is the display label for a borrowed address that is not a named binding.

## Constants

| Group | Constants |
|---|---|
| Separators and suffixes | `QUALIFIED_SEP` (`"::"`), `LLVM_SEP` (`"."`), `CTOR_SUFFIX` (`"::__ctor"`), `CTOR_NAME` (`"__ctor"`), `DTOR_SUFFIX` (`"::__dtor"`), `DTOR_NAME` (`"__dtor"`), `INTERNAL_PREFIX` (`"__"`, re-exported from `axle_common::abi::stdlib_naming`), `TRAIT_BOX_FIELD` (`"value"`) |
| Receiver | `SELF_PARAM_NAME` (`"self"`, re-exporting `axle_common::abi::fn_name::SELF_RECEIVER`); codegen matches it verbatim to locate `current_self` |
| Built-in wrappers and receivers | `FUTURE_TYPE_NAME`, `SHARED_TYPE_NAME`, `WEAK_TYPE_NAME` (`"Future"`, `"Shared"`, `"Weak"`), `THREAD_TYPE_NAME` (`"Thread"`), `ASYNC_RECEIVER_NAME` (`"Async"`), `SPAWN_KEYWORD`, `AWAIT_KEYWORD` |
| Async frame | `ASYNC_STATE_FIELD` (`"__state"`), `ASYNC_STATE_FIELD_INDEX` (`0`, read by frame synthesis, the state-store rewrite and the dispatch's `__state == k` read), `ASYNC_FRAME_PARAM_NAME` (`"__frame"`) |
| Handle-class methods (`handles.rs`) | `THREAD_RUN_METHOD`, `THREAD_CREATE_METHOD`, `THREAD_JOIN_METHOD`, `TIMEOUT_METHOD`, `IS_ALIVE_METHOD`, `ASYNC_ALL_METHOD`, `HANDLE_RELEASE_METHOD` (`"__release"`), `HANDLE_RAW_INDEX_METHOD`, `CLOSEABLE_TRAIT_NAME` (`"Closeable"`), `CLOSEABLE_RELEASE_METHOD` (`"close"`) |
| `for … of` (`iteration.rs`) | `ITERATOR_TRAIT_NAME`, `ITERABLE_TRAIT_NAME`, `HAS_NEXT_METHOD`, `NEXT_METHOD`, `NEXT_SLOT_METHOD`, `ELEMENT_AT_METHOD`, `SYNTHETIC_LOCAL_PREFIX` (`"$"`), `FOR_ARRAY_LOCAL`, `FOR_INDEX_LOCAL`, `FOR_RANGE_END_LOCAL`, `FOR_RANGE_START_LOCAL`, `FOR_ITERATOR_LOCAL`, `FOR_CURSOR_LOCAL`, `FOR_SLOT_LOCAL` |

The launch recogniser (`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/thread_call.rs`) keys on the stdlib class identity, not on `THREAD_TYPE_NAME`. `COMPILER_STATICS` lists the statics the compiler lowers itself (`Thread::run`, `Thread::create`, `Async::all`) so completion offers them beside the stdlib's own.

### Why some names are matched by spelling

The handle-class method names are not ordinary names: the compiler matches each by spelling because what the operation does to ownership or to a pending exception is something no signature states. A rename on one side only goes quiet, the matcher stops firing and the site lowers as an ordinary call. The tests in `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` pin the reserved pairs against their declarations.

### Exception and resource names

`STDLIB_EXCEPTION_NAMES` is the closed list of stdlib exception names an unresolved stdlib-mode throwable may degrade to `Unit` under `UnknownExceptionPolicy::Degrade` (`crates/2-sema/axle_sema/src/hir_builder/types/resolve_ctx.rs`), so a typo cannot be absorbed. It decides nothing about throwability: that is the stamped `HirTypeDef::Exception` variant (read by `HirProgram::class_is_throwable`), carried across the crate boundary by `HirClassExport::is_exception`.

`CLOSEABLE_TRAIT_NAME` and `CLOSEABLE_RELEASE_METHOD` are the reserved names the E0511 leak check (`crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs`) resolves by.

## Why centralise

If mangling were hand-typed at each call site (`format!("{}::__ctor", class)`), a convention refactor (e.g. changing `__ctor` to `__init`) would require modifying dozens of sites with risk of omission. With `axle_hir::naming::ctor_of`, the change is local to one function.

A grep for the literal `::__ctor` finds `naming/member_keys.rs` and, beside it, unit tests, doc comments and test fixtures that spell a constructor name; nothing runs that grep.

## Convention enforcement

Hand-typed mangling patterns (a literal `"::__ctor"`, an inline `format!("{}::…", class)`) are caught in review: `@reviewer` flags any call site that builds a mangled name itself instead of going through an `axle_hir::naming::*` factory. No gate checks for them.

The rule that a name is not an identity is a gate, though. `axle_internal_lint`'s confinement table holds it as `Rule::FunctionNameAsIdentity` (`crates/7-dev/axle_internal_lint/src/passes/confine/table.rs`): a comparison of a function table entry's `name` against a bare spelling is a finding, and the remedy it prints is `HirFunction::member_name` or the `FunctionId`.

## See also

- [`type-mapping.md`](type-mapping.md) — how User types are declared (Pass 1)
- [`labels.md`](labels.md) — another centralised constant family
- [`../runtime-interface/ffi-resolver.md`](../runtime-interface/ffi-resolver.md) — runtime symbol resolution

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A hand-built mangled name is caught only in review, not by a gate | Review-only | A confinement row in `crates/7-dev/axle_internal_lint/src/passes/confine/table.rs` for the `::__ctor` and `$`-joined spellings outside `axle_hir::naming` |
| The `"::__ctor"` literal is checked by a manual `grep`, not by a watchdog | Manual check | A `tools/watchdogs/check_*.sh` gate with a fixture that must be rejected |
| `ctor_of` and `ctor_of_indexed` have no separate gate that a constructor key is built only through them | Covered by unit tests in `naming.rs` | A confinement row over the constructor key spelling |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `trait_call(trait, method)` is "the one function dispatching a trait method for every call site" | Only non-applied sites reach it; a trait application (`Source<i32>`), a generic trait used bare and the stdlib build keep the inline switch | contradiction | `.claude/docs/codegen/pipeline/dispatch/routing.md` (`shared_trait_call` section, other page); `crates/2-sema/axle_sema/src/hir_passes/dispatch/shared_trait_call.rs` (`is_dispatchable`) |
