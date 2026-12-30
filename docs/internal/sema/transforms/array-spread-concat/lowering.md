# Lowering pipeline — forms, sema, analyses, codegen

A spread or a concatenation travels the whole compiler: the parser marks the
`...` element, sema builds one `ArrayConcat` node, the analyses pick its
allocation tier and its drop plan, and codegen emits the copy loop. This page
follows one literal through those stages.

```text
source            parser                  sema                           codegen
[a, ...b, c]  ─▶  ArrayInit              ─▶  ArrayConcat {             ─▶  aggregates::array::concat
                  [ a, Spread(b), c ]        segments: [One(a),             new_array_core(total)
                                              Spread(b), One(c)],           copy each segment, in order
                                              copy_inc, atomicity }
```

---

## Pipeline trace

| Stage | Crate | What changes |
|---|---|---|
| Lexer | `axle_lexer` | the `"..." => DotDotDot` row of `token.rs`; logos' longest match makes it win over `..=` and `..` |
| Parser | `axle_parser` | `parse_array_element` (`expressions/array_literal.rs`) wraps a `...` element in `ExpressionKind::Spread`; `expressions/prefix.rs` parses a misplaced one so sema can refuse it |
| AST | `axle_ast` | `ExpressionKind::Spread(Box<Expression>)` |
| AST to HIR | `axle_sema_lowering` | `HirExprKind::ArrayConcat { segments, strategy, copy_inc, atomicity }` and `HirArraySegment` (`axle_hir/src/expr/payloads/alloc.rs`) |
| Check | `axle_sema_lowering` | E0735, E0736, E0737 and E0001 are raised by `build_array_concat` and the spread routing |
| Analyse | `axle_sema_passes::hir_analyses::memory::alloc_routing` | `decide_array_concat` stamps `strategy` |
| Drop | `axle_sema_passes::hir_passes::memory::drop_insertion` | an `ArrayConcat` initialiser is an owned dynamic-array producer, filed against its binding |
| Codegen | `axle_codegen` | `axle_codegen_lowering/src/aggregates/array/concat.rs`, reached from the expression dispatcher |
| Runtime / ABI | none | reuses `mem::new_array_core` and `ARRAY_HEADER_SIZE` |
| Stdlib | none | a core-language feature |
| Samples | `tests/samples` | `compile_pass/arrays/` and `compile_fail/arrays/` (listed below) |

> No codegen case derives a fact from HIR shape. The allocation tier is
> `strategy`, the per-slot increment is `copy_inc`, and the element cleanup at
> teardown is the `ArrayElementCleanup` that `drop_insertion` classifies. All
> three are stamped before codegen runs.

---

## Forms — AST & HIR

### AST

```rust
// axle_ast::expression::ExpressionKind — a variant next to ArrayInit.
/// `...expr` — a spread element. Legal only as a direct child of an
/// array literal's element list; anywhere else sema rejects it (E0735).
Spread(Box<Expression>),
```

`ArrayInit(Vec<Expression>)` keeps its shape: a spread element is an element
whose `kind` is `Spread`.

The visitor walks the variant (`axle_ast/src/visitor/walk_expressions.rs`), and
`axle_fmt` renders the `...` prefix (`axle_fmt/src/lower/exprs/mod.rs`).

### HIR

```rust
// axle_hir::expr — the segment type and the node.
pub enum HirArraySegment {
    One(HirExpr),      // one element, typed as the array element type
    Spread(HirExpr),   // a T[] source (Static or Dynamic), copied slot by slot
}

// HirExprKind:
ArrayConcat {
    segments: Vec<HirArraySegment>,
    /// Alloc tier, finalised by `hir_analyses::alloc_routing::decide_array_concat`.
    strategy: HirAllocStrategy,
    /// `Some(class)` when the element type is `Shared<U>`: one `RefcountInc`
    /// per copied slot, balanced by the result array's per-slot `RefcountDec`.
    /// Stamped by the builder; codegen never peels the element type to re-derive it.
    copy_inc: Option<TypeId>,
    /// Atomic or plain shape of the per-slot increment, stamped by
    /// `hir_analyses::memory::thread_locality`.
    atomicity: RefcountAtomicity,
},
```

