# Call lowering

**What.** How a call passes its arguments and receives its result: the LLVM shape of each parameter and return, and what the call site reads from sema's stamps.

**Why.** A declaration and every call to it must agree on each shape. One function decides it, so they cannot drift apart.

**How to read it.** First the targets, then the parameter shapes, then what happens at and around the site.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Route a call target | `expr/calls.rs` | `lower_call` |
| Lower the argument list | `expr/args.rs` | `lower_args`, `lower_args_to`, `lower_args_prepended` |
| Shape of one parameter | `types/table.rs` | `param_abi_type` |
| Signature of a callable | `types/callable.rs` | `callable_fn_type` |
| Calling convention | `optimization/attrs/call_conv.rs` | `is_fastcc_eligible` |
| Trait method | `expr/trait_dispatch.rs` | `lower` |
| Poll for a throw after the call | `exceptions/post_call_check.rs` | `emit_post_call_unwind_check`, `emit_polled_unwind_check` |

## Which lowerer each `HirCallTarget` takes

| Target | Route |
|---|---|
| `Function(id)` | float intrinsic, else vector math routine, else atomic, else a direct call |
| `Method { class, method }` | atomic, else a direct call |
| `TraitMethod { trait_id, method_index }` | `trait_dispatch::lower` ([routing](../pipeline/dispatch/routing.md)) |
| `Constructor(ty)` | `heap_alloc` (`alloc/heap.rs`) |
| `Indirect(callee)` | `lower_indirect_call` |
| `Builtin(id)` | `builtins::lower_builtin_call` |
| `VectorBuiltin { shape, op }` | `vector_builtins::lower` ([SIMD](../../simd/builtins.md)) |
| `Import` | refused with `Unsupported` |

The stamps behind the three substitutions:

- callee `intrinsic`: a libm binding emits `@llvm.<op>.f64`, read off the callee and never off its symbol name;
- the call's `effect`: sema offered a vector math routine (`ops::offered_vector_math`);
- callee `atomic_lowering`: a stdlib atomic-cell method emits the hardware atomic on the cell its handle names.

`Foo(args)` as a `Constructor` call always heap-allocates. A construction escape analysis promoted is not a call: it is a `HirExprKind::StackAlloc`.

## How a parameter crosses: `param_abi_type`

`param_abi_type` takes the type **and** the stamped passing (`AbiParam`), because the slot is not a function of the type alone.

| Parameter | Crosses as | Why |
|---|---|---|
| scalar, `bool`, `char` | by value | the value is the representation |
| struct | by value, aggregate | no identity to preserve |
| struct, tuple or `T[N]` under `mut` (`ByAddress`) | pointer to the caller's storage | every write reaches the caller |
| struct read only (`ByReadOnlyAddress`) | pointer to a copy, or the incoming pointer | sema proved the body only reads it |
| class, exception, trait | pointer to the object | reference types |
| stdlib handle class | by value | a handle is a value |
| `T[N]` static array | pointer to the backing storage | by value expands element by element |

- `ByAddress` / `ByReadOnlyAddress` are read from `HirParameter.passing`; a `mut` argument arrives as the `&place` sema lent.
- The class / record split is not re-derived: `types/table.rs` seeds its set from `HirTypeDef::param_abi_is_pointer`, and `is_pointer_abi_param` excludes the stdlib handle set.
- A `T[N]` by value would force a full `[N x T]` load and store that instruction selection expands, so a large array never finishes compiling. As a pointer it matches the `T[]` shape.

### The read-only copy

```text
 args::lower_read_only
      │
      ├─ stamped CallersIncomingCopy(p), argument reads p,
      │  and p is read-only-address here ──► pass the incoming pointer
      │
      └─ anything else ──► evaluate, store into an entry-block slot, pass its address
```

- The copy means a write to the original during the call is never seen.
- The callee's pointer carries `readonly` and `noalias` from `HirParameter.abi_attrs`; the caller's slot carries nothing.
- `ReadOnlyArgSource::CallersIncomingCopy` is stamped by `hir_analyses::read_only_forwarding`. The stamp is positional; codegen checks it against the argument in hand (`read::place::param_read`) and falls back to a fresh copy.
- A function value's signature carries no passing, so a function with a by-address parameter cannot be named as a value (E0792). A named function used as a value keeps the by-value convention.

In the callee, `functions/bind_params.rs` (`bind_parameters`) binds every parameter that crosses as an address (`AbiParam::crosses_as_address`) to `ParamSlot::Alloca` over the incoming pointer, without a spill. A `Direct` slot class on a stamped address is an internal error.

### A static array on the other side

The incoming pointer is the parameter's storage, so its slot is read like a local array's: as a value it loads the aggregate (`leaves::locals::load_param`), as for `return`, `let`, a field store, a generic parameter or a launch argument.

An index receiver and an array argument keep the address. A function *returns* a static array as the aggregate. A `spawn` argument block holds the aggregate, so the thunk spills it and passes that slot's address (`thunk::target_abi_args`).

## How the result comes back

There is **no `sret`**.

| Return type | LLVM return |
|---|---|
| `Unit` | `void` |
| class | a pointer |
| struct, static array | the aggregate |
| a callee that can throw, `FailShape::Tagged` | `{ i64 tag, T }`, or a bare `i64` for `Unit` |

