# Assignability — coercion + numeric promotion

`crates/2-sema/axle_sema/src/assignability/` — rules for deciding whether `T` is assignable to `U`, and what coercion to apply.

**What this page answers:** given a lowered value of type `from` reaching a slot
of type `to` in a given `AssignContext`, is the flow legal, and what coercion must
the lowering stamp so codegen sees a value of the slot's shape. **Why it is one
decision:** every HIR builder call site (`let`, call argument, `return`, struct
literal field, ternary, match arm) asks the same `is_assignable_checked`, and the
context is the only axis that differs, so `return` and `==` do not drift apart.
**How to read it:** the decision order below says which rule answers first; the
coercion categories say what each accepted flow materialises; the numeric
promotion section is the binary-operator twin of the same table.

## Decision order

`rules.rs::is_assignable_dyn` tries its rules in this order. The first rule that
returns a verdict wins; a rule that answers "not mine" falls through.

```text
is_assignable_dyn(from, to, ctx)
  1  from == to                                   -> true
  2  either side HirType::Error                   -> true   (already diagnosed)
  3  nullable_absorbs(from, to, ctx)              -> true   (else fall through)
  4  unit_verdict(from, to, ctx)                  -> Some(v) returns v
  5  numeric_assignable(from, to, ctx)            -> true   (else fall through)
  6  User -> User                                 -> class_base(a, b)
  7  TraitObject -> TraitObject / User            -> class_base / args
  8  peels_pointers(ctx)?  no -> false
        (ternary, match arm, element and comparison contexts stop here)
  9  pointer_wrapper_compatible(from, to, ctx)    -> Some(v) returns v
 10  Future<A> -> Future<B>                       -> owning layer peeled, equal?
 11  array_compatible_for_init(from, to, ctx)     -> Some(v) returns v
 12  otherwise                                    -> false
```

Two consequences to keep in mind when reading a row below. Rule 8 is where the
context enters: pointer peeling is a property of the three storage contexts
(`VariableInit`, `CallArgument`, `Return`), not of every flow. Rule 5 is where the
numeric policy enters: its signedness and float-to-int refusals run before the
context arm, so no context can accept them.

## Coercion categories

### Identity
`T → T`: trivial, no coercion emitted.

### Numeric widening
- `i8 → i16 → i32 → i64` — sign-extended
- `f32 → f64`

Only `is_integer()` / `is_float()` types participate in implicit numeric
assignability; `bool` and `char` are **not** numeric here, so `bool → i32`
/ `char → i32` require an explicit `as` cast (handled in
`expr::coerce::type_ops`), not implicit widening.

No implicit narrowing — `i64 → i32` requires explicit `as`.

No implicit signedness change between two integer types, in any context.
`u32 → i64` is refused even though it loses no value, and `u32 → i32` is
refused because it changes what a value with the high bit set means.
`numeric_assignable` (`rules.rs`) checks this before its per-context arm runs,
so the refusal is one line rather than a per-context exception.

No implicit `float → int` — in **every** context (including the loose
ones below). The rounding has to be named: `x as i32` truncates toward zero
and saturates out of range, and `round()` / `floorToInt()` / `ceilToInt()`
name the other three. The implicit path emits
`implicit_float_to_int_forbidden` (E0001) at the call / return / coercion boundary,
so `g(3.9)` into an `i32` param and `return 3.9;` from an `i32` function are
rejected. `numeric_assignable` (`rules.rs`) refuses the `(float, int)` pair
before any context-specific rule runs.

**In `VariableInit`, an `int → float` widening is implicit when it is exact**
(`rules.rs::int_fits_float_exactly`; the loose contexts below need no such test). The criterion is the significand: an
`f32` holds 24 bits and an `f64` holds 53, so `i32 → f64` is implicit while
`i32 → f32` and `i64 → f64` are not — the first drops bits the second would
keep. Exactness is what earns the silence: nothing at the site can read a
rounding that did not happen. A width that does not fit needs `as`, where the
author says they know.

