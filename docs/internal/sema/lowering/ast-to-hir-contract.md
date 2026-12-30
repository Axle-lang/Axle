# AST → HIR contract

**What.** The guarantees sema gives codegen when it hands over a `HirProgram`.

**Why.** Codegen trusts this contract: it re-checks no types, re-resolves no ids and re-derives no shape.

Each guarantee below is a fact that sema has settled before the handover.

**How to read it.** The guarantees are numbered and grouped by subject: identity
and types, calls and ownership, desugarings, typed slots, then methods,
constructors and fields. Guarantee 16, the single door every typed slot passes,
is the long one.

```
  AST (what the author wrote)
    │  sema lowers, resolves, checks, stamps
    ▼
  HirProgram (every id resolved, every shape decided)
    │  the contract on this page holds at this line
    ▼
  codegen (transcribes; never re-derives)
```

## In the code

| Question | File (under `crates/`) | Entry point |
|---|---|---|
| Lowering AST to HIR | `2-sema/axle_sema_lowering/src/hir_builder/` | `Lowering::run` |
| Debug-only exit checks | `0-base/axle_hir/src/integrity/invariants.rs` | `assert_well_formed`, `assert_bodies_hold_no_placeholder`, `validate_references` |
| Where the checks run | `2-sema/axle_sema_passes/src/pipeline/program_run.rs` | `assert_invariants` |
| Shapes codegen cannot lower | `2-sema/axle_sema_passes/src/hir_checks/unsupported_features.rs` | `check` |

## Guarantees

### Identity and types

1. **Every `HirNodeId` has a valid source span.** No `Span::dummy()` in production.
2. **All id references are resolved.** Every `TypeId` or `FunctionId` in the HIR points to a populated slot. In debug builds `assert_well_formed` checks that the id vectors are dense and `validate_references` that each class and exception method id is in range.
3. **`IdTable` is frozen.** No mutation possible after pre-passes.
4. **All types are resolved.** No ambiguous `HirType`. An `AxleType::Named { "T" }` that resolves to nothing is reported as E0014 and becomes `HirType::Error`, never a silent `Unit`. The one exception is a stdlib exception root named from a stdlib source that cannot see its sibling module (`UnknownExceptionPolicy::Degrade`), which resolves to `Unit` without a diagnostic. See [`type-resolution.md`](type-resolution.md).
### Refused shapes

5. **Unlowered shapes are rejected at sema time, with a span.** Unschedulable
   `spawn` targets are caught by the `unsupported_features` check (E0710–E0713)
   before codegen — see
   [`../checks/unsupported-features.md`](../checks/unsupported-features.md).

   A type declared in a function body (`class`, `exception`, `struct`, `enum`,
   `trait`, type alias) is refused by the lowering itself with E0705 at the
   statement's span (`hir_builder/stmt/nested.rs`), as are a `use` or a bare
   variable declaration in statement position; the statement becomes an `Error`
   placeholder so the block is still walked, and the pipeline stops before
   codegen.

   Only a nested `fn` survives: it is lifted to a top-level function and leaves
   a `NestedItem(Function)` marker. A name list in `for … of` over a range or an
   array (`for ([a, b] of 0..4)`) is E0754: the destructuring form binds the
   tuple an iterator class returns, and the range and array loops bind one value
   per pass.

   A range held in a binding, a field or a call result is walked from the bounds
   it carries (`hir_builder/stmt/loops/for_of_range_value.rs`).

   `try (a : T = init; …) { … }` is not a shape codegen sees either: it is a
   desugar in the lowering (`{ let a = init; defer a.close(); … body }`), and
   `HirStmtKind` holds no variant for it — the construct never reaches the HIR.
   Standalone `RangeBinary` lowers normally (to a range struct value).

   `HirExprKind::Global` reaches codegen by design and is lowered as a load
   (`axle_codegen_lowering/src/expr/leaves/globals.rs`). `HirCallTarget::Import`
   is answered by codegen with a user-facing `Unsupported` error
   (`call_target_not_implemented`), so neither crashes silently.
### Calls, ownership and diagnostics