The node's `HirExpr.ty` is `Array { elem, size: Dynamic }`, so the element type
is recovered with `ty.array_element()`, as for `HeapArrayInit`. `HeapArrayInit`
(the dynamic literal with no spread) is unchanged. `ArrayConcat` covers only
literals with at least one spread, plus `+` and `.concat`.

Every exhaustive walker names the variant: `hir_dump` prints `concat[...]` with a `...` before each spread source, and the
loop-arena checker treats an arena-typed segment as an escape. The compiler
flags any walker that does not name the variant, which is the intended guard
(CONV-003, CONV-028).

---

## Sema lowering

### Array literal with spreads — `collections::array_init_with_target`

The literal lowerer in `hir_builder/expr/mem/collections.rs` works in two modes.

1. Each AST element is lowered. A `Spread(inner)` becomes a spread segment over
   `inner`; any other element becomes a `One` segment.
2. With **no** spread, one of the fixed shapes applies: `ArrayInit` for a
   static target, or `HeapArrayInit` for a dynamic one when the element is
   heapable and no element can unwind. Otherwise the literal takes the named
   buffer of the next section.
3. With **at least one** spread, the lowerer builds an `ArrayConcat` (always
   dynamic):
   - the element type `elem` is the first segment that has one: a `One`'s
     type, or the element of a spread source (`array_source_elem`, which
     accepts `T[]` and a `new T[n]` buffer, and refuses `ptr<T>` and `string`);
   - **homogeneity** (E0001, `array_heterogeneous`): a plain element must be
     assignable to `elem`, with numeric widening; a spread source must have
     **exactly** `elem` as its element type, because a bulk copy cannot widen
     per slot;
   - **operand kind** (E0736): a spread source must be an array;
   - **copy-ownership** (E0737): `copy_inc` is computed from `elem` (see
     [ownership.md](ownership.md));
   - the result is `Array { elem, Dynamic }`, with `strategy` at its default
     until `alloc_routing` finalises it.

The shared helper `build_array_concat` in `hir_builder/expr/mem/array_concat.rs`
runs the three checks and emits the node. The literal, `+` and `.concat` all
reach it.

### A dynamic literal whose element can leave early — `array_buf_binding`

`HeapArrayInit` allocates its headered buffer before it evaluates any element,
and the binding that owns the buffer is written only after all of them have
produced their values. If an element exits early, the buffer has no owner, and
the scope-exit release reads a local that holds nothing. The literal therefore
lowers to a named buffer whenever either holds:

- the element is not heapable (`is_heapable_elem`, `collections.rs`), or
- an element's **subtree** can unwind, by `axle_sema_facts::cfg::unwind::subtree_unwinds`.
  The subtree reading matters because `[1, xs[0] + boom(), 3]` raises under the
  element's root, which a reading of the element alone calls quiet.

The lowerer, `hir_builder/expr/mem/array_buf_binding.rs`, emits a block of this
shape, with the buffer named `__array_buf` from the moment it exists:

```text
{ let __array_buf : T[] = new T[N];
  __array_buf[0] = e0;  …  __array_buf[N-1] = e_{N-1};
  __array_buf }
```

The per-slot stores carry `HirLenSource::Const`, so their bounds checks are
elided. `drop_insertion` files the binding as an `ArrayBufferDrop`, so an exit
from any element runs the same release a `new T[n]` written by the author
would.

Both conditions are read off the elements and not off the literal's size, so an
all-constant literal keeps `HeapArrayInit` and the block copy it folds to
(`finish_array` in `collections.rs`).

### Element typing and storage of a literal

A declared element type decides how each element is lowered and where the
literal lives.