Signedness does not enter the integer-to-float rule (the signedness check
applies only when both sides are integers). The conversion reads the reading off the
*source* type it is handed (`coerce_numeric`'s `from`), because an LLVM integer
carries no signedness — `4000000000` and `-294967296` are the same bits, and
`sitofp` on the first hands back `-294967296.0`. `u32 → f64` is therefore
implicit like `i32 → f64`, and `u16 → f32` like `i16 → f32`.

In `VariableInit` context the rule is the strict width ordering above
(`numeric_rank(from) <= numeric_rank(to)`, plus the exact `int → float`
widening and `f32 → f64`). Every other context (`Return`, `CallArgument`,
comparison, ternary, match-arm) accepts any numeric ↔ numeric pair that keeps
the signedness and does not go `float → int`, and lets codegen reconcile the
representation — so an `i64 → f32` argument is admitted where a
`let x : f32 = someI64` is not. That looseness is deliberate: a call's
parameter type is stated at the callee, where the author reads it.

### Nullable

Three forms, and only the last one recurses (`rules.rs::nullable_absorbs`),
in the storage / call-arg / match-arm / return contexts:

- **Identity** — `T | null → T | null`: allowed, exact payload only.
- **Null literal** — `null → T | null`: allowed. `null` is `Nullable<Unit>`
  and flows into any nullable slot; into a non-nullable one it is still
  refused (`null` is a distinct type).
- **Source widening** — `T → U | null`: allowed when `T` reaches the
  payload `U` under the **ordinary** rules. The test recurses on `U` rather
  than asking `T == U`, so a subclass reaches a base-typed payload —
  `Io → Exception | null` flows through the class base chain, exactly as the
  non-nullable `Io → Exception` does. Two rules decide that recursion, and a
  payload must satisfy both: the **binding** one (a tagged nullable holds its
  value at the payload's width, so an `i64` argument does not reach an
  `i32 | null` parameter) and the outer context's own — a match arm compares
  rather than stores, and `peels_pointers` stops there on purpose. This is the
  shape a `cause : Exception | null` field, a constructor parameter and a
  setter all need.

**A literal takes the payload's type.** A constant has no width of its own to
keep, so `7` written into an `i64 | null` slot is an `i64`, wherever the slot
is: `lower_into_slot` threads the slot's **payload** into the value it lowers
(a `let`, a store, a `return`), and a call argument that failed assignability
adopts the parameter's payload (`literals::adopt_literal_type`) before it takes
the same wraps as any other argument. A *value* of another width is refused as
the binding rule above says; `nullable_slot_rejects_a_widened_scalar.axle`
holds the refusal and `nullable_slot_takes_a_literal_at_its_payload_width.axle`
the literal.

`T | null → T` is the one direction still refused: it requires a check
(`x != null` flow narrowing — see [`nullable-narrowing.md`](nullable-narrowing.md)).

**The coercion materialises an assignability already established.** Where a
value is lowered into a declared `T | null` slot (`let`, struct-literal field,
assignment RHS), the `NullableWrap` `Cast` retypes it to the whole nullable
type. It is applied only once the value is assignable to the slot's **inner**
type: the wrap turns `Nullable(X)` into `Nullable(X)`, so wrapping a payload
that does not reach `X` would let the caller's `from == to` fast path answer
for a payload it never looked at — a `42` accepted into an `Exception | null`
slot, an `Io` into a `Bar | null` field. A refused payload stays unwrapped,
and the caller's assignability check reports it. (At a call argument the wrap
already runs *after* the check, `signature.rs::coerce_call_args`; `into_slot`
asks the same question before wrapping.)

Over a pointer payload a bare value and its nullable wrapper share one
representation. Over a **value** payload the wrapper is the tagged
`{ i1 present, T }` pair, and a bare `T` would land on the present flag. Every
path that stores a built value therefore wraps it, a `??=` included.

### A literal takes the type of its slot