6. **Ownership is annotated.** Every parameter carries its `OwnershipKind`. Every parameter and `HirLocal` also carries a `SlotClass` after the `slot_class` pass: `Direct` (an SSA value) or `Alloca` (a stack slot, the default). The allocation tier is a separate fact, guarantee 7.
7. **Allocation tier is decided.** Every `new T(...)` is `HirExprKind::{Stack|Arena|Heap|Shared}Alloc`, not an ambiguous placeholder.
8. **Call targets are typed.** `HirCallTarget::{Function|Method|TraitMethod|Builtin|Constructor|VectorBuiltin|Indirect|Import}` exhaustively covers call sites.

   - `VectorBuiltin` carries the `{ shape, op }` payload sema's dispatcher builds; see [`../../simd/builtins.md`](../../simd/builtins.md).
   - **Method dispatch** — classes, structs, and enums all route through `HirCallTarget::Method { class, method }`. The dispatcher resolves a receiver by calling `resolve_method` / `resolve_method_with_id` identically across all three types.
   - **Struct methods** — `HirTypeDef::Struct` carries `methods: Vec<FunctionId>` + `method_tables`. An instance method receives its receiver **by reference** (`&receiver`, a pointer typed `HeapOwned<User>`), so a `mut self` write is visible to the caller. An **associated function** (no receiver, called `Struct::assoc(…)`) lowers to a `HirCallTarget::Method` with no receiver prepended.
   - **Enum methods** — `HirTypeDef::Enum` carries identical `methods` + `method_tables`. An instance method receives its receiver **by value** (not `&receiver`), so `self` lowers to a `Param` read of the enum value. This lets `match self` dispatch on the variant tag. A `mut self` body mutates its local copy only.
   - Receiver kind (instance vs associated) is decided by the AST's leading `self` parameter (`self`-named, `Inferred` type), stripped by `convert_method` (class **and** struct — nothing downstream distinguishes them) / `convert_enum_method`.
9. **`may_throw` is precomputed.** After `hir_analyses::may_throw`, every `HirFunction::escapes` is settled, and with it `HirFunction::may_throw()`.
10. **Errors sorted deterministically.** When `analyze_with_opts` returns `Err(vec)`, the vec is sorted by `(span.start, code)`.
11. **Identifier spans are exposed for LSP-shaped consumers.**

    | Node | Span points to | Notes |
    |---|---|---|
    | `HirCallExpr` | `callee_span` | Just the identifier: `f` in `f(a, b)`; `m` in `obj.m(x)`; `Foo` in `new Foo()` |
    | `HirStructInit` | `name_span` | Just the type identifier in `Foo { … }` |
    | `HirTypeDef::{Struct, Class, Exception, Trait, Enum, Alias}` | `span` | Declaration head: `class Foo`, `struct Bar`, `exception E`, `trait I`, `enum E`, `type A = …` |
    | Synthesised calls | enclosing expression span | Refcount inc/dec, ctor inserts, trivial inliner, string concat, abs idiom — all carry `SourceId::ANONYMOUS` so LSP cross-source filters drop them |

    See [`../../lsp/identifier-spans.md`](../../lsp/identifier-spans.md).
### Desugarings

12. **A block carries a `result` only where its value is read.** The AST has no
    "had a semicolon" flag, so `block::convert` lifts the last expression of
    every block into `HirBlock::result`. A block in value position keeps it: a
    non-`void` function body, a lambda body, a block expression, an `expr catch`
    handler.

    A block in statement position goes through `block::convert_as_statement`,
    which moves the lifted tail back onto `stmts`: the `try`, `catch` and
    `finally` bodies, both `if` branches, the `while` and `do` bodies, a plain,
    `unsafe` or `synchronized` block, a `try (…)` body and a `void` function
    body.

    The loops that lower their statements one by one (`for`, `for … of`) never
    lift a tail at all.

    This is the door that lets `l.removeAt(0);` or `make();` ending such a block
    reach the passes that name and release a discarded owned result, which see
    only `HirStmtKind::Expression`; a value-position tail is a value its
    consumer owns, and `own_arg_temps` materialises it instead.

13. **A read-modify-write on an indexed place is one HIR node.** `a[e] op= v`
    and the long-hand `a[e] = a[e] OP v` both reach codegen as
    `HirExprKind::Compound { op, target: Index { .. }, value }`, so the place is
    resolved once — one evaluation of `e`, one bounds guard, one address, then
    load / apply / store.

    `hir_builder::expr::assignment::rmw` performs the long-hand rebuild, after
    the target and value are lowered and gated, so it changes no diagnostic.

    It fires only when the rebuild is observationally identical:

    - the place's sub-expressions sit inside a re-evaluation-free grammar
      (bindings, literals, field / index / length reads, casts, eager
      operators, never a call, store, allocation or short-circuit);
    - the element type is numeric, so there is no retain / release to gain or
      lose;
    - the place is the binary's **left** operand;
    - the operator's compound lowering is bit-identical to the stand-alone one:
      `+ - *` and the bitwise family. `/` and `%` are excluded because the
      compound path pins `ScalarSignedness::Signed` and always emits the divisor
      guard.

    A side-effecting index (`a[f()] = a[f()] + 1`) keeps both evaluations — that
    is the plain assignment's semantics.

