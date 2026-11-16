# Closures, array spread, and join

Lambda capture restrictions, the array spread / concat element-ownership rules, and the `await all` join surface.

A lambda in Axle is a first-class function value. Its capture rules are
deliberately narrow in this stage: a capturing lambda may hold only by-value
scalars, and its environment must not outlive the frame that made it. Array
spread and concatenation copy elements, so they may copy only values that have
no owner to duplicate. `Async::all` joins a set of futures into one handle.
Each code below refuses one of those contracts, and each one names the fix
that keeps the program inside it.

The codes group by the mistake a user makes:

- **Capturing too much in a lambda** — E0730, E0731, E0733, E0734: the lambda
  would have to own a resource, write an outer variable, or outlive its frame.
- **Spreading or concatenating arrays wrongly** — E0735 to E0737.
- **Joining futures wrongly** — E0738, E0739.
- **Passing a value where the trait or type parameter cannot be used** — E0601
  to E0610, E0790, E0791.

## Lambda / closures (E0730-E0734)

Sema-time rejections on the Stage-1 capturing-closure surface — a
lambda whose captures are restricted to by-value scalars, and whose
environment must not outlive the frame that created it.

```axle
fn main() : i32 {
    let s : string = "hi";
    let f : () => string = () => s;   // E0731: captures an owning string by value
    return 0;
}
```

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0730 | A lambda parameter's type cannot be inferred: it is untyped and the lambda is not in a position that supplies an expected function type (a call argument against a `(T, T) => …` slot, or a typed `let`) | `cannot infer the type of a lambda parameter` | `error/msg/unsupported.rs` (`lambda_param_type_unresolved`) | `compile_fail/unsupported/lambda_closure.axle` |
| E0731 | A lambda captures an owning or non-scalar value by value | `a lambda cannot yet capture an owning or non-scalar value by value` | `error/msg/unsupported.rs` (`closure_capture_owning_value`) | `compile_fail/functions/closure_capture_owned.axle` |
| E0733 | An assignment writes to a captured variable | `cannot assign to a captured variable — captures are by value` | `error/msg/unsupported.rs` (`closure_capture_written`) | `compile_fail/functions/closure_capture_write.axle` |
| E0734 | A capturing closure flows into `spawn` or is held live across `await` | `a capturing closure cannot yet cross a `spawn` or `await`` | `hir_checks/concurrency/closure_capture.rs`, `error/msg/unsupported.rs` (`closure_in_concurrency`; the launch-operand form is `function_value_in_launch_operand`) | `compile_fail/functions/closure_capture_spawn.axle`, `compile_fail/concurrency/closure_in_a_struct_field_crosses_spawn_is_e0734.axle` |

**E0730.** The check runs when no parameter type can be read from context. Two
fixes: annotate the parameters, `(x : i32, y : i32) => …`, or pass the lambda
where the expected function type is known. A lambda passed to a constructor is
not one of the shapes that carries an expected signature, so it needs the
annotation.

**E0731 and E0733.** Stage 1 captures by value and only scalars. A captured
owning value would need an owner of its own, and a write to a captured binding
would change a copy the caller never sees. Fix: pass the value as a parameter,
and return the result instead of assigning to an outer variable.

**E0734.** A capturing closure's environment lives in the frame that created the
closure. A task launched by `spawn`, or a handle held across an `await`, can run
after that frame has returned. A bare function value carries no environment and
is not refused: a named function, or a lambda that captures nothing. A launch
operand that holds a function value inside a class, struct, tuple or array is
refused at the operand (`function_value_in_launch_operand`), because the closure
crosses inside the value.

