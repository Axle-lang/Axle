# Assignability — coercion + numeric promotion

**What.** The one rule set that says whether a value of type `from` may reach a
slot of type `to`, and which cast the lowering writes when it may. It lives in
`crates/2-sema/axle_sema_core/src/assignability/`.

**Why.** Every boundary (`let`, argument, `return`, field, ternary, match arm)
asks the same question, and the **context is the only axis that differs**, so
`return` and `==` cannot drift apart.

**How to read it.** The decision order says which rule answers first, the
coercion categories say what each accepted flow materialises, and the last two
sections cover binary operators and where a widening lives.

## In the code

| Step or question | File | Entry point |
|---|---|---|
| Is this flow legal, against a program | `crates/2-sema/axle_sema_core/src/assignability/mod.rs` | `is_assignable_in_program` |
| Same, with a caller-supplied class walker | same | `is_assignable_checked` |
| The rules, in order | `crates/2-sema/axle_sema_core/src/assignability/rules.rs` | `is_assignable_dyn` |
| The lowering's door | `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/lower_ctx.rs` | `LowerCtx::is_assignable_in` |
| Lowering a value into a declared slot | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/into_slot.rs` | `lower_into_slot` |
| Shape changes asked before assignability | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/slot_fit.rs` | `fit_to_declared_slot` |
| Call arguments | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/args/signature.rs` | `coerce_call_args` |
| Explicit `as` | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/type_ops.rs`, `crates/0-base/axle_hir_core/src/cast_between.rs` | `cast`, `CastKind::between` |
| Numeric matrix and joins | `crates/0-base/axle_hir_core/src/ty/numeric/` | `conversion`, `join_lossless`, `join_numeric` |

The late `ReturnTypeChecker`
(`crates/2-sema/axle_sema_passes/src/hir_checks/types/return_type.rs`) asks the
same rules through `is_assignable_in_program` with `AssignContext::Return`.

## Contexts

`AssignContext` has five variants. One variant serves several call sites when
they share a rule set.

| Context | Asked by | Peels pointer wrappers |
|---|---|---|
| `VariableInit` | `let`, store, struct-literal field, enum payload, catch tail | yes |
| `CallArgument` | call, `super` call, constructor and builtin arguments | yes |
| `Return` | `return e` | yes |
| `TernaryBranch` | ternary branches, `??` fallback | no |
| `MatchArm` | match arms, array elements, equality operands | no |

## Decision order

`rules.rs::is_assignable_dyn` tries its rules in this order. The first rule that
returns a verdict wins; a rule that answers "not mine" falls through.

```text
is_assignable_dyn(from, to, ctx)
  1  from == to                                   -> true
  2  either side HirType::Error                   -> true   (already diagnosed)
  3  nullable_absorbs(from, to, ctx)              -> true   (else fall through)
  4  unit_verdict(from, to, ctx)                  -> Some(v) returns v
  5  numeric_assignable(from, to)                 -> true   (else fall through)
  6  User -> User                                 -> class_base(a, b)
  7  TraitObject -> TraitObject / User            -> class_base / args
  8  peels_pointers(ctx)?  no -> false
        (ternary, match arm, element and comparison contexts stop here)
  9  pointer_wrapper_compatible(from, to, ctx)    -> Some(v) returns v
 10  Future<A> -> Future<B>                       -> owning layer peeled, equal?
 11  array_compatible_for_init(from, to, ctx)     -> Some(v) returns v
 12  otherwise                                    -> false
```

Two consequences to keep in mind.

- **Rule 8 is where the context enters.** Pointer peeling is a property of the
  three storage contexts (`VariableInit`, `CallArgument`, `Return`), not of
  every flow.
- **Rule 5 is where the numeric policy enters.** It reads `HirType::conversion`
  and takes no context, so no context can accept a lossy conversion.

Two things happen before rule 1.

- `is_assignable_checked` peels a top-level **bounded window** from both sides.
  The window is held by the store check (`window_store`), not by assignability.
- `is_assignable_in_program` first checks a **trait application**: a value
  reaching `Source<i32>` must serve those very arguments
  (`HirProgram::serves_trait_application`), and a trait-typed value must carry
  the same ones. The class walker compares only `TypeId`s.

The class walker is `is_subclass_of`: identity, a transitive base of a class, a
declared trait, or a sub-trait that `extends` the super-trait.

