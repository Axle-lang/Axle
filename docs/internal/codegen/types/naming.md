# Naming — `qualify` / `ctor_of` / `dtor_of` / `llvm_name`

**What.** The helpers that build every mangled name codegen and sema share: HIR keys, synthetic constructor and destructor names, LLVM symbols and machine-frame names.

**Why.** A name built in two places drifts. A convention change (say `__ctor` to `__init`) must land in one function.

**How.** Call the factory; never format the string at the call site. The two separators below are deliberately different.

**This page covers** the factories and constants of `axle_hir_core::naming`, grouped by what they name. LLVM value and block labels are a separate family: [`labels.md`](labels.md).

## Where the names live

`axle_hir_core::naming` (`crates/0-base/axle_hir_core/src/naming.rs`) is wiring: it declares seven siblings under `crates/0-base/axle_hir_core/src/naming/` and re-exports every name flat, so a caller writes `naming::ctor_of` and never names a sibling.

| Sibling | Holds |
|---|---|
| `member_keys.rs` | the `Class::member` and `Class.member` keys, constructor / destructor keys, impl-arm, trait-box, trait-dispatcher and struct value-gesture names, and the predicates that recognise them |
| `temporaries.rs` | locals, fields and functions the compiler mints (machine frames, lifted temporaries, outlined tails) and the fallback display labels |
| `lang_names.rs` | surface spellings the HIR must say without a token (`Future`, `Shared`, `Weak`, `Thread`, `spawn`, `await`, `self`) and `STDLIB_EXCEPTION_NAMES` |
| `handles.rs` | method and trait names the compiler matches on stdlib handle classes (`THREAD_RUN_METHOD`, `CLOSEABLE_TRAIT_NAME`, …) and `COMPILER_STATICS` |
| `iteration.rs` | the `for … of` protocol names and the `$`-prefixed locals its lowering writes |
| `intrinsics.rs` | the reserved free functions the compiler answers itself: `GET_UNCHECKED`, `SET_UNCHECKED`, `NARROW_CHECKED` |
| `visibility.rs` | the `Visibility` enum and `Visibility::of_member_name`, which reads a `__` member name as private |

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
| `trait_call(trait, method)` | `("Widget", "measure")` | `"__trait_call$Widget$measure"` | The one function dispatching a trait method for every non-applied call site; a trait application, a generic trait used bare and the stdlib build keep the inline switch |
| `trait_call_parts(symbol)` | the name above | `Some(("Widget", "measure"))` | Reads a `trait_call` name back, so a diagnostic names the call as written |
| `trait_destroy(trait)` | `"Widget"` | `"__trait_destroy$Widget"` | The function releasing a trait-typed value |
| `value_copy_fn(type, slot)` | `("Buf", 41)` | `"__copy$Buf$41"` | Function `copy a` calls for a struct |
| `value_array_copy_fn(type, slot)` | `("Buf", 43)` | `"__copy_each$Buf$43"` | Array duplicator whose elements each need a copy |
| `value_transfer_fn(type, slot)` | `("Buf", 42)` | `"__own$Buf$42"` | Function `own a` calls for a struct |
| `is_internal(name)` | `"__ctor"` | `true` | Name starting with `__` or with the `$` of a synthetic loop local |
| `is_synthetic_function(name)` | `"Box::__ctor"` | `true` | Constructor or destructor key, by terminal suffix; completion, call hierarchy and semantic tokens hide these |

`slot` in the value-gesture names is the function's own index in the program, so two crates that each declare a struct of one name stay apart.

### A method's `HirFunction::name`

A **method's `HirFunction::name` is the `Class.member` form** (the LLVM separator), without exception:

- a user declaration and an Axle-bodied stdlib method are minted with `naming::llvm_name`;
- `synthesise_native_fn` (`crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/native_fn.rs`) mints the stub of an FFI method with `qualified_method_key`, the spelling the metadata carries, while `link_symbol` holds the mangled symbol;
- a free function's name is its source spelling.

A bare method name would name a *different* member than a user function of that name while looking exactly like it, and every scan of `program.functions` keyed on the name reads the first hit. So a reader that means the member calls `HirFunction::member_name` (through `short_method_name`), and nothing compares a bare name against the whole table.

## Minted locals, fields and labels

All in `temporaries.rs`.

