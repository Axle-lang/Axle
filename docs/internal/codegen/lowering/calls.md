# Call lowering

**What.** How a call passes its arguments and receives its result: the LLVM shape of each parameter and return, and what the call site reads from sema's stamps.

**Why.** A declaration and every call to it must agree on the shape of each argument. Deciding that once, in one function, keeps them from drifting apart.

**How.** `param_abi_type` decides each parameter's shape. The call site lowers the arguments through `args::lower_args` and reads the call's effects from the stamps.

Files:

- `expr/calls.rs` owns the **site**: one lowerer per `HirCallTarget` variant, behind a dispatcher that emits nothing itself.
- `expr/args.rs` owns the **argument list**, the single place the per-argument convention is decided.
- `types/table.rs` (`param_abi_type`) and `types/callable.rs` (`callable_fn_type`) decide the shapes.
- `optimization/attrs/call_conv.rs` decides the calling convention.

Together they answer how a value crosses a call boundary: which LLVM shape each parameter and each return takes, and what the call site reads off the stamps rather than re-deriving.

## One decision point: `param_abi_type`

Every parameter shape is decided in one function, and the call site, the
declaration and the indirect signature all read it. That is what makes a
declaration and its call sites agree by construction rather than by review.

| HIR parameter type | LLVM parameter | why |
|---|---|---|
| scalar, `bool`, `char`, handle | by value | the value *is* the representation |
| struct (`User(id)`, not a class) | by value, aggregate | no identity, no aliasing to preserve |
| struct under `mut`, stamped `HirParameter.passing == ByAddress` | pointer to the caller's storage | the parameter is the caller's own value: the body's slot is that pointer, not a spill of it, so every write reaches the caller |
| struct read only, stamped `HirParameter.passing == ByReadOnlyAddress` | pointer to a copy the caller made for this call, or to the caller's own incoming copy passed on | sema proved the body only reads the struct; the call site reads the callee's stamp and passes the address of a copy, or the incoming pointer when the call is stamped to forward it (see below) |
| class or trait (`User(id)`) | pointer to the object's storage | a class instance is reference-typed: it lives in an alloca and travels by the address of that storage, which is also what makes a receiver and an argument the same shape |
| stdlib handle class | by value | a handle is a value, not a reference to one — `is_pointer_abi_param` excludes the stdlib handle set, even though the definition answers `param_abi_is_pointer` true |
| `T[N]` static array | opaque pointer to the backing storage | by value forces a full `[N x T]` SSA load and a matching store in the callee, expanded element-by-element by ISel; for a large `N` compilation never completes |

Details of the longer rows:

- struct under `mut`: the argument arrives as the `&place` sema lent it, which this function never sees: it reads the stamp, not the HIR type.
- `T[N]` static array: the pointer matches the `T[]` shape, so a static array and a slice cross the boundary identically.

`param_abi_type` takes the type **and** the stamped passing (`AbiParam`), because the
slot is not a function of the type alone.

A read-only struct crosses behind a pointer to a copy:

- The call site (`args::lower_args_to`) evaluates the argument as a value and
  stores it into an entry-block slot whose address it passes, so a write to the
  original through another path during the call is never seen. This is the
  answer for every argument that is not a forwarded parameter.
- The callee's pointer parameter carries `readonly` and `noalias`, from
  `HirParameter.abi_attrs`; the caller's slot carries no attribute.
- An argument that is the caller's own read-only parameter, read whole, is
  stamped `ReadOnlyArgSource::CallersIncomingCopy` on the call
  (`hir_analyses::read_only_forwarding`): the call site passes the storage that
  parameter was handed and fills no second slot.
- The stamp is positional and codegen only reads it. Sema keeps it true: no
  rewrite after the analysis replaces a forwarded argument, and the freshness
  sweep fails on a stamp whose argument is not that parameter. Codegen holds the
  stamp against the argument in hand (`HirExpr::checked_read_only_source`): a
  stamp whose argument does not read the named parameter, or whose parameter the
  function does not take behind a read-only address, is a fresh copy.

A function value's signature carries no passing. That is why a function with a
by-address parameter cannot be named as one (E0792). A function named as a value
keeps the by-value convention instead of a read-only address, sema having refused
it that stamp.

`functions/bind_params.rs` (`bind_parameters`) binds a by-address or
read-only-address parameter to `ParamSlot::Alloca` over the incoming pointer,
without a spill. It returns an internal error for a `Direct` slot class on it.