14. **A destructuring binding is gone by the time codegen looks.**
    `let (a, b) = e;` is one AST statement and N+1 HIR ones — the initialiser
    parked in a `__destructured` temporary, then one `VariableDecl` per name
    whose init is a `TupleAccess` on it.

    There is no HIR variant and no codegen path: what reaches the backend is
    what the author would have written by hand, which is why the sugar cannot
    open an ownership or drop hole that `t.0` does not already have.

    Splicing one statement into several is why the three positions that lower a
    *list* of statements go through `stmt::convert_statement_seq`. A
    destructuring binding in a single-statement position (a `for` initialiser)
    is refused with E0705; a `defer` body is refused by the parser.

15. **A tuple's element names are not part of its type.** `HirType::Tuple`
    carries a `TupleShape { elems, labels }`, and `TupleShape`'s `PartialEq` is
    hand-written to compare `elems` alone — `(w: i32, h: i32)` and `(i32, i32)`
    are the same type, and every assignability check rides on that impl.

    The labels exist so `hir_builder::expr::access_grp::access` can turn
    `size.w` into the index it stands for; the node it then builds is the one
    `size.0` builds, so nothing downstream can tell the two spellings apart.

    A pass that rewrites element types uses `TupleShape::map_elems`, which
    carries the names across — there is deliberately no `FromIterator`, since a
    `.collect()` would drop them silently at every such site.

### Typed slots