A **tagged** callee also takes a trailing `ptr`, the failure record its caller owns. `tag == 0` means `T` is the result; the record holds the exception otherwise.

```llvm
%pair = call { i64, i32 } @f(i32 %x, ptr %failure)
%tag  = extractvalue { i64, i32 } %pair, 0
%val  = extractvalue { i64, i32 } %pair, 1
%raised = icmp ne i64 %tag, 0
```

`callable_fn_type` also takes the `CallShape`: a named function is `Thin`, a function value's code pointer is `Fat`.

## The argument list adapts one shape

`lower_arg` rewrites only a static array, into a pointer to its storage. Every other value is lowered as it comes: an enum argument already has its layout, and a `T | null` widening is a `NullableWrap` cast sema added.

For each argument it then announces the stamped range (below). `lower_args_to` additionally reads the callee's parameters to pick the passing.

**The receiver is argument 0 of the HIR list.** Two sites thread it separately, through `lower_args_prepended`:

| Site | Slot 0 |
|---|---|
| a constructor invocation (`alloc/heap.rs`) | the new pointer |
| the `super(...)` chain (`expr/super_call.rs`) | the current instance |

## What the call site reads off the stamps

| Stamp | Effect at the site |
|---|---|
| `CallEffect::preserves_caller_locals` | when false, drop cached loads after the call |
| `CallEffect::caller_buffers()` | on that drop, `Stay` keeps buffer pointers, `MayMove` drops all |
| `CallEffect::arg_range(i)` | `llvm.assume` bound on argument `i` |
| `CallEffect::tail_position` | `Tail` marks the site `tail`, never `musttail` |
| `CallEffect::never_returns()` | `unreachable` right after the call |
| `CallEffect::unwind_cleanups()` | what the post-call check runs |
| callee `may_throw` | false skips the post-call check |

- The cache is cleared after the arguments are lowered, so a load made while lowering them does not survive the callee.
- A tail call ends this frame, and the failure record and the poll name it, so sema stamps no call that may raise ([`tail-call-inline.md`](../../sema/analyses/tail-call-inline.md)).
- After `never_returns`, a value `match` arm or `catch` tail stores nothing and branches nowhere.

### When a range is not announced

`ProvenRange::to_announce` (`axle_hir_core`, `verdict/arithmetic/range.rs`) decides, not the call site. It returns `None` for an inert bound and withholds a negative floor: as unsigned, `lo < 0` would make the `assume` false and delete reachable code. The site also requires an integer value.

## Indirect calls

There is no `FunctionId`, so the signature comes from the `FunctionSig` stamped on `HirType::Function`. **The shape comes from `sig.abi`, never from the value.**

| Shape | Callee | Check after the call |
|---|---|---|
| thin (`sig.abi.is_thin()`) | the value is a C code address | none: no frame, no thread-local |
| fat | `{code, env}` split by `split_fat_pointer` | always polls the runtime slot |

A fat callee may hold a closure that throws, so `exceptions::emit_polled_unwind_check` is emitted, the conservative answer `hir_analyses::may_throw` gives for `Indirect`. The kernel's `Callee` value carries the shape, so a call and its `fn_ty` cannot disagree.

## Calling convention

A function sema stamped `CallConvention::Fast` carries `fastcc` on its declaration **and** every direct call site. Both go through `is_fastcc_eligible`, which also requires internal linkage: the internal-linkage default, or a body replicated across codegen units.

One side without the other is undefined behaviour. An ineligible callee stays `ccc`.

## Around a direct call

```text
 lower_args_to ─► (tagged: push failure record)
      │
      ▼
 sync_arena_cursor ─► call @callee ─► refill_chunk_slots
                                         │
                        callee may throw? ── no ──► done
                                         │ yes
                  tagged? ── yes ──► tag != 0   (FailureSource::Record)
                     │
                     no ──► poll the runtime slot (FailureSource::RuntimeSlot)
                                         │
                                         ▼
                              unwind check: run cleanups
```

- **Arena.** The callee marks the cursor at its entry, so the pending slot is flushed first. It may allocate or rewind, so the cached base and capacity are refilled. Both do nothing outside an arena scope.
- **Exceptions.** See [`exceptions.md`](exceptions.md).

The runtime-call door (`runtime/call_builder.rs`) uses the same bracket, except for a row that writes nothing such as the exception poll.

Guard: `crates/6-tools/axle_cli/tests/integration/never_returning_call_ir.rs`, `crates/3-codegen/axle_codegen_lowering/src/expr/args_tests.rs`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A closure called in tail position keeps its frame | no fact says which closures cannot raise | an effect set on the function type |
| `musttail` is never emitted | the site gets `tail` only (`allow_tail_call`) | an ABI-match check before the marker |
| `HirCallTarget::Import` | refused with `Unsupported` | link-time symbol resolution |

## See also

- [`../types/type-mapping.md`](../types/type-mapping.md) — the type of a value at rest
- [`../optimization/attrs-param.md`](../optimization/attrs-param.md) — attributes on parameters
- [`../../sema/analyses/lowering-stamps/abi.md`](../../sema/analyses/lowering-stamps/abi.md)
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md`](../../sema/analyses/lowering-stamps/loops-and-calls.md)
- [`memory.md`](memory.md) — allocation, addressing and lifecycle
