# Array spread & concatenation — enriched array literals + `ArrayConcat`

> **Status**: SHIPPED (feature `feat/async-all`, Phase A).
> **Owner contract honoured**: "sema decides, codegen transcribes" — every
> shape decision (dynamic vs fixed, element copy-ownership, alloc tier) is a
> field stamped on the HIR by an `axle_sema` pass; `axle_codegen` only reads it.

This is **Phase A** of the array/async work. It is a self-contained language
feature (spread elements, array concatenation, runtime-sized array literals)
that is testable on its own. **Phase B** (`await all` / `Async::all`) is built
on top of it — see
[`../../concurrency/join-all.md`](../../concurrency/join-all.md).

---

## 1. Overview

Axle array literals today are fixed-arity (`[a, b, c]` → `T[N]`, `N` known at
compile time). This phase adds three connected capabilities:

| Surface | Before | After |
|---|---|---|
| Spread element | — (does not exist) | `[a, ...arr, b]`, `[...a, ...b]` — a `...expr` where `expr : T[]` splices all its elements |
| Concatenation `+` | — | `a + b` where `a, b : T[]` → a fresh `T[]` of `a` then `b` |
| Concatenation method | — | `a.concat(b)` — sugar for the same lowering as `a + b` |

Because a spread's length can be known only at run time, **any literal
containing a spread — and every concat — produces a runtime-sized heap
`T[]`** (`Array { size: Dynamic }`, carrying the `[ capacity | length ]`
header), never a fixed `T[N]`.

```axle
// Before: only fixed literals.
let a : i32[3] = [1, 2, 3];

// After (Phase A):
let head : i32[] = [0];
let tail : i32[] = malloc<i32>(2);  tail[0] = 5; tail[1] = 6;
let all  : i32[] = [ ...head, 99, ...tail ];   // {0, 99, 5, 6}, length 4, heap
let cat  : i32[] = head + tail;                // {0, 5, 6}, via `+`
let cat2 : i32[] = head.concat(tail);          // identical lowering to `head + tail`
```

Value: array building without a manual `malloc<T>(n)` + index loop; and it is
the substrate `await all [f(), g()]` and `Async::all(futs)` reuse to
materialise their `Future<T>[]` buffer (Phase B).

---

## 2. Goals & Non-Goals

**Goals (V1 / Phase A)**
- `...expr` spread elements in an array literal, freely mixed with plain
  elements.
- `T[] + T[]` concatenation and its `.concat()` method alias.
- Runtime-sized (dynamic, heap) result arrays with the standard
  `[ capacity | length ]` header, freed once at scope exit through the
  existing `drop_insertion` machinery.
- Correct element copy-ownership: scalar/`string`(borrowed)/`Shared<U>`/trait
  elements, with a per-element `RefcountInc` for `Shared<U>`.

**Non-Goals (V1)**
- Spread of a **non-shared owned** element type (a class with a destructor, or
  owning a heap field) — rejected (**E0737**), because copying would create two
  owners → double free.
- Spread in a **static** (`T[N]`) target that must stay stack-allocated — a
  spread always forces the heap-dynamic form.
- Spread/concat of `Vec<...>` (SIMD), `Range<T>`, tuples — element type must be
  a genuine array element type.
- In-place mutation helpers (`push`, `append`) — out of scope; use `+`.

---

## 3. Language semantics

### 3.1 Grammar

```
array_literal   ::= '[' (array_element (',' array_element)* ','?)? ']'
array_element   ::= '...' expression        // spread element
                  | expression              // plain element
concat_expr     ::= expression '+' expression        // both operands : T[]
                  | expression '.' 'concat' '(' expression ')'
```

`...` is a new token (`Token::DotDotDot`, spelled `...`); logos longest-match
makes it win over the range operators `..` / `..=`.

### 3.2 Evaluation semantics

- Elements and spread sources are evaluated **left to right, exactly once**.
  For a spread source, the backing pointer and its length are each read once.
