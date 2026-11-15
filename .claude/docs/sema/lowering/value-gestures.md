# Value gestures — lowering `copy a` and `own a`

**What.** How the two written gestures on a struct become HIR, and how sema finds the line that owes one and did
not write it. **Why.** A struct that holds a resource has one owner, so a second name for it is either a duplicate
or a transfer, and the line has to say which
([`aggregates.md`](../../memory/ownership/aggregates.md)). **How.** Each gesture lowers to a call to a function
synthesised for the struct, and every whole read of a struct is noted where it is lowered and judged once the
crate's declarations are known.

The module is `hir_builder::expr::mem::value_gestures`:

| File | Holds |
|---|---|
| `lower.rs` | the entry point for the two AST nodes (`ExpressionKind::Copy`, `ExpressionKind::Own`) |
| `functions.rs` | the per-struct functions, their registry (`ValueGestureFns`) and the step that writes a copy's body |
| `copy_shape.rs` | `CopyShape`: what duplicating a value of a given type takes, total over `HirType` |
| `copy_source.rs` | `CopySource`: the place a duplicate reads — the parameter, a field, an element, the payload behind a null test |
| `duplicate.rs` | `CopySource::duplicate`: the duplicate of one place, one method per `CopyShape` |
| `array_copy.rs` | the function that walks an array and duplicates each element |
| `contract.rs` | which reads owe a gesture, and which arguments must or must not carry one |

## No new HIR node

`copy a` and `own a` are calls. Every pass after lowering already reads a call — its effects, its escape, its
ownership flow, its freshness — so a dedicated node would have to be taught to each of them, and the first pass to
forget it would miscompile in silence.

| Gesture | Callee, as if written | What the existing passes conclude |
|---|---|---|
| `own a` | `fn (own value : S) : S { return value; }` | the flow lattice consumes `a` (E0501 on a later read), `moved_out` withholds its release, `returns_fresh` proves the result the caller's |
| `copy a` | `fn (value : S) : S { return S { … }; }` | the argument is lent, and the returned literal is storage the callee obtained, so the binding that receives it files its own release |

One function of each kind exists per struct, minted on first use and reused (`ValueGestureFns::copies`,
`::transfers`, keyed by `TypeId`). Their names come from `axle_hir::naming` (`value_copy_fn`, `value_transfer_fn`)
and contain a separator no source identifier can.

The operand of either gesture must be a struct value (E0795 on anything else). `own` additionally needs a binding —
a local or a parameter — because only a binding can be dead afterwards; `own h.inner` is E0795 and lowers to an
error node of the operand's type, so the one diagnostic is not followed by a cascade.

## A copy body is written late

A struct may be declared below the first `copy` of it. At that point its `TypeId` exists and its fields do not, so
`copy_fn` pushes a **shell** — the signature, an empty body — and records it in `unwritten_copies`.
`value_gestures::settle`, called from the lowering pipeline once `lower_declarations` has run, writes each body
through `HirProgram::set_function`.

The body is one struct literal. Each field is a `CopySource` (the parameter, or a field of a place the walk is
already inside), re-read as a fresh node every time it is needed so no two reads share a node id, and duplicated by
its `CopyShape`:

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

`CopyShape::of` is exhaustive over `HirType` (CONV-003): a type added to the HIR has to be given a shape or a
refusal before the crate compiles. A refusal is the answer for whatever cannot be proven independent after the
copy, since a wrong `Bitwise` would give two values one buffer.

### An object is copied by its class

`CopyShape::of_object` grants `ClonedObject` when `HirProgram::resolve_class_method_fid(class, "clone")` finds a
method that takes only its receiver, is not static, and returns an object of that class (spelled bare or as the
owning pointer, the two forms a field and an array slot use). The call itself
is built by `calls::method::declared_call::call_with_no_argument`, which resolves the overload and goes through
`finish_method_call` — the tail every written `receiver.method()` goes through. The visibility rung, the signature
check and the dispatch are therefore the ones the author would get by writing `h.cell.clone()`; nothing about a
compiler-written call is special.

Whether the copy *owns* what `clone()` returned is not decided here. It is the ordinary freshness question, asked
by `drop_insertion` of the literal's field: a `clone()` whose body returns `new Cell(…)` is proven to hand its
result over, and the copy releases it; one that returns `self` proves nothing, and the copy's object is left
unreleased rather than freed under the source.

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

The duplicate of `source[at]` is `CopySource::duplicate` again, over a `CopySource::Element`: a nested literal for a struct,
a `clone()` call for an object. A per-element copy folded into one node — a disposition on `ArrayConcat`, say —
would be a call no effect, escape or reachability analysis sees. Written as a loop of stores, each of them reads it
as the loop it is, and the element proof finds exactly the shape it already clears: a buffer allocated here, filled
by statement-position stores of fresh values, returned whole. The caller's field is then a call proven to hand its
result over, and the copy owns the array and every element in it.

