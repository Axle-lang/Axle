# Method calls and member access — dispatch order

**What.** The order in which `obj.method(args)`, `obj?.method(args)`, `obj.field` and `obj?.field` pick a
lowering for their receiver.

**Why.** The order is the contract: moving a step changes which diagnostic fires, or lets a receiver reach a
path that mis-diagnoses it.

**How to read.** One table per shape. It runs during lowering (AST → HIR), in
`axle_sema_lowering::hir_builder::expr`.

## In the code

| Shape | File (under `hir_builder/expr/`) | Entry point |
|---|---|---|
| `obj.method(args)` | `dispatch/calls/method.rs` | `method_call` |
| `obj?.method(args)` | `dispatch/calls/method/safe_method.rs` | `safe_method_call` |
| `Name::method(args)` | `dispatch/calls/method/static_call.rs` | `static_identifier_call` |
| Shared tail of both call shapes | `dispatch/calls/method/finish.rs` | `finish_method_call` |
| Overload choice | `dispatch/calls/args/resolution.rs` | `resolve_overload`, `resolve_method` |
| `obj.field`, `obj?.field`, `tuple.N` | `access_grp/access.rs` | `field_access`, `safe_field_access`, `tuple_access` |

## `obj.method(args)`

The first step that applies returns; no later step sees the call.

```
  obj.method(args)
    │
    ├─ head is a primitive type name (`i8::from(x)`) ─▶ member of the type, no receiver
    ├─ head is a bare type name reached by `.` ───────▶ refused, E0027
    │
    ▼  lower the receiver
    ├─ Error ─────────▶ walk the arguments, return Error
    ├─ unproven null ─▶ refused
    │
    ▼  receivers with no class
    ├─ array `.concat` ─▶ Future ─▶ Vec ─▶ primitive ─▶ type parameter ─▶ trait
    │
    ▼  class method table (overloads, `extends` chain)
    ├─ found ──▶ finish_method_call ──▶ HirCallTarget::Method
    └─ not found ─▶ fn-typed field ─▶ impl block ─▶ trait default ─▶ unknown method
```

| # | Receiver | Lowering | Why it sits here |
|---|---|---|---|
| 0 | Head is a primitive type (`i8::from(x)`) | `primitive_members::call`; no receiver is lowered | The head is a type, so the member is looked up on the type |
| 1 | Bare identifier naming a type, or a vector type name | Refused: a static is reached with `::` (E0027). A local or param falls through | Otherwise `Class.method()` would resolve as a value call |
| 2 | A type that is or holds `HirType::Error`, as `Shared<…>` over an unknown name | Walk the arguments for errors, return an error node | The failure is already reported |
| 3 | `Nullable`, not proven non-null | Refused with the nullable-receiver diagnostic (E0001) | Asked once above every later dispatch; `?.` needs no exemption |
| 4 | Array, `.concat(other)` with one argument | Sugar for `[...arr, ...other]` through `build_array_concat` | An array's `.concat` would fall to "method not found" |
| 5 | `Future<T>` | The task methods (`concurrency_method_call`) | A `Future` has no class |
| 6 | `Vec` value | SIMD instance methods (`sum`, `lane`, `withLane`, `fma`, …) through `dispatch_vec_instance`; producers are refused there | The `f64x4::op(v, …)` form keys off a type name, not a value |
| 7 | Primitive | An impl-block method first, then the built-in primitive table | A user-declared trait method on a primitive wins |
| 8 | Type parameter | The bound trait's contract (`try_bound_param_method`) | The template type-checks before any instantiation |
| 9 | Trait-typed | `trait_method_call`: an RTTI-backed `HirCallTarget::TraitMethod` | A trait has no class method table |
| 10 | Class | Overload resolution along `extends`, then the fallbacks | Labels are split off here, just before the arguments are lowered |

**Who is offered to row 7.** `primitive_methods::admits_receiver` (in `axle_hir_core::tables`) answers it, one
step before "what does it offer". The LSP's member completion reads the same table.

### Details that belong to a row

| Row | Detail |
|---|---|
| 7 | A `T \| null` receiver is peeled: a `?.` call resolves against the payload, and the peeled type relabels the receiver. `Nullable<String>` is the same opaque pointer as `String` |
| 7 | A name absent from the table is "method not found"; the converted arguments are dropped, never re-converted |
| 9 | The type table is read bounds-safe: `peel_class_id` can yield an id absent from it for a malformed program |
| 10 | Argument labels on an earlier row keep their wrapper and are refused (E0745) |
| 10 | The substitution (`type_args`) comes from the **receiver's** class, not the class that defines the method |