- The result buffer's length is `Σ(1 per plain element) + Σ(length of each
  spread source)`, computed at run time.
- A spread **copies** its source's elements into the fresh buffer; the source
  array is **borrowed** (untouched, still owned by whoever owned it). It is not
  consumed and not aliased — the result is a genuinely new buffer.
- `a + b` and `a.concat(b)` are **exactly** `[ ...a, ...b ]` — pure sugar over
  the same lowering (§6).

### 3.3 Element copy-ownership — the delicate contract

A spread/concat copies element *slots*. What that means depends on the element
type; the disposition is decided by sema and stamped as `copy_inc` (§5):

| Element type `T` | Copy semantics | `copy_inc` | Result-array teardown (by `drop_insertion`) |
|---|---|---|---|
| scalar (`i8..i64`, `f32/f64`, `bool`, `char`) | byte copy | `None` | bare `libc::free(buf)` |
| `Task<T>` / `Future<T>` handle | byte copy (a handle is a plain `i64` in the shared handle space) | `None` | bare `libc::free(buf)` |
| `string` (plain / borrowed) | pointer copy, **borrowed** | `None` | bare `free(buf)`, strings untouched (no double-free — matches the borrowed-`string[]` rule) |
| `Shared<U>` (`HeapShared<User>`) | pointer copy + **`RefcountInc` per copied slot** (co-own) | `Some(class_of U)` | `FreeArray { RefcountDec(class) }` — one dec per slot, balancing the incs |
| trait object (`dyn Trait`) | pointer copy; box conservatively leaked (as in `HeapArrayInit`) | `None` | bare `free(buf)` |
| **owned non-shared** class (has a `drop()` / owns a heap field) | — | — | **rejected: E0737** |

The `Shared<U>` case is the load-bearing one: copying `arr1`'s N `Shared`
handles into the result bumps each referent's strong count by 1
(co-ownership), and the result array's synthesised `FreeArray { RefcountDec }`
at scope exit decrements each once. Combined with `arr1`'s own scope-exit
per-element dec, the count returns to zero exactly once. This is the identical
model already used for `arr[i] = shared` co-ownership
([`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)
§"Refcount on element assignment"); we reuse `ArrayElementCleanup::classify`
and the per-slot `RefcountInc` emitter rather than inventing a new path.

The **owned non-shared** element is rejected because a copy would produce two
owners of the same object pointer → double `__dtor` + double `free` at
teardown. `E0604` already gates such elements out of generic collections; the
same reasoning applies here. Hint: wrap elements in `Shared<U>`.

### 3.4 Interaction with the rest of the language

- **Ownership keywords**: the result is an `own` dynamic `T[]` (heap). Spread
  sources are read as `borrowed`. No `mut`/`Borrow` escape (`E0513`) is
  introduced — the copy severs any aliasing.
- **Exceptions / async**: `ArrayConcat` is neither a suspension point nor an
  arena allocation — it is allowed in an `async fn` body (added to the
  `async_check` no-gate arm). Its heap buffer is a frame local like any other
  (subject to the documented mid-suspend-cancel leak limitation).
- **Empty result**: `[]` with no elements stays the existing empty
  `ArrayInit` (`Unit` element, `Static(0)`); `[...empty]` yields a zero-length
  heap `T[]`.

---

## 4. Pipeline trace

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
| Stdlib | — | none (Phase A is a core-language feature) |
| Samples | `tests/samples` | `compile_pass` + `compile_fail` (§12) |

> No codegen case derives a fact from HIR shape: the alloc tier is
> `strategy`, the per-element copy-inc is `copy_inc`, the element cleanup at
> teardown is `drop_insertion`'s existing `ArrayElementCleanup` — all stamped.

---

## 5. Forms — AST & HIR

### 5.1 AST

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

### 5.2 HIR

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

## 6. Sema lowering

### 6.1 Array literal with spreads — `collections::array_init_with_target`

Extend the existing lowerer (`hir_builder/expr/mem/collections.rs`):

