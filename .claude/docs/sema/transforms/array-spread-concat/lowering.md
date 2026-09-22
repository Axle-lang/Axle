# Lowering pipeline — forms, sema, analyses, codegen

---

## Pipeline trace

| Étage | Crate | Ce qui change |
|---|---|---|
| Lexer | `axle_lexer` | new `#[token("...")] DotDotDot` (+ `token_display`) |
| Parser | `axle_parser` | `parse_array_literal` wraps a `...`-prefixed element in `ExpressionKind::Spread`; `+`/`.concat` unchanged (existing binary / method-call) |
| AST | `axle_ast` | new `ExpressionKind::Spread(Box<Expression>)` (+ visitor walk, + `axle_fmt` lowering) |
| AST→HIR | `axle_sema` | new `HirExprKind::ArrayConcat { segments, strategy, copy_inc }` + `HirArraySegment`; `collections::array_init_with_target` routes spreads; `route_add` / array-method dispatch route concat |
| Check | `axle_sema` | E0735 (spread outside literal), E0736 (operand not an array), E0737 (non-copyable owned element); E0001 reused (element heterogeneity) |
| Analyse | `axle_sema::hir_analyses::alloc_routing` | `decide_array_concat` stamps `strategy` (header-bearing heap; tier is runtime for a spread) |
| Drop | `axle_sema::hir_passes::drop_insertion` | recognise `ArrayConcat` as an owned dynamic-array producer → file its release against the backing, freed once via `FreeArray`/`DropArray` |
| Codegen | `axle_codegen` | new `aggregates::array::concat` lowerer, reads `copy_inc`; dispatcher arm |
| Runtime/ABI | — | none (reuses `mem::malloc_array_core` + `ARRAY_HEADER_SIZE`, `axle_common::abi`) |
| Stdlib | — | none (core-language feature) |
| Samples | `tests/samples` | `compile_pass` + `compile_fail` |

> No codegen case derives a fact from HIR shape: the alloc tier is
> `strategy`, the per-element copy-inc is `copy_inc`, the element cleanup at
> teardown is `drop_insertion`'s existing `ArrayElementCleanup` — all stamped.

---

## Forms — AST & HIR

### AST

```rust
// axle_ast::ExpressionKind — new variant, next to ArrayInit.
/// `...expr` — a spread element. Only legal as a direct child of an
/// array literal's element list; anywhere else sema rejects it (E0735).
Spread(Box<Expression>),
```

`ArrayInit(Vec<Expression>)` is **unchanged**: a spread element is simply an
element whose `kind` is `Spread`. Add a `Spread` arm to
`axle_ast::visitor::walk_expressions` and to `axle_fmt`'s expression lowering
(render `...` + inner).

### HIR

```rust
// axle_hir::expr — new variant + payload.

/// A segment of an `ArrayConcat`: one plain element, or a spread whose
/// source array's elements are all copied in.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirArraySegment {
    One(HirExpr),      // a single element, type = the array element type
    Spread(HirExpr),   // a `T[]` source (Static or Dynamic), copied elementwise
}

// HirExprKind:
/// `[a, ...b, c]` / `a + b` / `a.concat(b)` — build a fresh runtime-sized
/// heap `T[]` (Array { size: Dynamic }) by concatenating segments. Total
/// length is computed at run time (each Spread contributes its source's
/// header length). Codegen allocates via `mem::malloc_array_core` (the same
/// header-bearing path as `malloc<T>(n)`), copies each segment in order, and
/// returns the user pointer past the header. Freed once at scope exit by
/// `drop_insertion` (element cleanup classified off the element type).
ArrayConcat {
    segments: Vec<HirArraySegment>,
    /// Alloc tier, finalised by `hir_analyses::alloc_routing::decide_array_concat`.
    /// Always a header-bearing heap tier; the libc-vs-huge choice is a runtime
    /// decision inside `malloc_array_core` (total size is not a compile-time
    /// constant when a spread is present).
    strategy: crate::HirAllocStrategy,
    /// `Some(class)` when the element type is `Shared<U>` (U = User(class)):
    /// codegen emits one `RefcountInc(class)` per copied slot (co-own),
    /// balanced by the result array's per-element `RefcountDec` at teardown.
    /// `None` for scalar / borrowed `string` / trait-object elements
    /// (plain copy). Stamped by `hir_builder` — codegen never peels the
    /// element type to re-derive it (CONV-001).
    copy_inc: Option<TypeId>,
    /// Atomic vs. plain shape of the per-slot `copy_inc` increment,
    /// stamped by `hir_analyses::thread_locality` (same fact as
    /// `RefcountInc`'s atomicity), so the co-owning inc and the balancing
    /// per-element `RefcountDec` at teardown always agree.
    atomicity: RefcountAtomicity,
},
```