| Name kind | Builder | Example |
|---|---|---|
| Coroutine frame class | `machine_frame_name(fn)` | `"__MachineFrame$<fn>"` |
| Pending-handle slot per await site | `machine_pend_field_name(i)` | `"__pend_<i>"` |
| Deadline slot of a bounded await site | `machine_deadline_field_name(i)` | `"__deadline_<i>"` |
| Machine clone of a plain function | `machine_clone_name(fn)`; `natural_function_name` reads the source name back | `"<fn>"` plus the clone suffix |
| Operand written before a wait | `machine_operand_temp_name(id)` | `"__op_<id>"` |
| Yield or arm choice of a choice that waits | `machine_choice_temp_name(id)` | `"__ch_<id>"` |
| First-turn flag of a loop that waits | `machine_loop_turned_name(id)` | `"__lp_<id>"` |
| Value leaving a frame field | `machine_departure_temp_name(id)` | `"__dep_<id>"` |
| Await normalisation temp | `machine_await_temp_name(id)` | `"__aw_<id>"` |
| Hoisted frame field of a `throw` | `machine_throw_temp_name(id)` | `"__thw_<id>"` |
| One-read copy of a `Shared` source that runs a call | `shared_read_temp_name(id)` | `"__shr<id>"` |
| Held part of a place a store writes | `store_target_name(id)` | `"__place<id>"` |
| Hoisted owned string subexpression | `string_temp_name(id)` | `"__strtmp<id>"` |
| Return value held across scope-exit releases | `return_temp_name(id)` | `"__ret<id>"` |
| Entry binding of a sole-owner `own` parameter | `owned_param_binding_name(param)` | `"__owned_<param>"` |
| Lifted owned rvalue argument | `own_argument_temp(local)` | `"own$arg$<id>"` |
| Scalar operand evaluated ahead of a later lifted argument | `own_operand_temp(local)` | `"own$operand$<id>"` |
| Owned value computed and discarded | `own_discarded_temp(local)` | `"own$discard$<id>"` |
| Run-time "handed to a releasing callee" flag | `moved_flag_temp(local)` | prefix + local id |
| Run-time "the branch gave foreign storage" flag | `foreign_branch_temp(local)` | prefix + local id |
| Destructor copy of an enum field | `field_release_temp(local)` | prefix + local id |
| Heavy branch moved out of its parent | `outlined_tail(parent)` | `"<parent>$tail"` (`axle_sema_passes::hir_passes::branch_outline`) |
| Local with no recorded source name | `fallback_local_label(id)` | `"local#<id>"` |
| Parameter with no recorded source name | `fallback_param_label(id)` | `"param#<id>"` |
| Field the type table cannot name | `fallback_field_label(i)` | `"field#<i>"` |
| Positional parameter with no source name | `synthetic_arg_name(i)` | `"arg<i>"` |

**`is_compiler_temporary(name)` tells a minted local from an authored one**: an `is_internal` name or one starting `OWN_TEMP_PREFIX` (`"own$"`).

`ADDRESS_EXPRESSION_LABEL` (`"<address-expression>"`) is the display label for a borrowed address that is not a named binding.

## Constants