16. **A value that meets a declared type was lowered against it.**

    Every boundary with a slot type — a `let` annotation, a store into a
    binding, a store into a **field**, a store into an **array element**, a
    struct literal's field, a `return`, and a call argument for the shapes named
    further down — goes through
    `hir_builder::expr::coerce::into_slot::lower_into_slot`, which is the single
    producer of the shapes that have no type of their own until a target gives
    them one: an integer literal's width (reaching through a prefix `-`), a
    float literal's, an array literal's `[capacity|length]` header, an untyped
    lambda parameter's signature.

    A boundary that lowered its own way would make a value mean one thing in a
    `let` and another in a literal, invisibly at both sites.

    The gate that follows is the same two steps in the same order at each
    boundary, and one function takes the first:
    `coerce::slot_fit::fit_to_declared_slot` boxes a header-less value into a
    trait slot, gives a named function the thin `extern "C"` shape, or refuses
    a plain `new` aimed at a `Shared<T>` slot (E0034), and answers with a
    `SlotFit`.

    The second step, assignability under
    `AssignContext::VariableInit` (`CallArgument` at an argument), runs only
    when the answer is `SlotFit::Open`: a box and an adoption make the types
    agree, and a refusal has already reported the reason. The two coercions
    name disjoint slots (a trait, a function type), so their order inside the
    door is immaterial and stated once.

    The doors that call it are the `let`
    (`stmt::var_decl`), the store (`assignment::assign`, which covers a local, a
    field and an element), the `return`, a struct literal's field, an enum
    constructor's payload, a `super(...)` argument and
    `signature::coerce_call_args`, which a resolved call, an indirect call, a
    `new` and a trait-dispatched call (`check_contract_args`) all share.

    ```
      value with no type of its own reaching a slot-typed boundary
      (let / field store / array-elem store / struct-literal field /
       call argument / return)
                     │
                     ▼
       hir_builder::expr::coerce::into_slot::lower_into_slot
                     │
        1. slot_fit::fit_to_declared_slot
           (trait boxing, thin extern "C" degradation, plain `new` into Shared)
           ──Boxed / ThinAdopted / ThinRefused / PlainNewRefused──▶ settled
                     │ Open
        2. assignability under AssignContext::VariableInit ──▶ agree: lowered / refuse: diagnostic
    ```

    Step 1 either resolves the boundary outright or falls through; step 2 is
    where a genuine mismatch is finally reported.

    The indexed store is the one that reads as an exception and is not.
    `assignment::lower_rhs_for_slot` keeps its own arm for an array literal
    landing in a dynamic slot — that one must be built *headered*, and only
    it knows the slot is dynamic — and then hands everything else to the same
    `lower_into_slot`.

    Without that arm, `bytes[i] = 65` on a `u8[]` would be
    refused for a mismatch the author never wrote, while `let b : u8 = 65;`
    on the line above is accepted.

    A **call argument** reaches that door through `calls::args::arg_slots`, which
    resolves the callee's parameter types before lowering the arguments and
    hands each shape that has no type of its own the type of its slot: an
    untyped lambda parameter, and an array literal in either spelling.
    `f([0, 7, 64])` into an `i64[]` is three `i64`s in a headered heap array,
    where the literal's own reading is three `i32`s in a headerless inline one
    — neither the width the parameter stores nor the header its bounds check
    reads.

    Without that door the call is refused for a mismatch the author
    never wrote.

    Every other argument keeps the type it has and meets the parameter at
    `signature::coerce_call_args`, which widens and boxes it: retyping a
    literal argument that already flows would hand the later passes a
    different HIR for the same value.

    An array literal's **elements** take the same door, one level down.
    `collections::array_init_with_target` lowers each element into the
    declared element type rather than converting it and checking after, so the
    array's element type is the declared one and an untyped member takes the
    slot's width.

    A `Trait[]` is the exception it looks like and is not:
    its elements are *coerced* into the trait slot (boxing a value type),
    which is the same question answered by the mechanism that fits it.

    With no
    declared type the first element is still the answer and the rest must be
    assignable to it. Lowering the elements against the declared type is what
    keeps `let a : i64[] = [0, 1, 2]` at `i64`. The alternative, inferring
    `i32` from the first `0`, makes the per-slot store write four bytes into an
    eight-byte slot, an internal codegen error; `[0 as i64, 1 as i64, 2 as i64]`
    is the spelling that avoids it.

    What this settles, and what it does not, is worth stating because the
    boundary between them is where a hole hides. `lower_into_slot` settles a
    value that has **no type of its own** — the target gives it one, and the
    HIR then carries it.

    It does not settle a value that already has a type
    and a *narrower* one than the slot: assignability widens, so `stamp : i64`
    accepts an `i32` expression, and no cast is stamped for it at these three
    boundaries. The width is therefore reconciled where the store is —
    `stmt::var_decl`, `assignment::assign` and `mem::struct_literal` each read the
    **declared** type and widen against it. Reading the initialiser's own type
    instead would make the reconciliation a no-op, since that type is the
    narrower side of the very mismatch being closed.

    The *argument* boundaries settle the width in the HIR instead, by stamping
    an explicit `HirExpr::widen_into` cast on the operand: `calls::args::signature`
    for a call argument, `calls::path::enum_ctor` for an enum variant's payload.

    Every
    slot an operand can flow into belongs to one family or the other, and the
    enum payload is the case that shows why the enumeration has to be complete
    rather than approximately right. An enum payload outside both families is
    the failure to rule out: assignability accepts an `i32` into an `i64`
    field, so the operand keeps its own type and codegen stores four bytes into
    an eight-byte slot. Nothing is refused and nothing faults at compile time.

    A struct **`self` used as a value** is the one boundary where the value is
    an address rather than the slot's shape. A struct method receives `self` as
    the address of its receiver (`HeapOwned<User(S)>`), so `self.dot(self)`
    would hand the callee an address where it declares a struct.

    `hir_builder::expr::coerce::struct_value::read_through_address` closes that
    gap at the same boundaries: when the value is the address of the struct the
    slot declares, it is replaced by a `Deref` of that address. A class is
    exempt, since its value already is its object's address.

### Methods, constructors and fields

17. **A method on a primitive receiver is an ordinary call by the time codegen
    looks.**

    `x.sqrt()`, `n.abs()`, `s.toI32()` resolve through the
    `axle_hir_core::tables::primitive_methods` tables — the single source of
    truth shared with the LSP's member completion — and lower to
    `HirCallTarget::Function(fid)` on a stdlib free function with the receiver
    as argument 0.

    Nothing in `axle_codegen` reads the table, and a call minted this way is
    indistinguishable from `__i32ToString(x)` written by hand.

    Three properties hold the tables to their word:

    | Property | What it forbids | Held by |
    |---|---|---|
    | Target must be a top-level `__`-prefixed free fn | a class static can never be a target (the prefix keeps the helper out of the user namespace — a bare `sqrt(x)` is still E0002) | `stdlib_class::free_function::synthesize` refuses a qualified `Class.method` key by construction |
    | Row's `ret` is stamped on the call **verbatim** | a row that lies would type one expression two ways with nothing going red | `axle_cli/tests/integration/primitive_method_table.rs` walks both tables line by line against the shipped metadata |
    | Row keys on **exact** receiver equality | `min` on `i32` and on `i64` are two separate rows — one row cannot stand for two | `calls::method` gate, mirrored in `axle_lsp::completion::members`; `check_call_signature` widens arguments against the resolved fn's own signature |

    A miss falls through to `E0015 method not found`, which is why a mistyped
    symbol in a row reads to the author as "this method does not exist" about a
    method that does.

