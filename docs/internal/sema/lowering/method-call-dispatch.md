# Method calls and member access — dispatch order

**What.** The order in which `obj.method(args)` and `obj.field` pick a lowering
for their receiver, and why each step sits where it does. **Why.** The order is
the contract: moving a step changes which diagnostic fires, or lets a receiver
reach a path that mis-diagnoses it.

## `obj.method(args)`

The first step that applies returns; no later step sees the call.
The code is `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method.rs`.

| # | Receiver | Lowering | Why it sits here | Without it |
|---|---|---|---|---|
| 1 | Bare identifier | A SIMD vector builtin (`f32x8.splat`); any other static receiver is refused, a local or param falls through | A `.` is static access only for vector builtins; every other static receiver needs `::` | `Class.method()` would resolve as a value call |
| 2 | Already `HirType::Error` | Walk the arguments for errors, return an error node | The failure is already reported | A second "method not found on `<type error>`" about a type no source wrote buries the real diagnostic |
| 3 | `Nullable`, not proven non-null | Refuse with the nullable-receiver diagnostic | Every later dispatch reaches through the receiver, so the question is asked once above them; `?.` needs no exemption | One dispatch kind would be covered and the others would load through null |
| 4 | Array, `.concat(other)` | Sugar for `[...arr, ...other]`, through the single concat lowering | Before the primitive and class paths | An array's `.concat` would fall through to "method not found" |
| 5 | `Future<T>` | The task methods | A `Future` has no class | The class path would find no method table |
| 6 | `Vec` value | SIMD instance methods (`sum`, `lane`, `withLane`, `fma`) | The static `f64x4.op(v, ..)` form keys off a type name upstream; producers are refused here | Lane operations on a value would not resolve |
| 7 | Primitive | An impl-block method first, then the built-in primitive table | A user-declared trait method on a primitive wins over the built-in one. Whether a receiver is offered to this surface is the tables' own question, shared with LSP completion | A primitive would fall through to "method not found" |
| 8 | Type parameter | The bound trait's contract | The template must type-check before any instantiation; the instantiation later dispatches to the type argument's method | A bounded generic body would not compile |
| 9 | Trait-typed | An RTTI-backed `HirCallTarget::TraitMethod` | A trait has no class method table | The class path's empty overload table would call a contract method not found |
| 10 | Class | Overload resolution along the `extends` chain, then the fallbacks below | Labels are split off here, the last point before the arguments are lowered | A label on an earlier form keeps its wrapper (E0745) |

### Details that belong to a row

- **Row 7, peeling.** A `T | null` receiver is peeled for the primitive path:
  a `?.` call resolves against the payload, and the peeled type relabels the
  receiver so a `string` or numeric parameter matches. `Nullable<String>` is the
  same opaque pointer as `String`.
- **Row 9, bounds.** The type table is read bounds-safe: `peel_class_id` can
  yield an id absent from it for a malformed or minimal program, where a direct
  lookup would panic.
- **Row 10, `type_args`.** The call-site `type_args` come from the receiver's
  class, not from the class that defines the method. An inherited method is
  declared on the base, but the substitution belongs to the receiver's
  instantiation.
- **Row 10, the shared tail.** It prepends the value receiver as `self` for an
  instance method and drops it for a static one (rare: `value.staticMethod()`).

### When no class method resolves

Three fallbacks run in order.

| Order | Fallback | Why this order |
|---|---|---|
| 1 | A function-typed field called indirectly (`obj.cb(args)`) | A field named `cb` cannot also name a method of the same class |
| 2 | An impl-block body for a value receiver (a box-compatible struct or enum) | The class has no method, the impl block may |
| 3 | A trait default body grafted onto the class; its free function takes `[receiver, ...args]` | The class omitted a defaulted method |

Arguments are converted once, before resolution. A branch that drops them never
converts them again: re-walking the AST doubles every nested-argument diagnostic
and inflates the node-id counter.

## `obj.field` and `obj?.field`

| Step | Decision | Why |
|---|---|---|
| 1 | An `Error` receiver returns an error node, silently | One fault, one diagnostic |
| 2 | A `Nullable` receiver not proven non-null is E0001 | Codegen would emit a load that null-derefs; the proof is the narrowing frame (see [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md)) |
| 3 | A built-in property (`arr.length`) comes from the `builtin_properties` table | One table shared with LSP member completion, never an inline name check |
| 4 | A tuple label (`size.w`) becomes its index, as the node `size.0` builds | A tuple has no fields to look up, and nothing downstream can tell the two apart |
| 5 | A user field is looked up with its visibility answered | Every path that reaches a field index comes through one lookup, so none can forget the check |

`obj?.field` shares steps 1 and 5 and emits `SafeField`, typed `Nullable<T>` so
`?.` chains. A built-in property under `?.` (`s?.length`) goes through the shared
safe-navigation ternary, the one `?.method()` uses, so the two cannot drift. The
guard reads its temp by name, which hands back the unwrapped payload; a `Local`
built from an id and a peeled type would be a second reading that misses the
unwrap.

## See also

- [`stdlib-class-synthesis.md`](stdlib-class-synthesis.md) — where the receiver's
  class and method tables come from.
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — the
  proof behind row 3 and step 2.