The pointer is the *parameter's* shape, not the expression's. A `Param` of type
`T[N]` read as a value loads the aggregate through the slot's pointer
(`leaves::locals::load_param`), exactly as a local of the same type reads. A
`return`, a `let`, a field store, a generic parameter and a launch argument are
all such reads.

An index receiver and an array argument resolve the slot themselves and keep the
address.

A function *returns* a static array as the aggregate, there being no `sret`.

A `spawn` argument block holds the aggregate and is released before the target
runs. The thunk therefore spills it to a slot of its own frame and passes that
slot's address (`thunk::target_abi_args`).

The class-or-trait / record split is not re-derived here: `types/table.rs` seeds its
id set from `HirTypeDef::param_abi_is_pointer`, answered once in `axle_hir`, and
reads the set. A class, an exception and a trait are references (a pointer
crosses); a struct and an enum are records (the bytes cross).

`callable_fn_type` applies it per parameter and then answers the return:

- `Unit` becomes `void`;
- anything else becomes `self.map(ty)`.

A named function takes `CallShape::Thin`. A function value's code pointer takes `CallShape::Fat`.

There is **no `sret`**. A class returns as a pointer, and a struct returns as an aggregate.

`types/callable.rs` is the same decision read from the other side: it builds the
LLVM signature of a *callable value* out of the `FunctionSig` sema stamped on
`HirType::Function`.

## The argument list adapts one shape, not five

`args::lower_args` lowers each argument and appends it.

`lower_arg` adapts exactly one shape — a static array becomes a pointer to its backing storage — and every other argument is lowered as it comes, because the representation the callee expects is the one the expression already produces.

An enum-typed argument already carries the enum's layout (`aggregates::scoped_path`), and a `T | null` widening argument arrives in the target shape because sema wrapped it in a `NullableWrap` cast.

**The receiver is argument 0, carried in the call's own argument list.** A
method call puts `self` in slot 0 of the HIR list, so the method path and the
free-function path lower the same list the same way.

Two sites thread a receiver separately and use `lower_args_prepended` instead:

| Site | Slot 0 holds |
|---|---|
| a constructor invocation (`alloc/heap.rs`) | the freshly allocated pointer |
| the `super(...)` chain (`expr/super_call.rs`) | the current instance |

## What the call site reads — never re-derives

| Stamp | Read for |
|---|---|
| `CallEffect::preserves_caller_locals` | when false, the local load cache is cleared after the call, once its arguments are lowered (a load recorded while lowering them must not survive the callee) |
| `CallEffect::caller_buffers()` | on that clear, `Stay` keeps the cached buffer pointers and drops only the values (`invalidate_loads_through_buffer`); `MayMove` drops every cache |
| `CallEffect::arg_range(i)` | the interval proved for argument `i`, announced as an `llvm.assume` bound |
| `CallEffect::tail_position` | `TailPosition::Tail` marks the site `tail`, direct or through a function value. Sema has already ruled out [a call that needs the frame afterwards](../../sema/analyses/tail-call-inline.md) |
| `CallEffect::never_returns()` | the block is capped with `unreachable` right after the call (`exit`, `panicMsg`) |
| `CallEffect::unwind_cleanups()` | what the post-call unwind check runs |
| callee `may_throw` | when sema proved the callee cannot throw, the post-call poll is skipped |
| callee `atomic_lowering` | a stdlib atomic-cell method emits the hardware atomic on the cell its handle names instead of a call into the shim — read in both the `Function` and the `Method` arm |
| callee `intrinsic` | a libm binding stamped `intrinsic` emits `@llvm.<op>.f64` instead of a call into libm — read off the callee, never off its symbol name |

Details of the longer rows:

- `CallEffect::tail_position`: a tail call ends this frame, and both the record pointer and the post-call exception poll name it, so sema stamps no call that may raise.
- `CallEffect::never_returns()`: so a value `match` arm or `catch` tail that ends this way stores nothing into the result slot and branches nowhere; an assignment whose value ended the block skips its store.

The withhold decision is made by `ProvenRange::to_announce` on the call node,
in `axle_hir_core` (`verdict/arithmetic/range.rs`), not by the call site.