## Coercion categories

### Identity
`T → T`: trivial, no coercion emitted.

### Numeric conversion

**One matrix decides, in every context:** `HirType::conversion(&self, to)`
(`crates/0-base/axle_hir_core/src/ty/numeric/conversion.rs`) answers `Lossless`,
`Narrowing` or `Refused`, and `numeric_assignable` accepts exactly `Lossless`.

The `as` classifier and the checked conversions read the same matrix, so
assignability and the cast kinds cannot disagree about whether `u32` fits `i64`.

| Pair | Verdict |
|---|---|
| integer → integer the target's window holds (`IntKind::fits_in`): `u8 → i16`, `u32 → i64` | `Lossless` |
| integer → float whose significand holds it (24 bits `f32`, 53 bits `f64`): `i32 → f64`, `i16 → f32`, `u32 → f64` | `Lossless` |
| `f32 → f64` | `Lossless` |
| any other numeric pair (narrower, sign change, rounding, float → integer, `f64 → f32`) | `Narrowing` |
| a pair with a non-number side | `Refused` |

Only integers and floats participate. `bool` and `char` are **not** numeric
here, so `char → i32` is an explicit `as` (or `c.code`), never implicit. A
bounded integer is read through to its base kind.

A lossy conversion is refused in every context. `g(3.9)` into an `i32`
parameter, `return big;` from an `i32` function and `f(someI64)` into an `i32`
slot are all E0001, and the site writes `as`, `T::clamp`, `T::from` or
`T::exact` ([`../../language/types.md`](../../language/types.md#numeric-conversions-as)).

An accepted conversion is materialised by `HirExpr::widen_into`, which asks
`CastKind::between` for the kind. The cast reads the **source** type's
signedness (`zext` from `u32`, `sext` from `i32`; `sitofp` against `uitofp`),
because an LLVM integer carries none: `4000000000` and `-294967296` are the same
bits.

Guard: `tests/samples/compile_fail/types/narrowing_argument_is_refused.axle`,
`tests/samples/compile_fail/types/narrowing_return_is_refused.axle`.

#### Branch joins

A ternary's two branches and a `match`'s arms meet on `HirType::join_lossless`:
the type one side reaches losslessly from the other. So `c ? 1 : x` with
`x : i64` is an `i64`, and a later arm wider than the first widens the whole
match.

- A pair with no lossless join (`i32` and `u32`) is refused.
- Every arm is then brought to the join by an explicit cast in the tree.
- A `??` fallback is the same: a literal takes the payload's type, and a
  narrower value is widened to it.

**Binary operators** keep the signedness mix refused (E0037). A comparison or an
arithmetic operation has no slot to take its type from, and
`HirType::join_numeric` does not pick a reading for it.

### Nullable

Three forms are accepted, in the `VariableInit`, `CallArgument`, `Return` and
`MatchArm` contexts (`rules.rs::nullable_absorbs`). Only the last one recurses.

| Form | Rule |
|---|---|
| **Identity** `T | null → T | null` | exact payload only |
| **Null literal** `null → T | null` | `null` is `Nullable<Unit>`; refused into a non-nullable slot |
| **Source widening** `T → U | null` | `T` reaches `U` under the ordinary rules |

**Source widening recurses on `U`** rather than asking `T == U`, so a subclass
reaches a base-typed payload: `Io → Exception | null` flows through the class
base chain, as `Io → Exception` does. A `cause : Exception | null` field, a
constructor parameter and a setter all need this shape.

Two rules decide the recursion, and a payload must satisfy both:

- the **binding** one: a numeric payload flows only as itself, because a tagged
  nullable holds its value at the payload's width, so an `i64` argument does not
  reach an `i32 | null` parameter;
- the **outer context's own**: a match arm compares rather than stores, and
  `peels_pointers` stops there on purpose.

`T | null → T` is the one direction still refused. It requires a check
(`x != null` flow narrowing, see [`nullable-narrowing.md`](nullable-narrowing.md)).

#### A literal takes the payload's type

A constant has no width of its own to keep, so `7` written into an `i64 | null`
slot is an `i64`, wherever the slot is.

| Door | How |
|---|---|
| `let`, store, `return`, field | `lower_into_slot` threads the slot's **payload** into the value it lowers |
| Call argument | one that failed assignability adopts the parameter's type (`literals::adopt_literal_type`, plus the float and shift width adoptions), then takes the same wraps as any other |

A *value* of another width is refused, as the binding rule says.

Guard: `nullable_slot_rejects_a_widened_scalar.axle` (compile_fail) holds the
refusal and `nullable_slot_takes_a_literal_at_its_payload_width.axle`
(compile_pass) the literal, both under `tests/samples/*/types/`.

#### The nullable wrap

**The coercion materialises an assignability already established.** Where a value
is lowered into a declared `T | null` slot, the `NullableWrap` cast retypes it
to the whole nullable type.

It is applied only once the value is assignable to the slot. The wrap turns the
value into `Nullable(X)`, so wrapping a payload that does not reach the slot's
inner type would let the `from == to` fast path answer for it: a `42` accepted
into an `Exception | null` slot, an `Io` into a `Bar | null` field.

A refused payload stays unwrapped, and the caller's check reports it. At a call
argument the wrap runs **after** the check (`coerce_call_args`);
`wrap_for_nullable_slot` asks the same question before wrapping.

Over a pointer payload a bare value and its wrapper share one representation.
Over a **value** payload the wrapper is the tagged `{ i1 present, T }` pair, and
a bare `T` would land on the present flag. Every path that stores a built value
therefore wraps it, a `??=` included.

### A literal takes the type of its slot

A value written into a declared slot is lowered in the shape the slot asks for
(`lower_into_slot`), before any assignability rule is consulted.

| Value | Decision |
|---|---|
| Literal into `T | null` | Typed against the payload `T`, then wrapped |
| Negated literal (`let x : i8 = -85`) | The sign is folded in (`unary::negated_literal`) |
| Constant integer expression (`1 + 1`, `~0`) | Every literal in it is typed (`const_int`) |
| Float constant (`0.5`, `-0.5`, `1.0 / 3.0`) into `f32`, or beside an `f32` operand (`a * 0.5`) | Retyped to `f32` (`HirExpr::adopt_float_width`, `binary::adopt_float_literal_width`) |
| Integer literal beside a typed comparison operand (`a < 100`) | Typed as the operand when it fits (`binary::adopt_comparison_literal_types`) |
| Float literal beside an `f32` comparison operand | Retyped only if exact in `f32` (`HirExpr::is_exact_in_single_precision`) |
| Literal shift count (`x << 3`) | Typed as the shifted value (`shift_count::confine`) |
| Constant converted to a float (`2.0 as f32`, `3 as f32`) | A float literal of the target's width |
| Fill of `T[N](v)` | Typed by the element the slot holds |
| Array literal into a dynamic `T[]` | Carries the capacity-and-length header |
| Array literal into `Trait[]` | The element type is threaded in |
| Lambda into `(T) => R` | The declared signature is threaded in |

**What goes wrong without it:**

- **Width.** The literal keeps its default width, so `-85` misses an `i8` slot
  and `-5` in an `i64[N]` builds a buffer of the wrong stride.
- **Comparisons and vectors.** A comparison runs widened and a vector select over
  it mixes lanes. `x <= 0.1` compared in `f64` is another question than in `f32`,
  so a literal that rounds in `f32` keeps its width.
- **Arithmetic.** It adopts only an unsigned counterpart, because `a + 100` on an
  `i8` is computed in `i32`.
- **Arrays.** A literal in a dynamic slot without a header leaves the slot's
  free and bounds check reading memory that is not there. A `Trait[]` literal
  would infer its first element's type and refuse the mix.
- **Lambdas.** An untyped parameter has nothing to infer from.

The conversion of a constant to a float is rounded to single precision for
`f32`; an integer converts only when the float holds it exactly
(`HirExpr::literal_converted_to_float`, folded by `const_fold`).

### Shape changes asked before assignability

`fit_to_declared_slot` runs first at the boundaries, and settles the question
when it applies.

| Case | Outcome |
|---|---|
| Header-less value into a `Trait` slot | boxed; the box stands in for the check |
| Named function into a thin `extern "C"` slot | adopted, or refused with its own reason |
| Plain `new T(...)` into a `Shared<T>` slot | E0034: it has no refcount header (`plain_new_into_shared`) |

### Heap variants

In a pointer-peeling context, `pointer_wrapper_compatible` in `rules.rs`
decides how wrappers flow.

| Pair | Flows when |
|---|---|
| `HeapOwned<T>` / `HeapShared<T>` ↔ bare `T` | identical, in either direction |
| owned or shared class → bare class or trait slot | the walker accepts the class id |
| same wrapper on both sides (`HeapOwned`, `HeapShared`, `Borrow`) | the inners flow |

Assignment between wrappers still carries ownership rules, see
[`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md).

**No `HeapOwned<T> → T[]` bridge in argument or return position, for any `T`
including `i8`.** A `new T[n]` buffer reaches a `T[]` parameter by identity: it
*is* a `T[]`. A bridge would only carry a headerless `i8[N](v)` result, or the
`&x` address of one byte, into a slot whose `Checked` index and `.length` read a
`[ capacity | length ]` header neither has.

`HeapOwned<T> → T[]` exists in **`VariableInit` only**
(`rules.rs::array_compatible_for_init`): the heap-array constructor `T[N]` /
`T[N](v)` is typed `HeapOwned<T>`, so `let arr : T[N] = T[N](v)` promotes to the
heap form. A numeric element must be identical. Being init-only, the rule also
admits a bare `new Cls()` into `let arr : Cls[]`.

### Struct address (`read_through_address`)

A struct method takes `self` as the **address** of its receiver's storage,
typed `HeapOwned<User(S)>`. Where the slot declares the struct `S`, the lowering
reads through the address, so the callee receives the fields. A class is exempt:
its value already is its object's address.

| From → To | Context | Result |
|---|---|---|
| `HeapOwned<User(S)>` → `User(S)`, struct | `VariableInit`, `CallArgument`, `Return` | a `Deref` is inserted |
| same | `TernaryBranch`, `MatchArm` | refused (rule 8) |
| `HeapOwned<User(C)>` → `User(C)`, class | peeling contexts | nothing to insert |
| `HeapOwned<User(S)>` → `User(T)`, `T ≠ S` | any | refused |
| the `self` slot of a method call | call | not read through |

`struct_value::read_through_address` is called from two places only:
`lower_into_slot` (`let`, store, `return`, struct-literal field) and
`coerce_call_args` (non-receiver arguments). Enum payloads (`lower_enum_ctor`)
and trait-contract arguments (`check_contract_args`) reach it through those
two.

Without it, `self.dot(self)` would pass an address where the callee declares a
struct, and nothing downstream reconciles the two.

### Arrays

`Array → Array` is admitted in **`VariableInit` only**
(`rules.rs::array_compatible_for_init`), on two conditions:

- **the two elements are identical.** An array is shared by pointer, so a wider
  element is a different GEP stride. Element width is settled upstream, when the
  initialiser is lowered into the slot's element type, so
  `let a : i8[4] = i32[4](1)` is already an `i8[4]` value here.
- **the extents are compatible**, as below.

| Value → slot | Accepted | Note |
|---|---|---|
| `T[n]` static → `T[m]` static | only if `n == m` (`let a : i32[8] = i32[4](42)` is refused) | the slot is sized by the annotation, the value keeps `[N x T]` |
| `T[n]` static → `T[]` | yes | the slot gains the `[ capacity | length ]` header |
| `T[]` → `T[n]` | no | a pointer cannot fill inline storage |
| `T[]` → `T[]` | yes | |

A reassignment uses the same rule, `VariableInit` being the single init and
reassign context.

**Only a literal or a binding can be re-shaped.**

- A `[a, b, c]` or `T[N](v)` written into a `T[]` is built with the header, so
  any static count may initialise the slot.
- A declared `T[N]` **binding** that holds a dynamic buffer is widened to `T[]`
  by `promote_array_size`, before this rule runs.
- A **place** keeps its storage: `self.m = new u8[128]` against an
  `m : u8[128]` field is E0001, and so is a struct-literal field of static
  extent.
- A `T[N]` *value* that already exists, read into a place that holds a `T[]`
  (field, element, enum payload, `return`), is refused before this rule with
  E0001 and the way out in the hint (`[...value]`):
  `into_slot::inline_array_meets_buffer_slot`.

Guard: `tests/samples/compile_fail/structs/fixed_array_into_a_dynamic_field.axle`.

### Dynamic-array decay (`as ptr`)

The only cast off a dynamic array is `array → ptr`: a `Reinterpret` to the
buffer's user-data pointer, **always `unsafe`-gated** (E0707 outside `unsafe`).

- `array → array` (`i8[] as i32[]`, a stride reinterpret) is rejected.
- `array → i64` is rejected.
- `is_reinterpretable_ptr` (`cast_between.rs`) excludes arrays, so bounds checks
  cannot be silently defeated.

The `unsafe` gate in `type_ops::cast` keys on the raw `HirType::Ptr` shape. It
fires when the source **or** the target is a `Ptr`:

- `ptr ↔ ptr`, `ptr ↔ i64` and `array → ptr` require `unsafe`;
- managed `T*` (`HeapOwned`, `HeapShared`) and class up/downcasts carry no `Ptr`
  and stay safe.

A reinterpret bridging `Nullable<T>` to another pointer shape sidesteps the
`Ptr`-keyed gate, see [Limits / Uncabled](#limits--uncabled).

A nullable is pointer-shaped only when its payload is:

| Payload | Layout of `Nullable<T>` | `as` |
|---|---|---|
| reference (class, exception, trait object, `string`, array, heap wrapper) | `T`, `null` takes a sentinel | like `T` |
| inline (scalar, struct, enum, tuple, static array, function value) | tagged `{ i1 present, T }` | E0001 |

The rule is `axle_hir_core::ty::nullable::is_tagged`, the one codegen types the
nullable by. `type_ops::cast` asks it with the program's type table before the
user-pair classifier, so `Nullable<Entry> as ptr<Entry>` and
`Nullable<Entry> as Entry` are both refused before codegen.

Two other refusals sit in `cast`: a cast **into** a bounded type, and a `void`
operand.

### Class hierarchy

| Cast or flow | Verdict |
|---|---|
| `Subclass → Superclass` | allowed (upcast) |
| `Superclass → Subclass` | only where an `is` test has narrowed the source in the enclosing block |
| `Concrete → Trait` | allowed if the class declares the trait |

Inside `if (x is Child) { … }` the value is already seen as the subclass, so
`as Child` is a zero-cost identity, not a runtime check. A downcast with no `is`
proof is E0001 (`downcast_without_is_proof`), and codegen refuses a `Downcast`
cast node outright.

Guard: `tests/samples/compile_fail/classes/edge_downcast_rejected.axle`.

### `Future<T>` payloads

`Future<A> → Future<B>` is admitted in the pointer-peeling contexts when `A` and
`B` are equal once a class's owning layer is taken off each
(`rules.rs::class_owning_layer_peeled`): `Future<Socket*>` and `Future<Socket>`
are one type.

A class written as a type argument is its owning pointer in a stdlib signature
and the bare class in a program's annotation. Without the peel,
`let f : Future<Socket> = spawn acceptFrom(srv);` would be refused with a type
the program never wrote.

Nothing else is peeled: the payload is what `await` hands back, so a payload of
another width or a subclass stays refused.

### Generic instantiation

`ArrayList<i32>` and `ArrayList<i64>`, or `ArrayList<MyClass>` and
`ArrayList<i32>`, are different `TypeId`s, so they are **invariant**. Each
concrete argument tuple monomorphises to its own cached instance, so a user
class never collapses into a shared dimension
([`../lowering/stdlib-class-synthesis.md`](../lowering/stdlib-class-synthesis.md)).

## Rules dispatch

`assignability/rules.rs` holds the main dispatcher.

### `void` per context

`Unit` is not a value, and each context says so in its own way
(`rules.rs::unit_verdict`).

A *written* `void` meets that rule earlier, where the type is resolved. The position
decides (`hir_builder/types/mod.rs`, `TypePosition`):

```text
 the type written for…                                      void
 ├─ Slot     a parameter, a field, a variable, an element,
 │           the payload of `T | null`, a tuple member,
 │           a type argument of `Shared`                    refused, E0001
 └─ Result   what a function or a function type returns,
             the outcome of a `Future<T>`, a raw pointee    `HirType::Unit`
```

A refused slot is `HirType::Error`, in the signature pre-pass too, so a call to the
function is not reported a second time.

| Context | `void` as source | `void` as target |
|---|---|---|
| `VariableInit` | refused (a `void` call initialises nothing) | settled by `from == to` |
| `CallArgument` | refused: `takes(touch())` | refused |
| `MatchArm` | refused: `[1, touch()]`, `touch() == 3` | refused |
| `Return` | refused: `return f();` with a `void` `f` | refused: `fn f(): void { return 42; }` |
| `TernaryBranch` | no special verdict | no special verdict |

A `void` to `void` `return` passes the `from == to` fast path. A `match` whose
arms are `void` never asks: the whole `match` is `void`, a statement, and the
slot it is stored in refuses it.

`HirType::Error` cannot change the source column: it is absorbed higher up, so a
rule that absorbed here would only let a genuine `void` through. `let n : i32 =
println("x")` would then build.

#### The `catch` handler exception

`catch_expr::finalize_handler` accepts a `void` tail in a handler that leaves
(`… catch e { exit(101); }`). The handler does not return, so the `__catch_tmp`
slot is never read on that path.

The question is settled at lowering: `HirExpr::diverges` reads the never-returns
stamp that call lowering wrote from the `axle_common::abi` list that also stamps
LLVM's `noreturn`. So `exit` is known here without a termination analysis.

- Any other `void` tail earns `catch_expr_no_value`.
- The handler's tail is lowered into the `__catch_tmp` slot
  (`block::convert_into_slot`, through `lower_into_slot`), so a bare literal
  takes the guarded expression's type.
- A tail of another type reaches `catch_expr_type_mismatch`.

## Numeric promotion

When a binary operator receives two different numeric types,
`HirType::promote_numeric` returns the wider one, any float being wider than any
integer. It returns `None` when either operand is not numeric (`bool + i32`,
`string + i32`, which go through paths such as `StringifyAndConcat`). The
signedness mix is refused first by `join_numeric`.

The common type is stamped on the node (`HirArithBinary::unified_ty`,
`HirCmpBinary::unified_ty`). **Sema is the sole writer**; codegen's
`expr::numeric::coerce_numeric` emits `sext` / `zext` / `fpext` / `trunc` (and
`sitofp` / `fptrunc`) from `unified_ty` against the operand type, and never
re-derives the common type (CONV-001).

Its tolerant pass-throughs carry no decision of their own: a `null` or pointer
value in a numeric slot, a SIMD `Vec` operand whose lanes already match, an `i1`
widened with `zext`.

## Where a slot's widening lives

**A numeric value stored into a wider numeric slot is a `Cast` in the HIR**, so
a pass between lowering and emission can fold through it, and a value arriving
at another width is refused by the checked store.

| Boundary | Who writes the cast |
|---|---|
| annotated `let`, store, struct-literal field | `lower_into_slot`, once assignable under `VariableInit` |
| call argument | `coerce_call_args` → `HirExpr::widen_into`, after its check |
| `return` | `hir_passes::numeric::return_widening`, after its check |
| `if` expression and `match` arms | where the expression is lowered |

For the arms, the two ternary branches and every yielding `match` arm are brought
to the join type.

The join of a conditional is the one boundary still reconciled at emission.
Source-written ternaries have their arms cast, but passes build conditionals of
their own (await normalisation, gather prefetch, the Mersenne fold) and
`coerce_numeric` brings each arm to the node's type. It also remains for the
operands of an operator.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Reinterpret of `Nullable<T>` to another pointer shape | not gated: the unsafe gate keys on the raw `Ptr` shape, which a nullable does not carry | extend the gate in `type_ops::cast` to a nullable source |

## See also

- [`type-narrowing.md`](type-narrowing.md) — the flow facts that let a downcast or a nullable read pass
- [`nullable-narrowing.md`](nullable-narrowing.md) — flow tracking for `T | null`, the one direction refused here
- [`bounds-analysis.md`](bounds-analysis.md) — ranges for checks, and the narrowing-cast refusal that reads them
- [`traits-and-generics.md`](traits-and-generics.md) — the class-base and trait walkers behind rules 6 and 7
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — ownership rules on heap variants
- [`../checks/unsafe-gate.md`](../checks/unsafe-gate.md) — the `unsafe` gate and the array-cast rules
- [`../lowering/ast-to-hir-contract.md`](../lowering/ast-to-hir-contract.md) — the lowering guarantees the coercions satisfy