A value written into a declared slot is lowered in the shape the slot asks for
(`lower_into_slot`), before any assignability rule is consulted.

| Value | Decision | Without it |
|---|---|---|
| Literal into `T | null` | Typed against the payload `T`, then wrapped | The literal keeps its default width and a slot that accepts it refuses it |
| Negated literal (`let x : i8 = -85`) | The sign is folded in (`unary::negated_literal`) | The slot's type reaches `85`, not `-85`, and the literal takes its own width |
| Constant integer expression (`1 + 1`, `~0`) | Typed like one literal, by reaching every literal in it (`const_int`) | A typed value inside it keeps the promotion rule instead |
| Float constant (`0.5`, `-0.5`, `1.0 / 3.0`) into an `f32` slot, or beside an `f32` operand (`a * 0.5`) | Retyped to `f32`, every node of it (`HirExpr::adopt_float_width`, called by `binary::adopt_float_literal_width` and `into_slot`) | The constant is an `f64`, the operation widens to `f64`, and the `f32` slot refuses it: every line needs `as f32` |
| Fill of `T[N](v)` | Typed by the element the slot holds | `-5` stays an `i32` in an `i64[N]` and the buffer gets the wrong stride |
| Array literal into a dynamic `T[]` | Carries the capacity-and-length header | The slot's free and bounds check read a header that is not there |
| Array literal into `dyn Trait[]` | The element type is threaded in | The literal infers its first element's type and refuses the mix |
| Lambda into `(T) => R` | The declared signature is threaded in | An untyped parameter has nothing to infer from |

### Heap variants
- `HeapOwned<T>` vs `HeapShared<T>` vs `Borrow<T>` vs `ArenaRef<T>`: all addressable as `T` behind a pointer, but assignment between them carries strict ownership rules. In a pointer-peeling context (`pointer_wrapper_compatible` in `rules.rs`), `HeapOwned<T>` and `HeapShared<T>` interchange with a bare `T` in either direction, and a pair of the same wrapper flows when its inners do. See [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md).
- **No `HeapOwned<T> → T[]` bridge in argument / return position, for any `T` including `i8`.** A `new T[n]` buffer reaches a `T[]` parameter by identity — it *is* a `T[]`. What such a bridge would carry is the population it was never meant for: a headerless `i8[N](v)` constructor result, or the `&x` address of one byte, into a slot whose `Checked` index and `.length` read a `[ capacity | length ]` header neither has.
- `HeapOwned<T> → T[]` in **`VariableInit` only** (`rules.rs::array_compatible_for_init`): the heap-array constructor `T[N]` / `T[N](v)` is typed `HeapOwned<T>`, so a `let arr : T[N] = T[N](v)` binding promotes to the heap form — for any `T`. Being `VariableInit`-only, the rule also admits shapes it was not aimed at: a bare `new Cls()` still type-checks into `let arr : Cls[] = new Cls()`, a different imprecision from the argument-position rule above.

### Struct address (`read_through_address`)

A struct method takes `self` as the address of its receiver's storage, typed
`HeapOwned<User(S)>`. That address stands where the struct `S` is declared, and
the lowering reads the struct through it at the slot boundary, so the callee
receives the fields and not the pointer. A class is exempt: its value already
is its object's address, so no read is inserted.

| From | To | Context | Allowed | Materialised by |
|---|---|---|---|---|
| `HeapOwned<User(S)>`, `S` a struct | `User(S)` | `VariableInit`, `CallArgument`, `Return` | yes | `Deref` of the address, by `struct_value::read_through_address` |
| `HeapOwned<User(S)>`, `S` a struct | `User(S)` | `TernaryBranch`, `MatchArm`, element, comparison | no (rule 8 stops the peel) | none, the flow is refused |
| `HeapOwned<User(C)>`, `C` a class | `User(C)` | peeling contexts | yes | none: the object address is the class value |
| `HeapOwned<User(S)>` | `User(T)`, `T ≠ S` | any | no | none |
| the receiver of a method call (the `self` slot) | the struct | call | not read through | the slot index guard in `coerce_call_args` skips the receiver slots |