1. Lower each AST element. Detect `ExpressionKind::Spread(inner)` → a spread
   segment (lower `inner`); otherwise a plain segment.
2. If **no** element is a spread → one of the fixed shapes below: `ArrayInit`
   static, or `HeapArrayInit` when the target is dynamic, the element is
   heapable and no element's subtree can unwind. Failing either of the last
   two, the literal lowers to a named buffer instead — the mechanism is in
   [`array-spread-concat/lowering.md`](array-spread-concat/lowering.md).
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
   - **Copy-ownership** (§3.3): compute `copy_inc` from `elem`:
     - `HeapShared(User(c))` → `Some(c)`.
     - scalar / `string` / trait object / borrow → `None`.
     - owned non-shared class with a destructor or an owned heap field →
       **E0737** (reject), return an `Error` placeholder.
   - Result type `Array { elem, Dynamic }`; `strategy =
     HirAllocStrategy::default()` (finalised by `alloc_routing`).

### 6.2 Concat `+` — `route_add`

`hir_builder/expr/mod.rs::route_add` routes `String → StringConcat,
else arith`. Add an array branch (before the arith fallback):

```
if both operands are Array{..}  → build_array_concat(ctx, [Spread(lhs), Spread(rhs)], span)
if exactly one operand is Array → E0736 (concat operand not an array)
```

`build_array_concat` is the shared helper (also used by §6.1 and `.concat`):
it runs the same homogeneity (E0001) + operand-kind (E0736) + copy-ownership
(E0737) checks and emits the `ArrayConcat` node. So `+` and the literal
spread path are one code path.

### 6.3 `.concat(other)` — array-method dispatch

Where array methods are resolved (the same site that lowers `arr.length` →
`ArrayLen`), recognise `.concat(other)` on an `Array{..}` receiver and call
`build_array_concat(ctx, [Spread(recv), Spread(other)], span)`. Identical
lowering to `recv + other` (documented as sugar; single path).

### 6.4 Spread outside a literal — E0735

`convert_expression` reaching an `ExpressionKind::Spread` node (i.e. a spread
NOT consumed as an array-literal element, `+` operand, or `.concat` arg) is
illegal: emit **E0735** and return an `Error` placeholder. Since only
`array_init_with_target` / `build_array_concat` consume `Spread` nodes before
descending, any `Spread` reaching the generic dispatcher is misplaced.

---

## 7. Analyses — `alloc_routing::decide_array_concat`

Add `decide_array_concat` alongside `decide_array_repeat`
(`hir_analyses::alloc_routing`). It stamps `ArrayConcat.strategy`:

- The total byte size is **not** a compile-time constant when a spread is
  present (spread lengths are runtime). Stamp
  `HirAllocStrategy::LibcMalloc` — the header-bearing heap path. The
  actual libc-vs-huge tier is chosen at run time by the same
  `malloc_array_core` runtime-count path `malloc<T>(n)` uses; the matching
  free is tier-agnostic (reads capacity → `__axle_runtime_huge_free`).
- A concat with **only** `One` segments (no spread — only reachable through
  `+`/`.concat` on… actually only spreads produce `ArrayConcat`, so all
  `ArrayConcat` nodes are runtime-sized): always `LibcMalloc`.

> **Implementer watch-point**: verify `mem::malloc_array` / `malloc_array_core`
> already handle a **runtime** (non-constant) count and pick the libc/huge tier
> at run time — that is the `malloc<T>(n)` story. If the huge-tier decision is
> taken at codegen from a *static* byte size, wire the runtime path
> the dynamic `MallocArray` count uses. Do not add a static threshold that a
> spread would bypass.

---

