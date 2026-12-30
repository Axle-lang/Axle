# Value gestures — lowering `copy a` and `own a`

**What.** How `copy a` and `own a` on a struct become HIR, how a call site's `mut` / `own` markers are judged,
and how sema finds the line that owes a gesture and did not write it.

**Why.** A struct that holds a resource has one owner, so a second name for it is either a duplicate or a
transfer, and the line has to say which ([`aggregates.md`](../../memory/ownership/aggregates.md)).

**How to read.** The picture first; then [marker rules](#a-call-site-grants-what-its-parameter-claims),
[copy bodies](#a-copy-body-is-written-late), [who owes a gesture](#which-reads-owe-a-gesture) and
[diagnostics](#diagnostics).

```
  during body lowering                            after each crate's declarations
  ─────────────────────                           (lowering/per_crate.rs)
  copy a / own a ─▶ call to a synthesised fn      value_gestures::settle
  whole read of a struct ─▶ noted          ──▶      ├─ write owed copy bodies
  mut a / own a marker  ─▶ noted by span            ├─ contract::settle_reads   ─▶ E0794
  argument list         ─▶ judged per parameter     └─ grants::settle_unreached ─▶ E0795
```

The module is `hir_builder::expr::mem::value_gestures`:

| File | Holds |
|---|---|
| `lower.rs` | the entry point for the two AST nodes (`ExpressionKind::Copy`, `ExpressionKind::Own`) |
| `functions.rs` | the per-struct functions, their registry (`ValueGestureFns`) and the step that writes a copy's body |
| `copy_shape.rs` | `CopyShape`: what duplicating a value of a given type takes, total over `HirType` |
| `copy_source.rs` | `CopySource`: the place a duplicate reads — the parameter, a field, an element, the payload behind a null test |
| `duplicate.rs` | `CopySource::duplicate`: the duplicate of one place, one method per `CopyShape` |
| `array_copy.rs` | the function that walks an array and duplicates each element |
| `contract.rs` | which reads owe a gesture, and the walk that holds each argument of a call to its parameter |
| `grants.rs` | `mut a` and `own a` over a value that is not a struct, and the verdict on what a call site wrote in front of an argument |

## No new HIR node

`copy a` and `own a` are calls.

Every pass after lowering already reads a call: its effects, escape, ownership flow and freshness. A dedicated
node would have to be taught to each of them, and the first pass to forget it would miscompile in silence.

| Gesture | Callee, as if written | What the existing passes conclude |
|---|---|---|
| `own a` | `fn (own value : S) : S { return value; }` | the flow lattice consumes `a` (E0501 on a later read), `moved_out` withholds its release, `returns_fresh` proves the result the caller's |
| `copy a` | `fn (value : S) : S { return S { … }; }` | the argument is lent, and the returned literal is storage the callee obtained, so the binding that receives it files its own release |

**One function of each kind per struct**, minted on first use and reused (`ValueGestureFns::copies`,
`::transfers`, keyed by `TypeId`). Their names come from `axle_hir_core::naming` (`value_copy_fn`,
`value_transfer_fn`) and contain a separator no source identifier can.

| Operand | Result |
|---|---|
| `copy` of a non-struct | E0795 |
| `own` of a struct that is not a whole binding (`own h.inner`) | E0795, and an error node of the operand's type so no cascade follows |
| `own` of an object, array or `Trait` | not a gesture but a [grant](#a-call-site-grants-what-its-parameter-claims) |

## A call site grants what its parameter claims

A parameter declares a right: nothing (it reads), `mut` (it writes the caller's value), `own` (it keeps it).

- The caller writes the same word in front of the argument, no more and no less.
- A marker is required only for a **place** the caller still holds (`HirExpr::is_held_place`, `held_place`): a local, a parameter,
  a field, an element.
- A temporary (`new Box(1)`, `make()`, a literal) needs none and is refused one.

| The parameter | `f(x)` | `f(mut x)` | `f(own x)` |
|---|---|---|---|
| reads (`p : T`) | accepted | E0795: nothing is written | E0795: the function does not keep it; `drop` the variable after the call to end its life |
| `mut p : T` | E0798: write `mut` | accepted | E0795 |
| `own p : T` | E0798: write `own` | E0795 | accepted |

The marker concerns a value that carries something to write or hand over:

| Marker | Asked of the argument's type | Source of the answer |
|---|---|---|
| `mut` | whatever a `mut` parameter may be declared with: not a number, `bool`, `char`, `string` or enum | `HirProgram::has_something_to_write`, shared with E0797 at `lower_param` |
| `own` | an object, a `T[]`, a `Trait`, or a nullable, tuple or `T[N]` of one; never a `Shared<T>` or a `Weak<T>`, which an `own` parameter takes one more reference of while the caller keeps its own | `HirProgram::hands_over_by_handle` |

Special cases:

| Case | Rule |
|---|---|
| a struct to an `own` parameter | `own a` is the transfer call, `copy a` is accepted |
| a struct holding a resource, to `own`, with neither | E0794, not E0798 |
| a plain-data struct to `own` | copied by the call, no marker owed |
| a number, `string`, enum | owes none; a marker on one is E0795 |
| a value typed by a generic parameter | owes none: the check leans to accepting what it cannot see |
| a receiver (`b.bump()`, `x.consume()`) | stays implicit; a `mut self` call on a value a `let` keeps is refused as a write into it (`refuse_write_into_a_held_value`) |
| a call through a function value or to a trait method | no contract to hold: neither required nor refused |

### Where it is decided

| Step | Where |
|---|---|
| parse `mut a` (`Token::Mut` in operand position) | `axle_parser::expressions::prefix`, `ExpressionKind::Mutable` |
| `mut a` and `own a` of a non-struct lower to the operand; the marker is noted by the operand's span | `grants::ArgumentGrant::admit`, from `lower::lower` and `lower::lower_mutable` |
| every argument list marks the markers it contains as reached | `Grants::reach_arguments`, from `signature::coerce_call_args` and `super_call::super_arg_check` |
| each argument of a declared callee is judged against its parameter | `contract::check_arguments`, `DeclaredParameter::judge` |
| a marker no argument list reached (`let d = own c;`) is E0795 | `grants::settle_unreached`, from `settle` |

No HIR node carries the marker. It changes nothing the callee's contract does not already say, and a marker in a
node is one more field every rebuilding pass would have to carry.

The note is keyed by the operand's span, which the coercion wrappers around an argument (a cast, the address read
of a struct, the box of a `Trait` slot) leave unchanged.

## A copy body is written late

A struct may be declared below the first `copy` of it: its `TypeId` exists, its fields do not.

1. `copy_fn` pushes a **shell** (signature, empty body) and records it in `unwritten_copies`.
2. `value_gestures::settle` (`lowering/per_crate.rs`, after `lower_declarations`) writes each body through
   `HirProgram::set_function`.
3. The body is one struct literal. Each field is a `CopySource` (the parameter, or a field of a place the walk is
   already inside), re-read as a fresh node each time so no two reads share a node id.
4. Each field is duplicated by its `CopyShape`:

| `CopyShape` | Field type | Emitted |
|---|---|---|
| `Bitwise` | a number, `bool`, `char`, an enum that owns nothing, a struct of plain data, a tuple or `T[N]` of those, a `Shared<T>` | a read of the field. For a `Shared<T>`, `refcount_balance` counts the literal's field |
| `DetachedString` | `string` | `__string_clone(field)` |
| `FlatArray` | `T[]` of numbers, of `Shared<T>` or of `string` | `ArrayConcat` over the one source: a fresh buffer |
| `ClonedObject(class)` | an object whose class declares a nullary `clone` answering the field's type | a method call, below |
| `FieldByField(struct)` | a struct holding any of the above | a nested literal, expanded in place |
| `ElementwiseArray` | `T[]` of structs holding storage, or of objects with a `clone()` | a call to the array's walk, below |
| `UnderNullTest` | `T \| null` over a `string`, an array or an object | `(field == null) ? null : <duplicate of the payload>`; the payload is read through a `NullableUnwrap` cast the test justifies |
| `Refused` | everything else | E0796 naming the field path (`inner.cells`, `[].name`) and its type, and a read of the field so the body still types |

`CopyShape::of` is exhaustive over `HirType` (CONV-003): a type added to the HIR needs a shape or a refusal before
the crate compiles. Refusal is the answer for anything not proven independent after the copy, since a wrong
`Bitwise` would give two values one buffer.

### An object is copied by its class

`CopyShape::of_object` grants `ClonedObject` when `HirProgram::resolve_class_method_fid(class, "clone")` finds a
method that takes only its receiver, is not static, and returns an object of that class (bare or as the owning
pointer, the forms a field and an array slot use).

The call is built by `calls::method::declared_call::call_with_no_argument`, through overload resolution and
`finish_method_call`. Visibility, signature check and dispatch are therefore those of a written
`h.cell.clone()`.

Whether the copy **owns** what `clone()` returned is not decided here. `drop_insertion` asks the ordinary
freshness question of the literal's field:

| `clone()` body | Outcome |
|---|---|
| returns `new Cell(…)` | proven to hand over: the copy releases it |
| returns `self` | proves nothing: the object is left unreleased rather than freed under the source |

### An array whose elements each need a duplicate

`array_copy::array_copy_fn` mints one function per element type and writes it in ordinary HIR:

```text
fn (source : T[]) : T[] {
    let copy = new T[source.length];
    let at = 0;
    while (at < source.length) { copy[at] = <duplicate of source[at]>; at = at + 1; }
    return copy;
}
```

The duplicate of `source[at]` is `CopySource::duplicate` again, over a `CopySource::Element`: a nested literal for
a struct, a `clone()` call for an object.

- A per-element copy folded into one node (a disposition on `ArrayConcat`) would be a call no effect, escape or
  reachability analysis sees. A loop of stores is read by each as the loop it is.
- The element proof finds the shape it already clears: a buffer allocated here, filled by statement-position
  stores of fresh values, returned whole.
- The caller's field is then proven to hand its result over, and the copy owns the array and every element.
- The function is registered before its body is built, so a struct holding an array of itself names the function
  being written instead of asking for it again.

### A `string[]` keeps its strings where they are

A plain `string[]` names its strings without owning them
([`dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md#how-a-string-owns-its-payloads)). Its copy is given a
buffer of its own and the same strings — exactly what `[...a]` builds — so a slot written through one struct does
not show through the other, and no string acquires a second releaser.

## Which reads owe a gesture

A struct **holds a resource** (`contract::holds_a_resource`) when a field at any depth is anything but plain
data: a dynamic array, an object, a `Shared<T>` or `Weak<T>`, a function value, a `Future`, a trait value, a
generic parameter, or an enum that owns something. A `string`, a pointer and a number are not resources.

A whole read of such a struct out of a place into a second place owes a gesture. The struct may be declared
further down, so the read is **noted** and judged later:

| Door | Notes a read for |
|---|---|
| `coerce::into_slot::lower_into_slot` | a `let`, a store into a binding, a field or an element, a member of a struct or array literal, an enum constructor's argument |
| `coerce::into_slot::lower_into_return_slot` | a `return` of anything but a local or a parameter, which die with the frame |
| `mem::collections` (tuple literal) | each member of a tuple |
| `ctrl::catch_expr` | the guarded expression of an inline `catch`, stored in a name the lowering makes |
| `contract::check_arguments`, from the call and constructor signature checks | an argument bound to an `own` parameter |

`note_whole_read` looks through what yields one of several values: each arm of `c ? a : b`, `match`, `??`, and the
tail of a value block. A block that only fills the name it yields (`HirBlock::name_it_only_fills`, the shape of an
inline `catch`) notes nothing: the name ends with the block, and each store into it was asked. A value built where it stands (a literal, a call result, a `copy`, an `own`) has one name
and is not noted.

`settle` then calls `contract::settle_reads`: each noted read whose struct holds a resource is E0794, "write
`copy a` or `own a`". Judging at one point makes the answer independent of declaration order.

Struct arguments are checked in both directions, against the parameter the callee declares:

| The parameter | The argument | Verdict |
|---|---|---|
| plain (lent) | a bare place | accepted: nothing is copied or kept |
| plain (lent) | `copy a` or `own a` | E0795: the function does not keep the struct, so the gesture has nothing to say |
| `mut` | `copy a` or `own a` | E0795: the function writes the caller's struct, which is granted with `mut` |
| `own` | a bare place | noted, E0794 at settle |
| `own` | `copy a` or `own a` | accepted |

The same walk holds every other argument to the grant table above.

## What is never asked

Only reads the author wrote pass through these doors. A body the compiler builds lowers no AST there:

- the element binding of a `for … of`, which is read-only (E0004 on a write);
- an instantiated generic body, written over `T`.

Neither is unsound for it.

**The release side does not trust the language rule.** `drop_insertion::fields::whole_values` asks of every
expression that lays a struct out where its value came from. A second name this rule never asked about still
disqualifies the release it would have made unsafe
([`aggregates.md`](../../memory/ownership/aggregates.md#what-a-field-store-releases)).

**A stdlib collection**, whose body could be asked nothing, refuses a struct holding a resource as its element
(E0604, `stdlib_class::instantiate::bounds`). The struct may not be lowered yet at instantiation, so it is
recorded and `bounds::settle_awaited_elements` judges it after the crate's declarations.

## Diagnostics

| Code | Raised by | Says |
|---|---|---|
| E0794 | `contract::settle_reads` | this line leaves two values naming one buffer: write `copy` or `own` |
| E0795 | `lower::lower`, `grants::ArgumentGrant::admit`, `DeclaredParameter::judge`, `grants::settle_unreached` | the gesture is on a value it has nothing to say about, `own` of a struct is on a field or an element, a marker is over a temporary or outside a call, or the parameter does not claim what was written |
| E0798 | `DeclaredParameter::judge` | a place is given to a `mut` or `own` parameter without the word |
| E0796 | `CopySource::refused`, from `CopySource::duplicate` | a field has no duplicate; the message names the field and its type, the hint names `clone()` |
| E0501 | the ownership flow walker | a binding read after `own` |

Guard: `crates/2-sema/axle_sema/tests/pipeline/value_gestures.rs`;
`tests/samples/compile_fail/ownership/own_parameter_given_a_bare_place.axle`,
`own_of_an_object_outside_a_call.axle`, `grant_written_over_a_temporary.axle`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `copy` of a function value or a `Weak<T>` | Refused, E0796 | a shape per type in `CopyShape` |
| `copy` of a nullable struct | Refused, E0796: its nullable form is a tagged value whose teardown nothing runs | the tagged slot's teardown, then `UnderNullTest` over a struct payload |
| `copy` of an array of arrays | Refused, E0796 | `ElementwiseArray` over an element that is itself a walk |
| `copy` of an array or a class object | Not accepted: `copy` takes a struct; a class says how it is duplicated with `clone()` | `lower::struct_of`, once the aggregate rule covers those types |
| A call through a function value or to a trait method | Not checked: no declared parameter to hold the call site to | the callee's signature, once a function type carries ownership |
| A `clone` declared with an overload that takes arguments first | The name-only resolution may find that one, and the field is refused | overload-aware resolution in `CopyShape::of_object` |

## See also

- [`../../memory/ownership/aggregates.md`](../../memory/ownership/aggregates.md) — the rule itself, and who releases what
- [`../transforms/drop-insertion/elements.md`](../transforms/drop-insertion/elements.md) — an array of structs
- [`../typing/traits-and-generics/dispatch.md`](../typing/traits-and-generics/dispatch.md) — `@derive(Clone)`
- [`../../errors/codes/ownership-and-bounds.md`](../../errors/codes/ownership-and-bounds.md) — E0794 to E0798