The node's `HirExpr.ty` is `Array { elem, size: ArraySize::Dynamic }`, so the
element type is recovered via `ty.array_element()` exactly like
`HeapArrayInit`. `HeapArrayInit` (the no-spread dynamic literal) is **kept
unchanged**; `ArrayConcat` handles only literals that contain ≥1 spread, plus
`+` / `.concat`.

Exhaustiveness fallout (CONV-003 / CONV-028): the new variant must be added to
`HirVisit`/`HirVisitMut` (walk each segment's `HirExpr`), the `pretty`/`hir_dump`
expression printer, and every enumerated `match &kind` in sema
(`async_check`, `definite_assignment`, ownership-flow `walk/expr.rs`, …). The
compiler flags each site until handled — that is the intended guard.

---

## Sema lowering

### Array literal with spreads — `collections::array_init_with_target`

Extend the existing lowerer (`hir_builder/expr/mem/collections.rs`):

1. Lower each AST element. Detect `ExpressionKind::Spread(inner)` → a spread
   segment (lower `inner`); otherwise a plain segment.
2. If **no** element is a spread → one of the fixed shapes below: `ArrayInit`
   static, or `HeapArrayInit` when the target is dynamic, the element is
   heapable and no element's subtree can unwind. Failing either of the last
   two, the literal takes the named buffer of the next section instead.
3. If **any** element is a spread → build an `ArrayConcat` (always dynamic):
   - Determine the element type `elem`: the first *concrete* segment's element
     type — a `One`'s `ty`, or a `Spread`'s source element type
     (`source.ty.array_element()`).
   - **Homogeneity** (reuse **E0001** `array_heterogeneous`): every other
     `One.ty` and every spread source's element type must be assignable to
     `elem` (numeric widening allowed).
   - **Spread operand kind** (**E0736**): each spread source's type must be
     `Array { .. }` (Static or Dynamic). Otherwise E0736 (`...x` where `x` is
     not an array).
   - **Copy-ownership** — compute `copy_inc` from `elem` (see [ownership.md](ownership.md)).
   - Result type `Array { elem, Dynamic }`; `strategy =
     HirAllocStrategy::default()` (finalised by `alloc_routing`).

### A dynamic literal whose element can leave early — `array_buf_binding`

`HeapArrayInit` allocates its headered buffer **before** it evaluates any
element, and the binding that owns it is written only once all of them have
produced their values. On an exit taken from inside an element the buffer has
no owner at all, and the slot's scope-exit release (`FreeArray` / `DropArray`)
reads a local that holds nothing. The literal therefore lowers to a named
buffer whenever

- the element is not heapable (`is_heapable_elem`), or
- an element's **subtree** can unwind —
  `axle_hir_facts::cfg::unwind::subtree_unwinds`, the deep reading of the
  predicate whose top-level form decides which nodes carry a replay list.

The second is the one with a shape to it: `[1, xs[0] + boom(), 3]` has its
raising site under the element's root, which a reading of the element alone
calls quiet.

The lowerer (`hir_builder/expr/mem/array_buf_binding.rs`) emits
`{ let __array_buf : T[] = malloc<T>(N); __array_buf[i] = e_i; __array_buf }`
— the same buffer, named from the moment it exists. Nothing changes for the
reader: a fresh local, per-slot `Assign(Index)` with the bounds check elided
against `HirLenSource::Const`, and the slot's value as the result. What it buys
is that the kernel's cleanup ledger already accounts the buffer —
`drop_insertion` files the binding as `ArrayBufferDrop`, so its exit appears in
the replay list of every raising site in scope, the element's own included,
exactly as it does for a `malloc<T>(n)` the author wrote. Nothing in codegen
learns about the literal; it lowers a block like any other.

Which of the two shapes is chosen costs nothing on the common literal:
`subtree_unwinds` is false for every element of a constant run, so the block
copy an all-constant literal folds to is never given up for a temporary that
would only be stored through slot by slot.

### Concat `+` — `route_add`

`hir_builder/expr/mod.rs::route_add` routes `String → StringConcat,
else arith`. Add an array branch (before the arith fallback):

```
if both operands are Array{..}  → build_array_concat(ctx, [Spread(lhs), Spread(rhs)], span)
if exactly one operand is Array → E0736 (concat operand not an array)
```

`build_array_concat` is the shared helper (also used by literal spread and `.concat`):
it runs the same homogeneity (E0001) + operand-kind (E0736) + copy-ownership
(E0737) checks and emits the `ArrayConcat` node. So `+` and the literal
spread path are one code path.

### `.concat(other)` — array-method dispatch

Where array methods are resolved (the same site that lowers `arr.length` →
`ArrayLen`), recognise `.concat(other)` on an `Array{..}` receiver and call
`build_array_concat(ctx, [Spread(recv), Spread(other)], span)`. Identical
lowering to `recv + other` (documented as sugar; single path).

### Spread outside a literal — E0735

`convert_expression` reaching an `ExpressionKind::Spread` node (i.e. a spread
NOT consumed as an array-literal element, `+` operand, or `.concat` arg) is
illegal: emit **E0735** and return an `Error` placeholder. Since only
`array_init_with_target` / `build_array_concat` consume `Spread` nodes before
descending, any `Spread` reaching the generic dispatcher is misplaced.

---

## Analyses — `alloc_routing::decide_array_concat`

Add `decide_array_concat` alongside `decide_array_repeat`
(`hir_analyses::alloc_routing`). It stamps `ArrayConcat.strategy`:

- The total byte size is **not** a compile-time constant when a spread is
  present (spread lengths are runtime). Stamp `HirAllocStrategy::LibcMalloc` —
  the header-bearing heap path. The actual libc-vs-huge tier is chosen at run
  time by the same `malloc_array_core` runtime-count path `malloc<T>(n)` uses;
  the matching free is tier-agnostic (reads capacity → `__axle_runtime_huge_free`).

**Implementer watch-point**: verify `mem::malloc_array` / `malloc_array_core`
already handle a **runtime** (non-constant) count and pick the libc/huge tier
at run time.

---

## Drop insertion

`ArrayConcat` produces an `Array { size: Dynamic }` value. When bound to a
`let x : T[] = <ArrayConcat>`, `drop_insertion` must treat it as an
owned-dynamic-array producer — the same class as `HeapArrayInit` /
`MallocArray`:

- Add `ArrayConcat` to the predicate that marks a `let` initialiser as an
  owned dynamic array (file the local's release in the ledger,
  demote/track for a single scope-exit free).
- The scope-exit cleanup is the existing `FreeArray { element_cleanup }` /
  `DropArray`, with `ArrayElementCleanup::classify` run on the **element
  type** — so a `Shared<U>[]` result gets `RefcountDec(class)` per slot
  (balancing the copy incs), a borrowed `string[]` / scalar result gets a
  bare buffer free. No new teardown path.

The alias/reassignment guards (`OriginMap`, `drop_realiased_array_cleanup`)
already cover `let a = <owned array>` and `a = b`; `ArrayConcat` flows through
them unchanged (it is a fresh buffer, so it is always a new origin).

---

## Codegen — `aggregates::array::concat`

New lowerer `array_concat(cg, segments, strategy, copy_inc, array_ty)`, routed
from the dispatcher:

```
HirExprKind::ArrayConcat { segments, strategy, copy_inc } =>
    aggregates::array_concat(cg, segments, *strategy, *copy_inc, &expr.ty)
```

Emission (all reads are of stamped fields — CONV-001 clean):

1. `elem = array_ty.array_element()`; `elem_storage_ty` from the type mapper.
2. **Pre-evaluate operands once, left to right**: for each `One(v)` lower `v` to an SSA value;
   for each `Spread(s)` lower `s` to its user pointer and read its length
   (`array_len` → header load `[ptr - 8]`, or the const `N` for a static
   source). Keep these in order.
3. `total : i64 = Σ(1 for each One) + Σ(len_s for each Spread)`.
4. `buffer = mem::malloc_array_core(cg, elem, total, strategy, /*runtime_check*/ false)`
   → header-bearing heap `T[total]`; `buffer_ptr` is the user pointer.
5. `cursor : i64 = 0`. For each segment in order:
   - `One(v)`: widen `v` to storage; if `copy_inc = Some(class)` emit
     `RefcountInc(class)` on `v` (co-own); `store` at `buffer[cursor]`;
     `cursor += 1`.
   - `Spread(src_ptr, len_s)`: emit a `for j in 0..len_s` copy loop —
     `elem = src_ptr[j]`; if `copy_inc = Some(class)` emit `RefcountInc(class)`
     on `elem`; `store` at `buffer[cursor + j]`. Then `cursor += len_s`.
6. Return `buffer` (user pointer).

The copy loop and header GEP mirror `heap_init.rs`. The per-slot `RefcountInc`
reuses the existing `refcount::refcount_inc` emitter — keyed on `copy_inc`,
never on the element type.

---

## Runtime / ABI

None. `ArrayConcat` reuses:
- `mem::malloc_array_core` (allocation + `[ capacity | length ]` header),
- `axle_common::limits::ARRAY_HEADER_SIZE`,
- the existing tier-agnostic `FreeArray` free path (`__axle_runtime_huge_free`).

No new `__axle_*` symbol.

---

## Diagnostics

New `SemanticError::*` factories (in `error/msg/`), codes allocated in
`error/code.rs` (append to the `error_code_wire!` list):

| Code | Factory | Message intent | Trigger sample |
|---|---|---|---|
| E0735 | `spread_outside_array_literal(span)` | "`...` spreads only inside an array literal `[ … ]`." Hint: remove the `...`, or wrap in `[ … ]`. | `let x = ...arr;` |
| E0736 | `spread_operand_not_array(found, span)` | "spread / `+` / `.concat` needs an array; `<found>` is not `T[]`." | `[ ...5 ]` ; `arr + 1` |
| E0737 | `array_copy_owned_element(elem, span)` | "cannot copy `<elem>[]`: its elements own a resource, so a copy would double-free. Wrap them in `Shared<…>`." | `[ ...ownedClassArr ]` |

Reused: **E0001** (`array_heterogeneous`) for an element-type mismatch between
a spread source and the literal element type.

Each factory takes a real `Span` (the spread `...` / the operator / the
mismatching element) — never `Span::dummy()` (CONV-024). No inline multi-line
`format!` at the site (CONV-008).

---

## Tests & samples

### `tests/samples/compile_pass/arrays/`

- `spread_scalar.axle` — `[ ...a, 3, ...b ]` of `i32[]`, assert the length and
  contents via indexed reads.
- `concat_plus.axle` — `a + b` and `a.concat(b)` produce equal contents.
- `spread_empty.axle` — `[ ...empty ]` yields a zero-length `T[]`.
- `spread_shared.axle` — `Shared<Node>[]` spread; run under the
  compile-AND-run integration corpus so the refcount balance (no double-free,
  no leak → exit 0) is the assertion. **Anti-double-free tripwire.**
- `spread_string_borrowed.axle` — `string[]` spread; both arrays freed, no
  double-free of the shared string payloads.

### `tests/samples/compile_fail/arrays/`

- `spread_outside_literal.axle` → **E0735**.
- `spread_non_array.axle` (`[ ...5 ]`) → **E0736**.
- `concat_array_and_scalar.axle` (`arr + 1`) → **E0736**.
- `spread_owned_class.axle` → **E0737**.
- `spread_heterogeneous.axle` (`[ ...intArr, ...floatArr ]` with no widening) →
  **E0001**.

### Invariants

`crates/2-sema/axle_sema/tests/invariants.rs`:
- A spread literal / concat lowers to `HirExprKind::ArrayConcat` typed
  `Array { size: Dynamic }` (never `Static`).
- `copy_inc = Some(_)` **iff** the element type is `Shared<U>` — the SSOT for
  the copy-inc ⇄ teardown-dec balance.

### Unit tests

Test naming: `test_<unit>_<scenario>_<expected>` (CONV-032). Cover the lowerer
routing (spread → `ArrayConcat`, no-spread dynamic → `HeapArrayInit`, no-spread
static → `ArrayInit`), the three rejections, and `route_add`'s array branch.

---

## Task breakdown

Ordered by dependency:

1. **Lexer** — `Token::DotDotDot` (`...`) + `token_display`. _Watchdog_:
   `cargo test -p axle_lexer`.
2. **AST** — `ExpressionKind::Spread` + visitor walk + `axle_fmt` render.
3. **Parser** — `parse_array_literal` wraps `...` elements; `test_parse_*`.
4. **HIR** — `HirExprKind::ArrayConcat` + `HirArraySegment`; add to
   `HirVisit`/`HirVisitMut` + `hir_dump`. _Watchdogs_:
   `axle_internal_lint` `hir-visit-in-codegen`, workspace build (exhaustiveness).
5. **Sema lowering** — `build_array_concat`, spread routing in
   `collections`, `route_add` array branch, `.concat` method, E0735 in the
   generic dispatcher.
6. **Checks** — E0735/E0736/E0737 factories + codes; E0001 reuse.
7. **alloc_routing** — `decide_array_concat` (+ verify runtime-tier malloc
   path). _Watchdog_: `axle_internal_lint` `inline-threshold`.
8. **drop_insertion** — register `ArrayConcat` as owned-array producer.
9. **Codegen** — `aggregates::array::concat` + dispatcher arm. _Watchdogs_:
   `axle_internal_lint` `hir-walker-in-codegen`, `kind-match-outside-dispatcher`,
   `alloca-outside-entry`.
10. **Samples + invariants** — keep files ≤450 production lines (CONV-017);
    `cargo test -p axle_cli --test integration` (the double-free tripwire) must stay green.

---

## Risks & alternatives

- **Runtime-tier allocation for a spread** is the top risk: if the
  huge-vs-libc tier is decided from a static byte size today, a runtime-sized
  concat has no static size. Mitigation: reuse the dynamic-`MallocArray`
  runtime path. Verify before coding codegen.
- **`Shared<U>` copy-inc/teardown-dec balance** is the correctness crux. The
  `spread_shared.axle` run-corpus sample is the guard; a missed inst shows as a
  leak (RAM growth) or a double-free (SIGSEGV / exit None).
- **Alternative rejected**: extending `HeapArrayInit` to carry spreads instead
  of a new variant — rejected because the "sum runtime lengths + copy loop"
  shape is materially different from `HeapArrayInit`'s "fixed const count of
  scalar stores", and overloading one variant would blur the two codegen
  paths.
- **Alternative rejected**: making `+`/`.concat` a separate lowering from
  spread — rejected; `[ ...a, ...b ]` already expresses concat, so `+` and
  `.concat` desugar to it (one path, one set of ownership rules).

---

## See also

- [ownership.md](ownership.md) — element copy-ownership rules
- [semantics.md](semantics.md) — grammar, evaluation order, non-goals
- [`../../../concurrency/join-all.md`](../../../concurrency/join-all.md) — Phase B,
  which materialises its `Future<T>[]` buffer through `ArrayConcat`.
- [`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md)
  — the dynamic-array header, free path, and element-cleanup matrix reused here.
- [`../../analyses/lowering-stamps.md`](../../analyses/lowering-stamps.md) — the
  stamped-field discipline `copy_inc` / `strategy` follow.
- [../array-spread-concat.md](../array-spread-concat.md) — parent index