The function is registered before its body is built, so a struct holding an array of itself names the function
being written instead of asking for it again.

### A `string[]` keeps its strings where they are

A plain `string[]` names its strings without owning them
([`dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md#how-a-string-owns-its-payloads)). Its copy is given a
buffer of its own and the same strings — exactly what `[...a]` builds — so a slot written through one struct does
not show through the other, and no string acquires a second releaser.

## Which reads owe a gesture

A struct **holds a resource** when one of its fields, at any depth, is an array, an object or a `Shared<T>`
(`contract::holds_a_resource`). A whole read of such a struct out of a place, into a second place, owes a gesture.

That fact is not known when the read is lowered — the struct may be declared further down — so the read is
**noted** and judged later:

| Door | Notes a read for |
|---|---|
| `coerce::into_slot::lower_into_slot` | a `let`, a store into a binding, a field or an element, a member of a struct or array literal, an enum constructor's argument |
| `coerce::into_slot::lower_into_return_slot` | a `return` of anything but a local or a parameter, which die with the frame |
| `mem::collections` (tuple literal) | each member of a tuple |
| `contract::check_arguments`, from the call and constructor signature checks | an argument bound to an `own` parameter |

`note_whole_read` looks through what yields one of several values: each arm of `c ? a : b`, of `match`, of `??`,
and the tail of a value block. A value built where it stands — a literal, a call result, a `copy`, an `own` — has
one name and is not noted.

`settle` then calls `contract::settle_reads`: each noted read whose struct turns out to hold a resource is E0794,
"write `copy a` or `own a`". Judging at one point is what makes the answer independent of declaration order.

Arguments are checked in both directions, against the parameter the callee declares:

| The parameter | The argument | Verdict |
|---|---|---|
| plain (lent) | a bare place | accepted: nothing is copied or kept |
| plain (lent) | `copy a` or `own a` | E0795: the function does not keep the struct, so the gesture has nothing to say |
| `own` | a bare place | noted, E0794 at settle |
| `own` | `copy a` or `own a` | accepted |

## What is never asked

Only reads the author wrote pass through these doors. A body the compiler builds lowers no AST there:

- the element binding of a `for … of`, which is read-only (E0004 on a write);
- an instantiated generic body, written over `T`.

Neither is unsound for it. The release side does not trust the language rule: `drop_insertion::fields::whole_values`
asks every expression that lays a struct out where its value came from, and a second name the rule never asked
about still disqualifies the release it would have made unsafe
([`aggregates.md`](../../memory/ownership/aggregates.md#what-a-field-store-releases)). A stdlib collection, whose
body could be asked nothing at all, refuses a struct that holds a resource as its element (E0604,
`stdlib_class::instantiate::bounds`). The struct's fields are read when the collection is instantiated, which
may be before the struct's declaration is lowered. That instantiation is then recorded, and
`bounds::settle_awaited_elements` judges it once the crate's declarations are lowered, so the refusal does not
depend on the order of the declarations.

## Diagnostics

| Code | Raised by | Says |
|---|---|---|
| E0794 | `contract::settle_reads` | this line leaves two values naming one buffer: write `copy` or `own` |
| E0795 | `lower::lower`, `contract::check_arguments` | the gesture is on a value that is not a struct, `own` is on a field or an element, or the parameter only reads |
| E0796 | `CopySource::refused`, from `CopySource::duplicate` | a field has no duplicate; the message names the field and its type, the hint names `clone()` |
| E0501 | the ownership flow walker | a binding read after `own` |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `copy` of a function value or a `Weak<T>` | Refused, E0796 | a shape per type in `CopyShape` |
| `copy` of a nullable struct | Refused, E0796: its nullable form is a tagged value whose teardown nothing runs | the tagged slot's teardown, then `UnderNullTest` over a struct payload |
| `copy` of an array of arrays | Refused, E0796 | `ElementwiseArray` over an element that is itself a walk |
| `copy` and `own` on an array or a class object | Not accepted: the gestures take a struct | `lower::struct_of`, once the aggregate rule covers those types |
| A `clone` declared with an overload that takes arguments first | The name-only resolution may find that one, and the field is refused | overload-aware resolution in `CopyShape::of_object` |

## See also

- [`../../memory/ownership/aggregates.md`](../../memory/ownership/aggregates.md) — the rule itself, and who releases what
- [`../transforms/drop-insertion/elements.md`](../transforms/drop-insertion/elements.md) — an array of structs
- [`../typing/traits-and-generics/dispatch.md`](../typing/traits-and-generics/dispatch.md) — `@derive(Clone)`
- [`../../errors/codes/ownership-and-bounds.md`](../../errors/codes/ownership-and-bounds.md) — E0794 to E0796