| Case | Decision | Why |
|---|---|---|
| A `...spread` element | The literal becomes an `ArrayConcat` | The length is only known at run time |
| `Trait[]` target | Each element is coerced into the trait slot (a class flows in, a struct / enum / primitive is boxed); the trait is the element type | A class, struct and enum mix has no common concrete type; a later `arr[i].m()` dispatches off the loaded object's `__type_id` |
| Any other declared type | Each element is lowered into it, through the door a scalar slot takes | A bare `0` in an `i64[]` is an `i64`; as an `i32` the per-slot store writes four bytes into an eight-byte slot |
| No declared type | The first element's type is the answer; the rest must be assignable, numeric widening allowed | An inferred type *is* the first element, so it is not checked against itself |

Storage for a literal aimed at a dynamic `T[]` is `finish_array`'s decision. The
headerless inline `ArrayInit` is the only shape a fixed slot can take: under a
dynamic slot's teardown it would double-free or read a bogus length. An empty
literal with no element type, or an errored one, stays inline: nothing to own.

| Element | Shape | Why |
|---|---|---|
| No per-slot cleanup, and none can unwind | `HeapArrayInit` | `HeapArrayInit` allocates before evaluating any element, so an early exit would leave the buffer anonymous and unreleasable |
| Owning, or one that may unwind | The named buffer of `array_buf_binding` | Binding first is the only shape for an owning element, and it serves a raising one |

Both conditions are read off the element, never the literal's size, so an
all-constant literal keeps `HeapArrayInit` and the block copy it folds to.
`Trait[]` boxes are conservatively leaked, independent of the array buffer,
which is why a trait object counts as having no per-slot cleanup.

### Concat `+` — `route_add`

`hir_builder/expr/binary/dispatch.rs::route_add` routes the operands of `+`:

```text
String operand present          → string_concat::concat_two
both operands are arrays         → build_array_concat([Spread(lhs), Spread(rhs)])
exactly one operand is an array  → E0736 on the non-array side
otherwise                        → arith::check
```

So `a + b` is `[ ...a, ...b ]`, with one code path and one set of ownership
rules.

### `.concat(other)` — array-method dispatch

`hir_builder/expr/dispatch/calls/method.rs` recognises `method == "concat"` on
an array receiver, beside the `length` → `ArrayLen` arm. It lowers the call to
`build_array_concat([Spread(recv), Spread(other)])`, the same node as `recv + other`.

### Spread outside a literal — E0735

`hir_builder/expr/mod.rs` (the generic expression lowerer) reaches an
`ExpressionKind::Spread` only when no consumer took it: the literal, `+` and
`.concat` each descend into their own operands before the generic path runs.
That path emits **E0735** through `SemanticError::spread_outside_array_literal`
and returns an error placeholder.

---

## Analyses — `strategy::decide_array_concat`

`decide_array_concat` in `hir_analyses/memory/alloc_routing/strategy.rs` returns
`HirAllocStrategy::LibcUnzeroed` unconditionally. A spread total is a runtime
value, so the huge tier, which needs a constant total, can never apply. The
libc-or-huge choice is made at run time inside `mem::new_array_core`, on the
same runtime-count path `new T[n]` takes, and the matching free reads the
capacity header, so it is tier-agnostic.

---

## Drop insertion

An `ArrayConcat` initialiser produces an owned dynamic array. The drop plan
for an array buffer is computed by `classify_array_buffer_init` in
`alloc_routing/release_plan.rs`, which the scope-exit pass reads. A concat result
is a header-bearing libc buffer, so its plan frees at `ptr - ARRAY_HEADER_SIZE`,
like `new T[n]`.

The element cleanup is the existing `FreeArray { element_cleanup }` (or
`DropArray`), classified from the element type:

- a `Shared<U>[]` result releases one `RefcountDec` per slot, which balances
  the copy-time increments;
- a borrowed `string[]` or scalar result is a bare buffer free.

The alias and reassignment guards of `drop_insertion` (`reclaim/reassign.rs`,
`Walker::defuse_realiased_assigns`) apply to the result without change. A concat result is always a fresh buffer,
so it always opens a new origin.

---

## Codegen — `aggregates::array::concat`

`axle_codegen_lowering/src/aggregates/array/concat.rs::array_concat` takes the segments, the
strategy, `copy_inc`, the atomicity and the array type, and reads each as a
stamped field:

```rust
pub(crate) fn array_concat(
    cg, segments: &[HirArraySegment], strategy: HirAllocStrategy,
    copy_inc: Option<TypeId>, atomicity: RefcountAtomicity, array_ty: &HirType,
) -> Result<Value, CodegenError>
```

The emission order is:

1. **Pre-evaluate** every operand once, left to right. A plain element becomes
   an SSA value. A spread source yields its user pointer and its runtime length,
   read once each.
2. **Total**: `total = Σ(1 per plain element) + Σ(length per spread)`.
3. **Allocate** one header-bearing heap buffer with `mem::new_array_core`,
   which emits no sign guard (a sum of lengths is never negative) and keeps the
   checked size arithmetic (`CountBound::Unproven`).
4. **Copy** each segment in order with a write cursor. Each copied slot is
   `RefcountInc`-ed when `copy_inc` is `Some`. The source slots are read with
   `PointerNullability::MaybeNull`, because a source buffer's capacity can be
   zeroed.
5. Return the user pointer past the header.

The per-slot increment reuses the existing refcount emitter, keyed on
`copy_inc`. No `__axle_*` symbol is added.

---

## Runtime / ABI

None. `ArrayConcat` reuses `mem::new_array_core` (allocation and the
`[ capacity | length ]` header), `axle_common::limits::ARRAY_HEADER_SIZE`, and
the tier-agnostic `FreeArray` path.

---

## Diagnostics

The three codes are declared with `def_error!` in
`crates/2-sema/axle_sema_core/src/error/msg/types.rs`. Each factory takes a real span.

| Code | Factory | Message and hint, as declared |
|---|---|---|
| E0735 | `spread_outside_array_literal(span)` | "`...` spreads an array only inside `[ … ]`"; hint: write `[...values]`, or drop the `...` to use the array itself |
| E0736 | `spread_operand_not_array(found, span)` | "Joining or spreading needs an array, but this value is `<found>`"; hint: use a `T[]`, or write `[value]` |
| E0737 | `array_copy_owned_element(elem, span)` | "Cannot copy `<elem>[]`: the copy and the original would both release the same elements"; hint: store `Shared<…>` elements |

E0001 (`array_heterogeneous`) is reused for an element-type mismatch.

---

## Tests & samples

### `tests/samples/compile_pass/arrays/`

- `spread_scalar.axle` — a spread between plain elements of `i32[]`, checked by indexed reads.
- `concat_plus.axle` — `a + b` and `a.concat(b)` produce equal contents.
- `spread_empty.axle` — `[ ...empty ]` yields a zero-length `T[]`.
- `spread_shared.axle` — a `Shared<Node>[]` spread, run under the compile-and-run corpus. The refcount balance is the assertion: a double free or a leak fails it.
- `spread_string_borrowed.axle` — a `string[]` spread; both arrays are freed without a double free of the shared payloads.
- `spread_rvalue_shared.axle` — spreads of call results returning `Shared<Node>[]`, run 100 times: each fresh source is freed once.
- `concat_chained_rvalue.axle` — a chained concat with a fresh inner operand frees the intermediate buffer.
- `concat_fresh_plain_shared_element_freed.axle` — a fresh plain `Shared` element is destructed exactly once.

### `tests/samples/compile_fail/arrays/`

- `spread_outside_literal.axle` → E0735.
- `spread_non_array.axle` (`[ ...5 ]`) → E0736.
- `concat_array_and_scalar.axle` (`arr + 1`) → E0736.
- `spread_owned_class.axle` → E0737.
- `spread_heterogeneous.axle` (`[ ...intArr, ...floatArr ]`) → E0001.

### Invariants

`crates/2-sema/axle_sema/tests/invariants.rs` locks two facts:

- `array_spread_lowers_to_dynamic_array_concat` — a spread literal lowers to exactly one `ArrayConcat` typed `Array { size: Dynamic }`.
- `array_concat_copy_inc_iff_shared_element` — `copy_inc` is `Some` **if and only if** the element type is `Shared<U>`. This is the single source of truth for the increment-to-decrement balance.