`to_announce` returns `None` for a bound sema stamped inert. It also withholds a
negative floor: a `lo < 0` casts to a huge unsigned constant. That would make the
`assume` false and silently delete every reachable path below it.

`announce_arg_range` adds only two checks of its own:

1. the value must be an integer;
2. the bounds must fit the argument's signedness.

A mismatch surfaces as an internal error from `FnBuilder::assume_int_in_range`,
rather than dropping the bound.

## Indirect calls

There is no `FunctionId` to resolve, so the signature comes from the stamped
`FunctionSig`. **The callable shape comes from the ABI sema stamped on the
type, never from the value.**

- `sig.abi.is_thin()` decides the branch.
- The thin branch takes the value itself as the code pointer.
- The fat branch splits `{code, env}` with `split_fat_pointer`.

The resolved value is a kernel `Callee`, with a variant per shape. The fat one
carries its environment. The call signature is derived from the same variant
(`Callee::shape()`), so a call and the `fn_ty` it is made against cannot disagree
about the environment.

Reading the shape off the value would be a runtime decision about a compile-time fact.

The post-call poll depends on the shape, not on a proof:

- a **thin** callee is a bare C code address with no frame and no
  thread-local, so no check is emitted;
- a **fat** callee may hold a closure that throws, so the runtime-slot poll
  (`exceptions::emit_polled_unwind_check`) is always emitted. This is the
  conservative arm that mirrors `hir_analyses::may_throw`'s `Indirect` arm,
  which cannot prove a callee it cannot name.

## Calling convention

A callee sema stamped `CallConvention::Fast` (`hir_analyses::abi::call_convention`: a free function no native symbol, `extern "C"` export, entry point or taken address exposes) carries `fastcc`, on an internal body, on its declaration **and** on every direct call site, both gated by the same `is_fastcc_eligible` predicate (`optimization/attrs/call_conv.rs`).

One side without the other is undefined behaviour, which is why the predicate is the only door and neither side has its own rule. An ineligible or unresolved callee stays `ccc`.

## Around the call

The direct path (`lower_llvm_call`) brackets the call and then decides the
unwind check:

```
lower_args ──► sync_arena_cursor ──► call @callee ──► refill_chunk_slots
                                                          │
                                        callee_may_throw? ── no ──► done
                                                          │
                                                         yes
                                                          │
                              tagged callee? ── yes ──► tag != 0 test
                                    │                   (FailureSource::Record)
                                    no
                                    │
                        poll runtime slot ──► post-call check
                        (FailureSource::RuntimeSlot)
```

- **arena**: `arena_inline::sync_arena_cursor` before the call and
  `refill_chunk_slots` after. The callee marks the cursor at its own entry, so
  this frame's pending slot must be flushed first or the callee allocates over
  live objects; and it may have allocated or rewound, so the cached base/cap
  pair is stale on return. Both are no-ops outside an arena scope.
- **exceptions**: `exceptions::emit_post_call_unwind_check` runs the cleanups
  the stamp names — see [`exceptions.md`](exceptions.md).

The runtime-call door (`runtime/call_builder.rs`) uses the same bracket except
for a row that writes nothing, such as the exception poll.

## `Foo(args)` as an expression

`HirCallTarget::Constructor` always heap-allocates. The variant is reachable
only because escape analysis found no stack candidate: a construction it
promoted is not a call at all, it is a `HirExprKind::StackAlloc`.

## See also

- [`../types/type-mapping.md`](../types/type-mapping.md) — the LLVM type of a
  value at rest, which `param_abi_type` departs from at the boundary
- [`../optimization/attrs-param.md`](../optimization/attrs-param.md) — the
  attributes layered on those parameters
- [`../../sema/analyses/lowering-stamps/abi.md`](../../sema/analyses/lowering-stamps/abi.md)
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md`](../../sema/analyses/lowering-stamps/loops-and-calls.md)
- [`memory.md`](memory.md) — allocation, addressing and lifecycle

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| a closure called in tail position keeps its frame | a fat value may hold a closure that raises, and no fact says which do not, so the check after the call reads the frame | an effect set on the function type |
| `musttail` is never emitted | a site gets the `tail` permission only; `musttail` waits for a pass that can verify the ABI match (`expr/calls.rs`, the comment on `allow_tail_call`) | an ABI-match check before the marker |
| `HirCallTarget::Import` | reaches codegen as an `unsupported` error | link-time symbol resolution, not yet built |