## 8. Drop insertion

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
  (balancing §3.3's copy incs), a borrowed `string[]` / scalar result gets a
  bare buffer free. No new teardown path.

The alias/reassignment guards (`OriginMap`, `drop_realiased_array_cleanup`)
already cover `let a = <owned array>` and `a = b`; `ArrayConcat` flows through
them unchanged (it is a fresh buffer, so it is always a new origin).

---

## 9. Codegen — `aggregates::array::concat`

New lowerer `array_concat(cg, segments, strategy, copy_inc, array_ty)`, routed
from the dispatcher:

```
HirExprKind::ArrayConcat { segments, strategy, copy_inc } =>
    aggregates::array_concat(cg, segments, *strategy, *copy_inc, &expr.ty)
```

Emission (all reads are of stamped fields — CONV-001 clean):

1. `elem = array_ty.array_element()`; `elem_storage_ty` from the type mapper.
2. **Pre-evaluate operands once, left to right** (evaluation-order + single-eval
   correctness): for each `One(v)` lower `v` to an SSA value; for each
   `Spread(s)` lower `s` to its user pointer and read its length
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

## 10. Runtime / ABI

None. `ArrayConcat` reuses:
- `mem::malloc_array_core` (allocation + `[ capacity | length ]` header),
- `axle_common::limits::ARRAY_HEADER_SIZE`,
- the existing tier-agnostic `FreeArray` free path (`__axle_runtime_huge_free`).

No new `__axle_*` symbol.

---

## 11. Diagnostics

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

## 12. Tests & samples

**`tests/samples/compile_pass/arrays/`**
- `spread_scalar.axle` — `[ ...a, 3, ...b ]` of `i32[]`, assert the length and
  contents via indexed reads.
- `concat_plus.axle` — `a + b` and `a.concat(b)` produce equal contents.
- `spread_empty.axle` — `[ ...empty ]` yields a zero-length `T[]`.
- `spread_shared.axle` — `Shared<Node>[]` spread; run under the
  compile-AND-run integration corpus so the refcount balance (no double-free,
  no leak → exit 0) is the assertion. **Anti-double-free tripwire.**
- `spread_string_borrowed.axle` — `string[]` spread; both arrays freed, no
  double-free of the shared string payloads.

**`tests/samples/compile_fail/arrays/`**
- `spread_outside_literal.axle` → **E0735**.
- `spread_non_array.axle` (`[ ...5 ]`) → **E0736**.
- `concat_array_and_scalar.axle` (`arr + 1`) → **E0736**.
- `spread_owned_class.axle` → **E0737**.
- `spread_heterogeneous.axle` (`[ ...intArr, ...floatArr ]` with no widening) →
  **E0001**.

**Invariants** (`crates/2-sema/axle_sema/tests/invariants.rs`)
- A spread literal / concat lowers to `HirExprKind::ArrayConcat` typed
  `Array { size: Dynamic }` (never `Static`).
- `copy_inc = Some(_)` **iff** the element type is `Shared<U>` — the SSOT for
  the copy-inc ⇄ teardown-dec balance.

Unit tests (`test_<unit>_<scenario>_<expected>`): the lowerer routing
(spread → `ArrayConcat`, no-spread dynamic → `HeapArrayInit`, no-spread static
→ `ArrayInit`), the three rejections, and `route_add`'s array branch.

---

## 13. Task breakdown (ordered by dependency)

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
   `axle_internal_lint` `alloca-outside-entry`.
10. **Samples + invariants** — §12; `cargo test -p axle_cli --test integration`
    (the double-free tripwire) must stay green.

Each task: keep files ≤450 production lines (CONV-017) — the new codegen
lowerer and the `build_array_concat` helper are focused single-responsibility
files.

---

## 14. Risks & alternatives

- **Runtime-tier allocation for a spread** (§7) is the top risk: if the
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

## 15. See also
- [`../../concurrency/join-all.md`](../../concurrency/join-all.md) — Phase B,
  which materialises its `Future<T>[]` buffer through `ArrayConcat`.
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)
  — the dynamic-array header, free path, and element-cleanup matrix reused here.
- [`../analyses/lowering-stamps.md`](../analyses/lowering-stamps.md) — the
  stamped-field discipline `copy_inc` / `strategy` follow.