### Unit tests

| File | What it holds |
|---|---|
| `axle_codegen_lowering/src/aggregates/array/concat.rs` | the emitted IR: store order, spread loops, header length, the per-slot increment |
| `axle_sema_passes/src/hir_analyses/memory/thread_locality/stamp.rs` | the atomic or plain shape of `copy_inc` |

The sema routing and the rejections are held by the invariants and the
`compile_fail` samples above.

---

## Task breakdown

The pieces of the feature, in dependency order, with the place each one lives
and the guard that would catch its regression:

| Piece | Location | Guard |
|---|---|---|
| `...` token | `axle_lexer/src/token.rs` | lexer operator tests |
| `Spread` expression and parse | `axle_ast`, `axle_parser/src/expressions/array_literal.rs` | parser tests |
| `ArrayConcat` and `HirArraySegment` | `axle_hir/src/expr/payloads/alloc.rs` | exhaustive HIR walkers; `hir_dump` |
| Sema lowering and checks | `hir_builder/expr/mem/array_concat.rs`, `collections.rs`, `binary/dispatch.rs`, `dispatch/calls/method.rs` | the `compile_fail` samples; `invariants.rs` |
| Allocation tier | `hir_analyses/memory/alloc_routing/strategy.rs` | the alloc-routing tests |
| Drop plan | `alloc_routing/release_plan.rs::classify_array_buffer_init` | the run corpus |
| Codegen | `axle_codegen_lowering/src/aggregates/array/concat.rs` | the IR tests; the run corpus |
| Stamps | `copy_inc`, `atomicity` | `array_concat_copy_inc_iff_shared_element` |

---

## Risks & alternatives

Two risks shaped the design, and each is closed by a guard.

- **A runtime-sized total has no static size.** The tier is therefore fixed to
  the header-bearing libc path, and the libc-or-huge choice is made at run time
  by the `new T[n]` path. `decide_array_concat` states this.
- **The `Shared<U>` increment and decrement must balance.** A missed increment
  shows as a leak (memory growth), and a missed decrement as a double free. The
  `spread_shared.axle` run and the `copy_inc` invariant are the guards.

Two alternatives were rejected:

- **Extending `HeapArrayInit` to carry spreads.** Its codegen is a fixed count
  of scalar stores, while a spread needs a runtime sum and a copy loop. One
  variant would blur two codegen paths.
- **Lowering `+` and `.concat` separately from spreads.** `[ ...a, ...b ]`
  already expresses concatenation, so `+` and `.concat` desugar to it, with one
  set of ownership rules.

---

## See also

- [ownership.md](ownership.md) — element copy-ownership rules
- [semantics.md](semantics.md) — grammar, evaluation order, non-goals
- [`../../../concurrency/join-all.md`](../../../concurrency/join-all.md) — `Future::all` materialises their `Future<T>[]` buffer through `ArrayConcat`
- [`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md) — the dynamic-array header, free path and element-cleanup matrix
- [`../../analyses/lowering-stamps.md`](../../analyses/lowering-stamps.md) — the stamped-field discipline `copy_inc` and `strategy` follow
- [`../array-spread-concat.md`](../array-spread-concat.md) — parent index

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Spread or concat of an owned non-shared element | Rejected with E0737; a copy would give two owners of one object | `classify_copy_inc` in `expr/mem/array_concat.rs` |
| Trait-object element as a concat operand | Copied as a pointer with `copy_inc: None`; its box is leaked, not freed per slot | `is_heapable_elem` in `expr/mem/collections.rs`, and `ArrayElementCleanup::classify` |
| In-place `push` / `append` | Not built; `+` and `.concat()` are the only building operations | the array-method arm beside `concat` in `expr/dispatch/calls/method.rs` |
| Empty `[]` into a dynamic `Shared<U>[]` slot | Stays a static `ArrayInit` of length 0, with no header: the element is not heapable and there is nothing to bind | `finish_array` in `expr/mem/collections.rs` |