The insertion happens at the four doors where a lowered value meets a declared
slot, and nowhere else: `lower_into_slot` (`let`, store, `return`, struct-literal
field), `coerce_call_args` (non-receiver arguments), `lower_enum_ctor` (payload
fields) and `check_contract_args` (trait-contract arguments, which hand their
slots to `coerce_call_args`). Without the read, a
call such as `self.dot(self)` would pass an address where the callee declares a
struct, and nothing downstream reconciles the two.

### Arrays

`Array → Array` is admitted in **`VariableInit` only** (`rules.rs::array_compatible_for_init`), on two conditions:

- **the two elements are identical.** An array is shared by pointer, so a wider element is a different GEP stride and indexing the slot reads out of bounds. Element *width* is not this rule's business — it is settled upstream, when the initialiser is lowered into the slot's element type, so `let a : i8[4] = i32[4](1)` is an `i8[4]` value by the time the rule sees it.
- **a `Dynamic` value needs a `Dynamic` slot, and two `Static` extents must be
  equal.** A `T[]` slot carries its extent in the `[ capacity | length ]` header
  its bounds check and `.length` read, so any static count may initialise one.
  The reverse is not the slot's to grant: a `T[]` value is a pointer to such a
  buffer, a `T[N]` slot is inline storage, and nothing coerces one into the
  other. Only a **binding** can be re-shaped — `promote_array_size` widens a
  declared `T[N]` binding that holds a dynamic buffer into `T[]`, and it runs
  before this rule, so a binding never presents the pair. A **place** keeps its
  storage: `self.m = new u8[128]` against an `m : u8[128]` field is E0001,
  and so is a struct-literal field of static extent. Two static extents have
  nothing to reconcile them either — the slot is sized by its annotation while
  the value keeps its own `[N x T]` — so `let a : i32[8] = i32[4](42)` is refused
  the same way, rather than reaching codegen as a store whose value and address
  have different types. A reassignment is answered by the same rule,
  `AssignContext::VariableInit` being the single init/reassign context.

"Any static count may initialise a `T[]` slot" is true of a **literal**, which the slot reshapes as it is lowered: a
`[a, b, c]` or a `T[N](v)` written into a `T[]` is built with the header. A `T[N]` *value* that already exists — a
local, a field — has no header to give, and a binding re-typed by its initialiser is the only slot that can take it.
Read into a **place** that holds a `T[]` (a field, an element, an enum payload, a `return`), it is refused before
this rule is asked, with E0001 and the way out in the hint (`[...value]`):
`coerce::into_slot::inline_array_meets_buffer_slot`
(`tests/samples/compile_fail/structs/fixed_array_into_a_dynamic_field.axle`).

### Dynamic-array decay (`as ptr`)