18. **A derived constructor always runs a base constructor.** A body that does
    not open with `super(...)` gets a zero-argument `super()` prepended
    (`hir_builder/function/implicit_super.rs`) when the nearest ancestor that
    declares constructors has one; the call then takes the resolution and
    diagnostics of a written one.

    When it has none the author must write the call, since an object is
    allocated zeroed and only the base constructor writes the inherited half.

### An inherited field has one key

A field is named by `FieldSlot { origin, index }`, and `origin` is the class that
**placed the slot**, whichever class of the hierarchy the access goes through.

```text
class Base           { a, b }        class Sub extends Base { b, c }

Base  │ a:0 │ b:1 │
Sub   │ a:0 │ b:1 │ c:2 │            b declared again takes the slot of Base

  self.b in Base   ─┐
  self.b in Sub    ─┼──►  (Base, 1)
  sub.b elsewhere  ─┘
  self.c in Sub    ────►  (Sub, 2)
```

| Fact | Held by |
|---|---|
| a slot keeps the position its base gave it, in every subclass | `BaseLayout::extended_by` (`hir_builder/type_def/layout.rs`), the one composer of user and library classes |
| the key an access carries | `FieldLayoutEntry::inherited_from`, read by `lookup_field` (`expr/access_grp/access.rs`) |
| a field declared again keeps the type of the base (**E0003**) | `type_def/class_inherit.rs`, since a method of the base reads that slot as the type it knows |

An analysis keyed on a field therefore sees every access to it, and needs no case
for a class with a base. A walk of one object's own layout, such as "has this
constructor written every field", counts the **index** alone: on `self`, an index
is a position of that layout whatever the origin.

## What codegen can take for granted

- No need to re-typecheck. All types are correct.
- No need to re-resolve ids. All `TypeId`/`FunctionId` are valid.
- Expr/stmt dispatchers have **no** wildcard — adding a HIR variant breaks compilation until handled.
- Shapes codegen can't lower are rejected upstream by sema's `unsupported_features` check with a span (E0700-family); any residual `CodegenError::Unsupported` site is an explicit loud-fail (never silent) and is capped by `axle_internal_lint`'s `unsupported-ratchet` rule.

## What can still reach codegen malformed

- Bugs in a new sema pass. `HirProgram::assert_well_formed` exists for this. In
  debug builds it checks that every id vector is dense and that no
  `HirType::Error` survives in a signature, local, field or trait method.

  Sema's exit also runs `HirProgram::assert_bodies_hold_no_placeholder`: no
  error placeholder survives in a body codegen emits — an expression typed
  `HirType::Error` (nested types included), an `HirExprKind::Error` or an
  `HirStmtKind::Error`.

  That walk is sema's alone, because codegen refuses a placeholder it is handed
  as a typed error, not a panic. A template body is not walked, because
  `match type` keeps an `Error` on an `unsupported` arm there and codegen never
  emits the body.

  The debug-only `validate_references` checks that every `FunctionId` inside a
  type definition is in range; it does not check call targets or local ids.

`assert_invariants` and codegen's entry call to `assert_well_formed` are both
compiled only under `debug_assertions`, so a release build runs none of these
walks.

Guard: `test_assert_bodies_hold_no_placeholder_refuses_an_error_statement`
(`crates/0-base/axle_hir/src/integrity/invariants.rs`) and
`errors_returned_in_source_order` (`crates/2-sema/axle_sema/tests/invariants.rs`).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `HirExprKind::Global` and `HirCallTarget::Import` | accepted by sema and not rejected by `unsupported_features`; codegen lowers `Global` as a load and answers `Import` with `call_target_not_implemented` (see [`../checks/unsupported-features.md`](../checks/unsupported-features.md)) | a sema lowering that resolves the import before codegen |

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — pass ordering
- [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md) — exhaustiveness invariant codegen side
- [`../../lsp/identifier-spans.md`](../../lsp/identifier-spans.md) — identifier-span guarantees (callee_span / name_span / HirTypeDef.span) and the LSP consumers
- [`axle_hir` README](/crates/0-base/axle_hir/README.md) — the HIR variants
- [`match-lowering.md`](match-lowering.md) — how a `match` and its patterns reach the HIR.
