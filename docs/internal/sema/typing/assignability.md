# Assignability — coercion + numeric promotion

`crates/2-sema/axle_sema_core/src/assignability/` — rules for deciding whether `T` is assignable to `U`, and what coercion to apply.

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

Two consequences to keep in mind when reading a row below. Rule 8 is where the
context enters: pointer peeling is a property of the three storage contexts
(`VariableInit`, `CallArgument`, `Return`), not of every flow. Rule 5 is where the
numeric policy enters: it reads `HirType::conversion` and takes no context, so no
context can accept a lossy conversion.

## Coercion categories

### Identity
`T → T`: trivial, no coercion emitted.

### Numeric conversion

One matrix decides, in every context: `HirType::conversion(&self, to)`
(`crates/0-base/axle_hir_core/src/ty/numeric/conversion.rs`) answers `Lossless`, `Narrowing`
or `Refused`, and `numeric_assignable` accepts exactly `Lossless`. The `as`
classifier and the checked conversions read the same matrix, so assignability and
the cast kinds cannot disagree about whether `u32` fits `i64`.

| pair | verdict |
|---|---|
| integer → integer | `Lossless` when the target's window holds the source's (`IntKind::fits_in`): same-sign widening, and an unsigned into a wider signed (`u8 → i16`, `u32 → i64`) |
| integer → float | `Lossless` when the float's significand holds every integer of the source (24 bits for `f32`, 53 for `f64`): `i32 → f64`, `i16 → f32`, `u32 → f64` |
| `f32 → f64` | `Lossless` |
| anything else numeric (a narrowing, an equal-width sign change, an integer a float would round, a float into an integer, `f64 → f32`) | `Narrowing` |
| a pair with a non-number side | `Refused` |

Only `is_integer()` / `is_float()` types participate; `bool` and `char` are **not**
numeric here, so `char → i32` is an explicit `as` (or `c.code`), never implicit.

A lossy conversion is refused in every context — `VariableInit`, `CallArgument`,
`Return`, `TernaryBranch`, `MatchArm` — so `g(3.9)` into an `i32` parameter,
`return big;` from an `i32` function and `f(someI64)` into an `i32` slot are all
E0001, and the site writes `as`, `T::clamp`, `T::from` or `T::exact`
([`../../language/types.md`](../../language/types.md#numeric-conversions-as)).

An accepted conversion is materialised by `HirExpr::widen_into`, which asks
`CastKind::between` for the kind and leaves the signedness to the stamp: the cast
reads the **source** type's signedness (`zext` from `u32`, `sext` from `i32`;
`sitofp` against `uitofp`), because an LLVM integer carries no signedness —
`4000000000` and `-294967296` are the same bits.

**Branch joins.** A ternary's two branches and a `match`'s arms meet on
`HirType::join_lossless`: the type one side reaches losslessly from the other (the
wider of the pair), so `c ? 1 : x` with `x : i64` is an `i64` and a later arm wider
than the first widens the whole match. A pair with no lossless join (`i32` and
`u32`) is refused. Every arm is then brought to the join by an explicit cast in
the tree. A `??` fallback is the same: a literal takes the payload's type, and a
narrower value is widened to it.

**Binary operators** keep the signedness mix refused (E0037): a comparison or an
arithmetic operation has no slot to take its type from, and `HirType::join_numeric` does
not pick a reading for it.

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
| Integer literal beside a typed operand of a comparison (`a < 100` on an `i8`) | Typed as the operand when it fits, signed or not (`binary::adopt_comparison_literal_types`); arithmetic adopts only an unsigned counterpart, because `a + 100` on an `i8` is computed in `i32` | The comparison runs widened, and every later pass meets two lane types in one operation |
| Float literal beside an `f32` operand of a comparison | Retyped to `f32` only when the `f32` holds it exactly (`HirExpr::is_exact_in_single_precision`): `x <= 0.1` compared in `f64` is another question than in `f32`, so a literal that rounds keeps its width | The comparison widens to `f64` and a vector select over it mixes lanes |
| Literal count of a shift (`x << 3`) | Typed as the shifted value once `shift_count::confine` has held it inside the width, which every integer type holds | The count is an `i32` beside a narrower or unsigned lane |
| A constant converted to a float (`2.0 as f32`, `3 as f32`) | A float literal of the target's width, rounded to single precision for `f32`; an integer a float holds exactly only (`HirExpr::literal_converted_to_float`, folded by `const_fold` once the widths are settled) | The conversion stays a node over a literal, and a pass that reads constants meets an operation |
| Fill of `T[N](v)` | Typed by the element the slot holds | `-5` stays an `i32` in an `i64[N]` and the buffer gets the wrong stride |
| Array literal into a dynamic `T[]` | Carries the capacity-and-length header | The slot's free and bounds check read a header that is not there |
| Array literal into `Trait[]` | The element type is threaded in | The literal infers its first element's type and refuses the mix |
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

`is_reinterpretable_ptr` deliberately excludes arrays so bounds checks cannot be silently defeated (see `CastKind::between`).

The `unsafe` gate in `type_ops::cast` keys on the raw `HirType::Ptr` shape. It fires when the cast's source **or** target is a `Ptr`:

- `ptr ↔ ptr`, `ptr ↔ i64`, `array → ptr` all require `unsafe`
- Managed `T*` (`HeapOwned` / `Shared`) and class up/downcasts carry no `Ptr` and stay safe

A reinterpret bridging `Nullable<T>` to another pointer shape sidesteps the `Ptr`-keyed gate; see [Limits / Uncabled](#limits--uncabled).

A nullable is pointer-shaped only when its payload is:
- **Reference payload** (a class, an exception, a trait object, `string`, an array, a heap wrapper): `null` takes a sentinel, so `Nullable<T>` is `T`.
- **Inline payload** (a scalar, a struct, an enum, a tuple, a static array, a function value): `Nullable<T>` is the tagged `{ i1 present, T }` pair, and any cast of that pair is an invalid cast (E0001).

The rule is `axle_hir_core::ty::nullable::is_tagged`, the same one codegen types the nullable by. `expr::coerce::type_ops::cast` asks it with the program's type table before the user-pair classifier, so `Nullable<Entry> as ptr<Entry>` and `Nullable<Entry> as Entry` are both refused before codegen.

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
`let f : Future<Socket> = spawn acceptFrom(srv);` is refused with a type the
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
| `VariableInit` | **refused** — a `void` call initialises nothing | settled by the `from == to` fast path |
| `CallArgument` | **refused** — `takes(touch())` | refused |
| `MatchArm`, the question an array element and an equality operand ask | **refused** — `[1, touch()]`, `touch() == 3` | refused |
| `Return` | **refused** — `return f();` with a `void` `f` hands back no value (`void` to `void` passes the `from == to` fast path) | refused, so `fn f(): void { return 42; }` is diagnosed |
| `TernaryBranch` | no absorb — each branch must be real | no absorb |

A `match` whose arms are `void` never asks it: the whole `match` is `void`, a
statement, and the slot it is stored in refuses it.

The source column is `refused`, and `HirType::Error` cannot change that: an error
type is absorbed unconditionally higher up, so a rule that absorbed here would only ever let a genuine `void` through —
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
(`i32 + i64`), `HirType::promote_numeric` returns the common type: the
wider of the two, any float being wider than any integer. It returns
`None` when either operand is not numeric (e.g.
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
cast by `HirExpr::widen_into` and returns by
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
guard, the await normalisation, a prefetch guard, the Mersenne fold) with arms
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