| Group | Constants |
|---|---|
| Separators and suffixes | `QUALIFIED_SEP` (`"::"`), `LLVM_SEP` (`"."`), `CTOR_SUFFIX` (`"::__ctor"`), `CTOR_NAME` (`"__ctor"`), `DTOR_SUFFIX` (`"::__dtor"`), `DTOR_NAME` (`"__dtor"`), `INTERNAL_PREFIX` (`"__"`, re-exported from `axle_common::abi::stdlib_naming`), `TRAIT_BOX_FIELD` (`"value"`) |
| Receiver | `SELF_PARAM_NAME` (`"self"`, re-exporting `axle_common::abi::fn_name::SELF_RECEIVER`); codegen matches it verbatim to locate `current_self` |
| Built-in wrappers and receivers | `FUTURE_TYPE_NAME`, `SHARED_TYPE_NAME`, `WEAK_TYPE_NAME` (`"Future"`, `"Shared"`, `"Weak"`), `THREAD_TYPE_NAME` (`"Thread"`), `SPAWN_KEYWORD`, `AWAIT_KEYWORD` |
| Built-in type lists | `BUILTIN_TYPE_NAMES`, `HASHING_COLLECTION_NAMES`, `RANGE_TYPE_NAME`, `RANGE_FIELD_NAMES`, `RANGE_INCLUSIVE_FIELD` |
| Machine frame | `MACHINE_STATE_FIELD` (`"__state"`), `MACHINE_STATE_FIELD_INDEX` (`0`, read by frame synthesis, the state-store rewrite and the dispatch's `__state == k` read), `MACHINE_FRAME_PARAM_NAME` (`"__frame"`), `MACHINE_FRAME_PARAM_ID` |
| Handle-class methods (`handles.rs`) | `THREAD_RUN_METHOD`, `THREAD_CREATE_METHOD`, `THREAD_JOIN_METHOD`, `TIMEOUT_METHOD`, `IS_ALIVE_METHOD`, `FUTURE_ALL_METHOD`, `HANDLE_RELEASE_METHOD` (`"__release"`), `HANDLE_RAW_INDEX_METHOD`, `CLOSEABLE_TRAIT_NAME` (`"Closeable"`), `CLOSEABLE_RELEASE_METHOD` (`"close"`), `DEADLINE_FN` (`"__deadline"`) |
| `for … of` (`iteration.rs`) | `ITERATOR_TRAIT_NAME`, `ITERABLE_TRAIT_NAME`, `HAS_NEXT_METHOD`, `NEXT_METHOD`, `NEXT_SLOT_METHOD`, `ELEMENT_AT_METHOD`, `SYNTHETIC_LOCAL_PREFIX` (`"$"`), `FOR_ARRAY_LOCAL`, `FOR_INDEX_LOCAL`, `FOR_RANGE_END_LOCAL`, `FOR_RANGE_START_LOCAL`, `FOR_RANGE_VALUE_LOCAL`, `FOR_ITERATOR_LOCAL`, `FOR_CURSOR_LOCAL`, `FOR_SLOT_LOCAL` |

The launch recogniser (`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/thread_call.rs`) keys on the stdlib class identity, not on `THREAD_TYPE_NAME`. `COMPILER_STATICS` lists the statics the compiler lowers itself (`Thread::run`, `Thread::create`, `Future::all`) so completion offers them beside the stdlib's own.

### Why some names are matched by spelling

The handle-class method names are not ordinary names: the compiler matches each by spelling because what the operation does to ownership or to a pending exception is something no signature states. A rename on one side only goes quiet, the matcher stops firing and the site lowers as an ordinary call.

The tests in `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` pin the reserved pairs against their declarations.

### Exception and resource names

`STDLIB_EXCEPTION_NAMES` is the closed list of stdlib exception names an unresolved stdlib-mode throwable may degrade to `Unit` under `UnknownExceptionPolicy::Degrade` (`crates/2-sema/axle_sema_lowering/src/hir_builder/types/resolve_ctx.rs`), so a typo cannot be absorbed.

It decides nothing about throwability: that is the stamped `HirTypeDef::Exception` variant (read by `HirProgram::class_is_throwable`), carried across the crate boundary by `HirClassExport::is_exception`.

`CLOSEABLE_TRAIT_NAME` and `CLOSEABLE_RELEASE_METHOD` are the reserved names the E0511 leak check (`crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs`) resolves by.

## Why centralise

If mangling were hand-typed at each call site (`format!("{}::__ctor", class)`), a convention refactor (e.g. changing `__ctor` to `__init`) would require modifying dozens of sites with risk of omission. With `axle_hir_core::naming::ctor_of`, the change is local to one function.

A grep for the literal `::__ctor` finds `naming/member_keys.rs` and, beside it, unit tests, doc comments and test fixtures that spell a constructor name; nothing runs that grep.

## Convention enforcement

Hand-typed mangling patterns (a literal `"::__ctor"`, an inline `format!("{}::…", class)`) are caught in review: `@reviewer` flags any call site that builds a mangled name itself instead of going through an `axle_hir_core::naming::*` factory. No gate checks for them.

The rule that a name is not an identity is a gate, though. `axle_internal_lint`'s confinement table holds it as `Rule::FunctionNameAsIdentity` (`crates/7-dev/axle_internal_lint/src/passes/confine/table.rs`): a comparison of a function table entry's `name` against a bare spelling is a finding, and the remedy it prints is `HirFunction::member_name` or the `FunctionId`.

## See also

- [`type-mapping.md`](type-mapping.md) — how User types are declared (Pass 1)
- [`labels.md`](labels.md) — another centralised constant family
- [`../runtime-interface/ffi-resolver.md`](../runtime-interface/ffi-resolver.md) — runtime symbol resolution

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A hand-built mangled name is caught only in review, not by a gate | Review-only | A confinement row in `crates/7-dev/axle_internal_lint/src/passes/confine/table.rs` for the `::__ctor` and `$`-joined spellings outside `axle_hir_core::naming` |
| The `"::__ctor"` literal is checked by a manual `grep`, not by a watchdog | Manual check | A `tools/watchdogs/check_*.sh` gate with a fixture that must be rejected |
| `ctor_of` and `ctor_of_indexed` have no separate gate that a constructor key is built only through them | Covered by unit tests in `naming.rs` | A confinement row over the constructor key spelling |