### The class path

1. Split labels (`named_args::split`), convert the arguments once.
2. `resolve_overload`, then `resolve_method` by name alone.
3. Nothing found: `trait_qualified_member` looks for members that name a trait (`fn Shape::v`).
   - One such member is the call's body.
   - Two leave the call naming neither: E0785, with `Trait::method(value)` as the way to say which.
   - Inside a trait's default body, that trait's member is the one meant.
4. Found: [`finish_method_call`](#the-shared-tail). Not found: the three fallbacks.

| Fallback | What it tries | Why in this order |
|---|---|---|
| 1. `fn_field_call` | A function-typed field called indirectly (`obj.cb(args)`) | A field named `cb` cannot also name a method of the class |
| 2. `try_impl_method` | An impl-block body for a value receiver (box-compatible struct or enum) | The class has no method, the impl block may |
| 3. `try_trait_default_method` | A trait default body grafted onto the class; the free function takes `[receiver, ...args]` | The class omitted a defaulted method |

After the three, `LowerCtx::unknown_method` (`ctx/known_names.rs`) words the refusal: a type-parameter
receiver, a field called like a method, or "no such method" with a near name suggested.

### The shared tail

`finish_method_call` is the one place a method call is built.

1. `check_method_visible`. A refused call is still lowered, so one fault gives one diagnostic.
2. Check the argument labels against the callee's parameter names.
3. Receiver: a static method drops it (`value.staticMethod()`, rare). An instance method gets `self` prepended, after two adapters:

| Adapter | Applies to | Effect |
|---|---|---|
| `shared_receiver_as_payload` | a `Shared<T>` handle | viewed as its object (`mem::shared_object`, no code emitted), typed `T*` so an inherited method takes it; an `own self` method is refused (E0504) |
| `value_receiver_as_ptr` | a `struct` value | wrapped in `&receiver`, so `mut self` writes through to the caller's binding |

4. Substitute the receiver instantiation's `type_args` into the return type and signature.
5. `check_call_signature_subst`, then `make_call` with `HirCallTarget::Method { class, method }`.

## `obj?.method(args)`

`safe_method_call` binds the receiver to a temp (evaluated once) and reuses `method_call` under a null guard
(`safe_nav::guard_null`):

```
  { let recv = object;  (recv == null) ? null : recv.method(args) }
```

The result is `R | null`. A `void` method has no value to put beside `null`, so its guard is a statement,
`if (recv != null) { … }`, and the expression is `void`.

## `obj.field` and `obj?.field`

| Step | Decision | Why |
|---|---|---|
| 1 | An `Error` receiver returns an error node, silently | One fault, one diagnostic |
| 2 | `.field` on a `Nullable` not proven non-null is refused | Codegen would emit a load that null-derefs; the proof is the [narrowing frame](../typing/nullable-narrowing.md) |
| 3 | A `Shared` array is viewed as its array (`shared_array::array_view`) | The property and field steps see the array |
| 4 | A built-in property (`arr.length`) comes from the `builtin_properties` table | One table shared with LSP completion, never an inline name check |
| 5 | A tuple label (`size.w`) becomes its index, the node `size.0` builds | A tuple has no fields to look up |
| 6 | `.start`, `.end`, `.inclusive` on a range value | A range has no field layout |
| 7 | A user field, through `lookup_field` | Every path to a field index answers visibility (E0004) there |

**`obj?.field`** shares step 1, skips step 2, and emits `SafeField` typed `Nullable<T>`, so `?.` chains. A
built-in property under `?.` (`s?.length`) goes through the same null guard as `?.method()`. The guard reads
its temp by name, which hands back the unwrapped payload.

Guard: `tests/samples/compile_fail/static_access_via_dot.axle` (E0027),
`compile_fail/classes/method_on_nullable_class_receiver.axle` (E0001),
`compile_fail/oop/trait_qualified_bare_call_ambiguous.axle` (E0785),
`compile_fail/ownership/own_self_through_shared_handle.axle` (E0504),
`compile_pass/oop/safe_method_call_on_class_receiver.axle`.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — where the receiver's class and method tables come from.
- [`type-resolution.md`](type-resolution.md) — how names resolve before dispatch.
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — the proof behind row 3 and step 2.
- [`../typing/traits-and-generics/dispatch.md`](../typing/traits-and-generics/dispatch.md) — trait-typed calls.