Reserved and retired slots in this family are listed under
[Limits / Uncabled](#limits--uncabled).

## Array spread & concat (E0735-E0737)

Raised in `error/msg/types.rs` at the spread / `+` / `.concat` lowering site.

```axle
fn main() : i32 {
    let a : i32[] = [1, 2];
    let x : i32[] = ...a;        // E0735: a spread outside an array literal
    return 0;
}
```

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0735 | A `...` spread appears outside an array literal `[ … ]` | `a `...` spread is only allowed inside an array literal `[ … ]`` | `error/msg/types.rs` (`spread_outside_array_literal`) | `compile_fail/arrays/spread_outside_literal.axle` |
| E0736 | A spread, `+` or `.concat` operand is not an array `T[]` | `a spread / `+` / `.concat` needs an array; `{found}` is not `T[]`` | `error/msg/types.rs` (`spread_operand_not_array`) | `compile_fail/arrays/spread_non_array.axle`, `compile_fail/arrays/concat_array_and_scalar.axle` |
| E0737 | An array spread or concat copies a `T[]` whose elements own a resource | `cannot copy `{elem}[]`: its elements own a resource, so a copy would create two owners and double-free at scope exit` | `error/msg/types.rs` (`array_copy_owned_element`) | `compile_fail/arrays/spread_owned_class.axle` |

**Fix:** wrap the spread in an array literal (`[ ...arr ]`) for E0735; spread
or concatenate only arrays (E0736); for E0737, hold the elements in a
`Shared<…>` so a copy co-owns the referent instead of duplicating an owner.

A copy of a slot is only safe when sema has stamped how the copy is owned
(`copy_inc`, in the array spread design page). An element type whose copy would
be a second owner with no refcount to share is refused, because scope exit would
release the same object twice.

## Join — `Async::all` / `await all` (E0738-E0739)

`hir_builder/expr/dispatch/calls/intrinsics/async_call.rs` — the storable-join mint
(`HirExprKind::JoinCreate`). See
[`../../concurrency/join-all.md`](../../concurrency/join-all.md).

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0738 | `Async::all(x)` / `await all x` where `x` is not a `Future<T>[]`: not an array, or an array whose element type is not `Future<T>` | `` `Async::all` / `await all` needs a `Future<T>[]`; `{found}` is not an array of futures `` | `error/msg/types.rs` (`async_all_operand_not_future_array`) | `compile_fail/concurrency/async_all_not_array.axle`, `compile_fail/concurrency/async_all_wrong_elem.axle` |
| E0739 | `Async::all` called with a number of arguments other than one | `` `Async::all` takes exactly one argument (the futures array), found {count} `` | `error/msg/types.rs` (`async_all_arity`) | none yet: no sample holds it |

Reused codes, which a join inherits from the operations it wraps:

- **E0729** — the joined element type `T` must be handle-portable, the same
  predicate `spawn` and `await` gate on (see [concurrency](concurrency.md#e0729--handle-portability)).
- **E0721 / E0722** — an `await all` suspension inside a loop or a protected
  scope is refused, exactly like a bare `await`.
- **E0510** — a second `await` of a stored `Future<T[]>` handle. The linear-use
  walker tracks any `Future<_>`-typed local or parameter, so a joined handle is
  covered without a code of its own.

## Generics and traits (E0601-E0610)

Monomorphisation-time rejections at the instantiation / call site.
See [`../../sema/typing/traits-and-generics.md`](../../sema/typing/traits-and-generics.md) for the full typing context.

Each code here is raised when a generic or trait-typed use cannot be lowered
for the concrete type it was given. The message names the type and the bound,
and the fix is to make the type satisfy the bound or to name the type argument.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0601 | A trait bound `<T: Trait>` is not satisfied by the concrete type argument at the call site (`save(socket)` where `Socket` is not `Serialize`). The error points at the argument, not the generic definition | `` `{ty}` does not satisfy the trait bound `{bound}` `` | `error/msg/oop.rs` (`trait_bound_not_satisfied`) | `compile_fail/bounds/structural_bound_missing_method.axle`, `compile_fail/bounds/primitive_bound_uncovered.axle` |
| E0602 | A `match type` arm marked `unsupported "msg"` is selected, by a concrete scrutinee or at a generic instantiation. Raised in sema, carrying the author's message, so the residual node never reaches codegen | `this `match type` arm is marked unsupported: {msg}` | `error/msg/oop.rs` (`match_type_unsupported`) | `compile_fail/generics/match_type_unsupported_selected.axle` |
| E0603 | A generic free function call cannot infer a type parameter from its arguments: the parameter appears only in the return type, or in no inferable position | `` cannot infer the type argument(s) of generic function `{name}` from its arguments `` | `error/msg/oop.rs` (`cannot_infer_type_args`) | `compile_fail/generics/generic_free_fn_uninferrable.axle` |
| E0604 | A generic stdlib collection (`HashMap` / `ArrayList` / `HashSet`, carried-body forms) is instantiated with a by-value owned or heap-class element | `generic collection element `{ty}` must be a value or primitive type` | `error/msg/oop.rs` (`generic_owned_element_unsupported`), raised in `hir_builder/stdlib_class/instantiate/bounds.rs` (`owned_element_in_carried_collection`) | `compile_fail/generics/owned_class_element_in_arraylist.axle` |
| E0790 | A float is the key of a hashing collection (`HashMap<f64, V>`, `HashSet<f32>`) | `` `{collection}` cannot be keyed by `{ty}`: a float is not a reliable key `` | `error/msg/oop.rs` (`float_hash_key`), raised in `hir_builder/stdlib_class/instantiate/bounds.rs` (`float_key_in_hashing_collection`) | `compile_fail/generics/hashset_keyed_by_a_float.axle`, `compile_fail/generics/hashmap_keyed_by_a_float.axle` |
| E0791 | A carried-body collection is instantiated with a `T \| null` over a `struct` or `enum` | `` `{collection}` cannot hold `{ty}`: a stored null and an absent entry would be the same answer `` | `error/msg/oop.rs` (`nullable_value_element`), raised in `hir_builder/stdlib_class/instantiate/bounds.rs` (`nullable_value_in_carried_collection`) | `compile_fail/generics/hashmap_value_nullable_struct.axle` |
| E0605 | A trait with no implementing class at all is used as a value, parameter or field type | `trait `{name}` has no implementors and cannot be used as a value type` | `hir_checks/traits/value_trait_use.rs` (`trait_no_implementors`) | `compile_fail/oop/trait_no_implementor_value_type.axle` |
| E0606 | A class satisfies a trait bound structurally but omits a method the trait supplies a default for, without declaring `: Trait` | `class `{class}` relies on trait `{trait_name}`'s default method `{method}` through structural conformance` | `hir_builder/stdlib_class/instantiate/bounds.rs` (`structural_default_reliance`), `error/msg/oop.rs` (`relies_on_structural_default`) | `compile_fail/bounds/structural_default_reliance.axle` |
| E0608 | A non-generic free function is called with explicit type arguments | `function `{name}` is not generic but is called with type arguments` | `error/msg/oop.rs` (`type_args_on_non_generic`) | `compile_fail/generics/explicit_type_args_free_call.axle` |
| E0609 | An `exception` declares a trait supertype | `throwable class `{class}` cannot implement trait `{trait_name}` — an exception class carries its runtime type tag in a different slot` | `error/msg/oop.rs` (`throwable_implements_trait`) | `compile_fail/oop/throwable_implements_trait.axle`, `compile_fail/derive/derive_on_exception_rejected.axle` |
| E0610 | A trait some call site dispatches through has a stdlib handle-class implementor | `trait `{trait_name}` is dispatched here and `{class}` implements it, but `{class}` is a handle class` | `error/msg/oop.rs` (`handle_class_implements_trait`), `hir_checks/traits/trait_handle_dispatch.rs` | unit test `test_dispatched_trait_with_a_handle_implementor_is_rejected` in `hir_checks/traits/trait_handle_dispatch.rs` |

**E0601 and E0606.** A bound is met by a class that declares `: Trait`, by a
primitive or value type equipped by an `impl` block, or by a class that
provides the methods structurally. A structural class that leans on a trait default is refused,
because a default body is grafted only onto an explicit implementor. The
structural class would carry no dispatch row for that slot, and a bounded call
would abort at run time.

**E0604.** Each element of a carried-body collection is stored without a
per-element refcount increment, so an owned element would be leaked. `Shared<U>`
and `string` elements are not refused: the per-instance element-ownership pass
balances co-owned `Shared<U>` stores, and the synthesised destructor frees the
owned `string` slots. Fix: use a value or primitive element type.

**E0790.** `hash_key` has no lowering for a float: `NaN != NaN` breaks the equality a
probe ends on, and a float's identity is its rounding. The key is the first type
argument of a collection in `HASHING_COLLECTION_NAMES`; a float *value* is
unaffected, and `ArrayList<f64>` stays legal. Fix: key by an integer or by a
`string` the value formats to.

**E0791.** `HashMap.get` and `ArrayList.get` / `pop` answer `V | null`. A pointer-shaped
element (a class) keeps its one null; a `T | null` over a `struct` or `enum` is the
tagged `{ present, value }` pair, and `V | null` over it has no representation that
keeps a stored null apart from an absent entry. Fix: hold the element itself and
track presence separately, or declare the element a `class`.

**E0605 and E0610.** Trait dispatch selects a body by the receiver's runtime
type id, reading a row from the trait's dispatch table. A trait with no row has
nowhere to dispatch (E0605). A stdlib handle class has no leading header for
that switch to read, because its value is an `i64` registry index (E0610). The
E0610 gate reads the pair, a dispatched trait and a handle implementor, not the
declaration, so a class that only declares `: Closeable` and is never dispatched
through is accepted.

**E0609.** A throwable carries its `__type_id` tag in a trailing slot, while
trait dispatch reads the tag from the leading header. The combination would read
the first user field as the tag and miscompile, so sema refuses it and codegen
re-asserts the invariant.

**E0608.** A turbofish binds against a generic function's type parameters. On a
function with none, the arguments have nothing to bind, so the program is
refused rather than the arguments being dropped. Fix: remove the `<…>`.

Some trait-correctness cases are already covered by codes outside this range, so
no new code is minted for them:

- A **static** class method offered against an **instance** trait contract is
  reported as a missing body, **E0026**, because trait dispatch prepends a
  receiver that a static method has no slot for.
- A trait-method override whose signature drifts from the contract is
  **E0029**; conformance re-checks the full base chain.
- An exception that escapes a trait-typed call is **E0005**; the call site enforces
  the trait method's declared `!` set exactly like a direct call.

## Limits / Uncabled

| Code | State | Why it cannot fire / where it would plug in |
|---|---|---|
| E0702 | reserved, no variant | the slot is held for a future language-feature family; try-with-resources is lowered by desugaring, so nothing needs it |
| E0706 | not a slot, no variant | held for a codegen leak marker on top-level globals; constants are materialised directly and a constant initialiser is required (E0720), so no site raises it |
| E0732 | retired, no variant | a lambda capturing a `Shared<T>` value is co-owned into the environment and balanced by escape and drop insertion, so nothing fires |
| E0607 | reserved, no variant | open for a future monomorphisation diagnostic (ambiguous or orphan trait impl, a non-dyn-compatible `dyn Trait`); nothing mints it yet |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| a capturing lambda holds only by-value scalars; E0731 and E0733 "capture by value and only scalars" | the E0731 hint admits `Shared<T>` handles too, and the E0732 row above says a `Shared<T>` capture is co-owned | contradiction | `crates/2-sema/axle_sema/src/error/msg/unsupported.rs` (`closure_capture_owning_value`) |