The only cast off a dynamic array is `array → ptr` (a `Reinterpret` to the buffer's user-data pointer), and it is always **`unsafe`-gated** (E0707 outside `unsafe`). Other casts are rejected:

- `array → array` (`i8[] as i32[]`, element-stride reinterpret) — rejected
- `array → i64` — rejected

`is_reinterpretable_ptr` deliberately excludes arrays so bounds checks cannot be silently defeated (see `expr::coerce::cast_classify::classify_cast`).

The `unsafe` gate in `type_ops::cast` keys on the raw `HirType::Ptr` shape. It fires when the cast's source **or** target is a `Ptr`:

- `ptr ↔ ptr`, `ptr ↔ i64`, `array → ptr` all require `unsafe`
- Managed `T*` (`HeapOwned` / `Shared`) and class up/downcasts carry no `Ptr` and stay safe

A reinterpret bridging `Nullable<T>` to another pointer shape sidesteps the `Ptr`-keyed gate; see [Limits / Uncabled](#limits--uncabled).

A nullable is pointer-shaped only when its payload is:
- **Reference payload** (a class, an exception, a trait object, `string`, an array, a heap wrapper): `null` takes a sentinel, so `Nullable<T>` is `T`.
- **Inline payload** (a scalar, a struct, an enum, a tuple, a static array, a function value): `Nullable<T>` is the tagged `{ i1 present, T }` pair, and any cast of that pair is an invalid cast (E0001).

The rule is `axle_hir::nullable::is_tagged`, the same one codegen types the nullable by. `expr::coerce::type_ops::cast` asks it with the program's type table before the user-pair classifier, so `Nullable<Entry> as ptr<Entry>` and `Nullable<Entry> as Entry` are both refused before codegen.

### Class hierarchy
- `Subclass → Superclass`: allowed (upcast)
- `Superclass → Subclass`: only where an `is` test has already proven the type in the enclosing block — `if (x is Child) { … }`. Inside that block the value is seen as the subclass, so `as Child` is an explicit, zero-cost narrowing rather than a runtime check; a downcast with no `is` proof is E0001 (`downcast_without_is_proof`), and codegen refuses a `Downcast` cast node outright.
- Traits: `Concrete → Trait` allowed if `: Trait` declared

### `Future<T>` payloads

`Future<A> → Future<B>` is admitted in the pointer-peeling contexts
(`VariableInit`, `CallArgument`, `Return`) when `A` and `B` are the same type
once a class's owning layer is taken off each (`rules.rs::class_owning_layer_peeled`):
`Future<Socket*>` and `Future<Socket>` are one type. A class written as a type
argument resolves to its owning pointer in a stdlib signature and to the bare
class in a program's annotation, so without the peel
`let f : Future<Socket> = srv.acceptAsync();` is refused with a type the
program never wrote. Nothing else is peeled: the payload is what `await` hands
back, so a payload of another width or a subclass stays refused.

### Generic instantiation
- `ArrayList<i32>` vs `ArrayList<i64>`: different `TypeId`, not assignable (invariance)
- `ArrayList<MyClass>` vs `ArrayList<i32>`: different `TypeId`, not assignable (invariance). Each concrete type-argument tuple monomorphises to its own cached instance (keyed on the argument tuple), so a user class never collapses to a shared dimension; there is no `_i64` dimension erasure (see [`../lowering/stdlib-class-synthesis.md`](../lowering/stdlib-class-synthesis.md)).

## Rules dispatch

`assignability/rules.rs` holds the main dispatcher.

### `void` per context

`Unit` is not a value, and each context says so its own way
(`rules.rs::unit_verdict`). The table is the whole policy:

| Context | `void` as source | `void` as target |
|---|---|---|
| `VariableInit` | **refused** — a `void` call initialises nothing | settled by the `from == to` fast path |
| `CallArgument`, `MatchArm` | absorbed | absorbed |
| `Return` | absorbed (a `void` fn's bare `return`) | refused, so `fn f(): void { return 42; }` is diagnosed |
| `TernaryBranch` | no absorb — each branch must be real | no absorb |

The `VariableInit` cell is `refused`, and `HirType::Error` cannot change that
at this row: an error type is absorbed unconditionally higher up, so a rule
that absorbed here would only ever let a genuine `void` through —
`let n : i32 = println("x")` would build, and `let s : string = println()`
would escape sema into a codegen internal error.

One site bypasses the table deliberately. `catch_expr::finalize_handler`
accepts a `void`-typed handler tail (`… catch e { exit(101); }`), which yields
no value at all: what makes such a handler well-formed is that it does not
return, so `__catch_tmp` is never read on that path — and to a type checker that
shape and an ill-formed one are identical. The question is settled at lowering
rather than left as an obligation on the author: `HirExpr::diverges` reads the
never-returns stamp that call lowering wrote from the one `axle_common::abi`
list that also stamps LLVM's `noreturn`, so `exit` is known here without a
termination analysis and without a second list to keep true. A `void` tail that is anything else earns `catch_expr_no_value`.

The handler's tail is lowered into the `__catch_tmp` slot (`block::convert_into_slot`, which
goes through `into_slot::lower_into_slot`), so a bare literal takes the guarded expression's
type like the initialiser of a `let` with that annotation. A tail of another type still reaches
`catch_expr_type_mismatch`.

## Numeric promotion

When a binary operator receives two different numeric types
(`i32 + i64`), `promote_numeric(a: &HirType, b: &HirType) ->
Option<HirType>` returns the common type. Same rules as widening:
take the wider. Returns `None` when neither operand is numeric (e.g.
`bool + i32` or `string + i32` — those go through dedicated paths
such as `StringifyAndConcat`).

The resolved common type is stamped on the binary node itself —
`HirArithBinary::unified_ty` and `HirCmpBinary::unified_ty` — so
codegen reads the field directly. Sema is the sole writer of the
promotion result; codegen's `expr::numeric::coerce_numeric` emits
`sext` / `zext` / `fpext` / `trunc` (and the float `sitofp` /
`fptrunc` cases) based solely on `unified_ty` vs the operand type,
never re-deriving the common type at emit time (CONV-001). It is a
pure transcriber of the sema decision — its tolerant pass-throughs
(a `null` / pointer value sitting in a numeric slot, a SIMD `Vec`
operand whose lanes already match, an `i1` widened with `zext` not
`sext`) carry no decision of their own.

## Where a slot's widening lives

A numeric value stored into a wider numeric slot — an annotated `let`, a
store, a struct literal's field — is a `Cast` in the HIR.
`hir_builder::expr::coerce::into_slot::lower_into_slot` wraps the value once it
is assignable under `VariableInit`, the context every storing caller checks
under, exactly as it wraps a value into a `T | null` slot. Call arguments are
cast by `wrap_implicit_widening` and returns by
`hir_passes::numeric::return_widening`, after their own checks.

The arms of an `if` expression and of a `match` are cast the same way, where
the expression is lowered: the then-arm gives a ternary its type and the
else-arm is brought to it; the first yielding arm gives a `match` its type and
every other yielding arm is brought to it.

At a `let`, a store and a struct literal's field, codegen stores the value it
is handed and widens nothing: a pass between lowering and emission sees the
conversion as a node it can fold through or reason about, and a value that
reaches the slot at another width is refused by the checked store instead of
being converted.

The join of a conditional is the boundary still reconciled at emission. A
ternary the source wrote has its arms cast, but several passes build a
conditional of their own (the opened `get(i) ?? d`, the safe-navigation
guard, the async normalisation, a prefetch guard, the Mersenne fold) with arms
at different widths, and `coerce_numeric` brings each arm to the node's type
from the two HIR types. It also remains for the operands of an operator, whose
common type is stamped on the node.

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — flow tracking for `T | null`
- [`bounds-analysis.md`](bounds-analysis.md) — ranges for checks
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — ownership rules on heap variants

## See also

- [`type-narrowing.md`](type-narrowing.md) — the flow facts that let a downcast or a nullable read pass
- [`nullable-narrowing.md`](nullable-narrowing.md) — flow tracking for `T | null`, the one direction refused here
- [`bounds-analysis.md`](bounds-analysis.md) — ranges for checks, and the narrowing-cast refusal that reads them
- [`traits-and-generics.md`](traits-and-generics.md) — trait and generic instantiation, which decide the class-base walker used in rules 6 and 7
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — ownership rules on heap variants
- [`../checks/unsafe-gate.md`](../checks/unsafe-gate.md) — the `unsafe` gate and the array-cast rules that complement the cast section
- [`../lowering/ast-to-hir-contract.md`](../lowering/ast-to-hir-contract.md) — the lowering guarantees the coercions above satisfy

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Reinterpret of `Nullable<T>` to another pointer shape | not gated: the unsafe gate keys on the raw `Ptr` shape, which a nullable does not carry | extend the `unsafe` gate in `type_ops::cast` to a nullable source |
