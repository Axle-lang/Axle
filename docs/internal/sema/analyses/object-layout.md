# `field_inline` + `field_layout` — where a field sits, and whether the child sits inside

**What.** Two analyses, one decision in two halves: **which owned children live
inside their parent**, then **what order the remaining fields are laid out in**.

**Why.** An `own` child that lives and dies with its parent needs no allocation of
its own, and declaration order leaves padding.

**How to read it.** The passes and their order, then the fold (and its gate), the
packing, and the layouts the author freezes.

| Question | Section |
|---|---|
| Why is my child field still a pointer? | [the gate](#the-gate), [lending](#lending-a-child-that-is-lent-is-not-a-child-that-escaped) |
| Why are fields not in declaration order? | [`field_layout`](#field_layout--the-packing) |
| How do I freeze a layout? | [`extern "C"`](#extern-c-struct--extern-c-class--the-exclusion-the-compiler-cannot-infer), [measuring it](#layoutpacked-and-measuring-a-promised-layout) |

They run in that order, and the second reads the first. A child that moved inside
is a struct with its own alignment, not the pointer its type spells.

Both store a **side table whose absent entry is the identity**. A type neither
pass touched is laid out exactly as declared, which is what makes an excluded
type, a skipped pass, or a disabled feature cost density and nothing else.

| Pass | Writes | Read by |
|---|---|---|
| `hir_analyses/layout/field_inline/` (`gate` + `scan`) | `HirProgram::inline_fields: HashMap<TypeId, HashSet<FieldIndex>>` | `read::class` (codegen) |
| `hir_analyses/layout/field_layout/` (`slots` + `rank`) | `HirProgram::field_slots: HashMap<TypeId, Vec<u32>>` | `read::class::field_slots` (codegen) |
| `hir_builder/type_def/layout_decl.rs` | `HirProgram::layout_repr: HashMap<TypeId, LayoutRepr>` | both passes above, and `read::class::layout_repr` (codegen) |

The order is fixed by the schedule. `rtti_layout` runs first and stamps
`ClassFacts::rtti` (whether a class's RTTI tag can ever be read); `field_inline`
reads that verdict; `field_layout` requires `field_inline`:

```text
rtti_layout ──► field_inline ──► field_layout ──► codegen
 ClassFacts::rtti   inline_fields       field_slots
 (tag live?)        (child in parent?)  (slot per field)
```

Running the last two in the other order would pack a field set whose widths
the fold has already changed.

**Where the arithmetic lives.** `field_layout` is the *policy* — which types
are packed and which are left as declared. The ordering and padding
arithmetic is `axle_common::layout::solve`, a language-agnostic solver (L0,
R-09) that takes `(size, align)` pairs and a `LayoutPolicy`. Sema drives it;
the solver knows nothing about Axle.

**Where the bytes do *not* live.** How big a record is, and where each field
sits, are the target's answers, read through `AbiLayout` at the codegen
boundary — see *Measuring a promised layout* below. A second computation of
the same number on the sema side would be a table to keep in step with the
thing that decides, and a `sizeof` that disagreed with the emitted struct is
the most expensive shape of bug this compiler can produce.

---

## `field_inline` — the child in the parent

An Axle class is a reference type, so `class Pair { a : Wrap; b : Wrap; }` is
three allocations and two indirections: the pair, and a separate `Wrap` behind
each field.

When the children live and die with the parent, which is what an `own` field
*means*, those two trips to the allocator buy nothing. Every `p.a.value` also
carries a dependent load, where a fixed offset would do.

```text
  as declared                          as inlined
  Pair ──► Wrap   (own allocation)     Pair { Wrap a; Wrap b; }   one allocation
       ──► Wrap   (own allocation)     p.a.value = fixed offset of the field
```

The analysis decides **eligibility only**. The layout change reads the set.
Keeping them apart is what makes the decision reviewable on its own: an
eligibility bug is a use-after-free, and it should not have to be read through
a layout diff to be seen.

### What codegen does with it

Through one reader, `read::class::inlined_child` (called directly, or through
`read::place::refuse_inlined_release` on a release operand), and nowhere else:

| Site | Without the fold | With it |
|---|---|---|
| `decl_types::map_field_types` | `ptr` | `%T.Child` by value — and bodies are emitted in topological order (`decl_types::body_order`), since LLVM cannot size a struct holding an opaque one |
| `mem::field` (read) | GEP, then load | the GEP **is** the value: a class value is its address |
| `assignment` (write) | allocate, then store the pointer | `alloc::construct_in_place` at the GEP — this is where the allocation disappears |
| `alloc::free` (`lower_free`, `lower_drop_owned_object`, `lower_drop_trait_object`) | `drop self.f` | an internal error: `field_inline` already deleted the statement, because a sub-object goes away with its parent |

An arena child folded into its parent registers no finalizer: `field_inline` clears it on the constructing node (`field_inline/fold.rs`), so the assignment path constructs the sub-object from the node as it stands. The same fold replaces every `Free`, `DropOwnedObject` and `DropTraitObject` over an inlined field (`HirStmtKind::released_object`) with an empty block, in a body and in an unwind-cleanup list alike (a constructor that raises after writing a folded child replays `drop self.f` on its unwind edge); codegen never skips one, it refuses.

A constructor's arguments are evaluated before the storage is obtained and
zeroed: `alloc::heap::lower_alloc` runs `evaluate_ctor_args`, then
`allocate_storage`, then `construct_into` (zero-init, RTTI tag, constructor).
An argument that reads the object being built, or that raises, therefore never
sees the cleared block.

### The gate

Every clause is stated as a reason to **refuse**, because that is the safe
direction — a field left alone costs an allocation, a field wrongly inlined is
a dangling pointer.

| Clause | Refuses |
|---|---|
| owned class field | `Shared<T>` / `Weak<T>` — a co-owner's handle would point into a parent it does not own |
| child is monomorphic (`ClassFacts::rtti` is `Tagless`) | a child addressable as a base whose layout the parent does not have |
| neither side stdlib / throwable / machine frame / `extern "C"` | the four frozen ABIs (`stdlib.bc`, `ExceptionPayload`, the coroutine frame, the C layout) |
| the child is no stdlib handle class | its value is an index into a runtime table, not storage to lay out in the parent |
| neither side is in a class hierarchy | a flattened layout shared with another class, and a base-typed field holding a subclass |
| every write gives it a **fresh** allocation | a value somebody else may still hold |
| the child has no destructor | an overwrite skipping a teardown the pointer field performed |
| never read except **through**, or *lent* | `return p.a`, `q.x = p.a`, `&p.a`, `p?.a`, `let w = p.a`, and the snapshot a field store takes of the displaced child to release it |
| no type cycle | a class containing itself by value — unbounded size |

The cycle filter (`gate::drop_cycles`) removes **one edge at a time**. It rebuilds
the graph after each removal, rather than dropping every field whose class lies on
a cycle.

Breaking a cycle leaves its remaining edges legitimate. Of a mutually referring
`A ↔ B`, one field still inlines.

"The class is on a cycle" is also coarser than "this field's edge is on a cycle".
With `A ↔ B`, `C ↔ D` and a field of `B` typed `C`, all four classes are on a cycle,
while that field's edge is on none.

Both divergences are pinned by the gate's unit tests.

```text
 A ↔ B  (mutual)        drop_cycles keeps one edge:  A ─► B   (B ─► A dropped)
 C ↔ D, plus B ─► C     the bridge lies on no cycle, so it survives
```

Three of these are less obvious than they look:

- **`p?.a` is refused in every position**, where `p.a` is admitted in a
  receiver's. The null-guarded read does not reach through: it loads the field
  into a slot and yields that slot's value, so the child's address is
  materialised even when the result is itself only reached through. A
  sub-object has no address to hand over. (`safe_field_narrow` rewrites `?.` on
  a provably non-null receiver back into a plain `Field` first, so only a
  genuinely nullable receiver reaches this clause.)
- **The write rule covers the literal too**, `T { a: … }`, not only
  `p.a = …`. That form cannot reach a candidate while **E0741** refuses
  brace-initialisation of a class — which is exactly why it is handled here:
  the clause holding it out lives in a diagnostic, not in this gate.
- **There is no "written exactly once" clause**, and there could not be:
  `ctor_inline` splices a constructor into its call site long before this runs,
  so the write that initialises a field is often not in a constructor by the
  time it is read. The destructor clause does that work instead — with nothing
  to release, a re-construction in place *is* a field overwrite.

### The one read that is not an observation

A container owning children earns a **synthesised destructor** whose body is
`drop self.a; drop self.b;` — it reads every owned field as a value. Taken as
an observation that refuses every field the feature exists for, since a class
with owned children is precisely a class with a destructor. It is not one: the
release is the operation inlining *deletes*. So `drop self.f` inside `C::__dtor`
where `C` declares `f` is exempt — and nothing broader is, because a
user-written `drop()` can hand the child anywhere.

### Lending: a child that is lent is not a child that escaped

A call that passes a child as its argument zero — `p.a.method()` — is the shape
a composition root produces: a class that owns its parts and hands them to
helpers. Treating every argument as a value that might be kept would refuse
exactly those calls, since most methods only borrow their receiver. The scan
asks the callee, per argument position, whether the argument can be retained.

The proof is two facts, both already computed and both conservative by default:

- **`nocapture` on the parameter** (`param_ref_attrs`): no copy of the pointer
  outlives the call.
- **`no_free` on the callee** (`nofree`, the `purity` table): the call,
  transitively, frees nothing.

The second is required *on top* of the first. `nocapture` permits a callee to
`free` the pointer it was handed, since destroying an object is not keeping a
copy of it. Against a pointer field that is a double-free the program already
had. Against a sub-object it is a `free` of an interior pointer, which is new
and worse.

An argument position where both hold is *lent*, not materialised, and the field
survives. Anything unresolvable (a trait dispatch, an indirect call, a native
shim with no body to walk) answers no on both, so the field is refused.

Both facts are read in `field_inline/scan.rs` (`nocapture` on the parameter's
`abi_attrs`, `no_free` on the function).

A large part of why this is safe at all is a check that runs long before:
**E0513** already refuses a plain borrowed parameter that escapes, so the
capture shapes that would matter cannot be written without `own`.

---

## `field_layout` — the packing

LLVM lays a struct out in the order it is handed the field types, inserting
whatever padding each alignment demands. Declaration order states how the
author reads the type, not how it should sit in memory, and the two disagree
often:

```text
struct M { a : i8; b : i64; c : i8; }
  as declared   { i8, i64, i8 }   24 bytes, 14 of them padding
  as packed     { i64, i8, i8 }   16 bytes, 6 of them padding
```

Sorting by descending alignment is the classic answer, and it is the whole algorithm.

Every field then sits at an offset its own alignment already satisfies. Padding
appears only once, at the end, instead of between fields.

A smaller record is more records per cache line. This makes it a memory-footprint
lever rather than an instruction-count one.

Declaration order breaks every tie, which is what makes the result
reproducible: two fields of the same rank must land in a fixed order, or the
layout would depend on the sort's internals and a rebuilt compiler could
disagree with a baked one.

### The rank is a heuristic, and its failure mode is benign

`align_rank` is a coarse, target-independent proxy, not the ABI's answer. That
belongs to `AbiLayout`, on the other side of the pipeline.

It does not need to be exact. Codegen emits whatever order the slots say, and
*every* access maps through the same table, so a mis-ranked field produces a layout
that is merely less dense.

**No ranking makes a program wrong, only fatter.** That asymmetry is what lets sema
decide this without owning the target's ABI.

The match still names every `HirType` variant, so a new type is ranked on purpose
rather than falling into the pointer-sized default.

### Exclusions

`is_stdlib_build`, every stdlib type in a user build, throwable classes,
machine frames, both ends of an inheritance edge, `HirProgram::layout_repr`
(below), and types of fewer than two fields (nothing to permute).

The reasons, one per row:

| Exclusion | Why |
|---|---|
| every stdlib type in a user build | layouts are frozen in the embedded `stdlib.bc` |
| throwable classes | the runtime's `ExceptionPayload` ABI |
| machine frames | an ABI shared with the coroutine runtime, which resumes a frame it did not lay out |
| a class that extends another, or is extended (`inheritance_chains`) | a derived object starts with its base's fields, in the base's order; permuting one of the two moves what the other reads |
| `HirProgram::layout_repr` | a declared layout is a promise to the other side of the FFI |
| fewer than two fields | nothing to permute |

Everything excluded is simply absent from the table, and absent is the
identity.

The two stdlib halves match. `field_layout::run` returns at once on
`HirProgram::is_stdlib_build`, and a user build skips every class in
`HirProgram::stdlib_classes`, so neither side permutes a layout the other reads.

Guard: the unit tests of `layout/field_layout/mod.rs`.

---

## `extern "C" struct` / `extern "C" class` — the exclusion the compiler cannot infer

Every other exclusion is a layout the compiler *knows* is frozen. A type whose
fields are read by code on the other side of the FFI boundary, at offsets that
side computed, looks exactly like any other type — nothing in the declaration
reveals it. So it is declared, the way an `extern "C" fn` declares that its *call*
crosses:

```axle
extern "C" struct SDL_Rect { pub x : i32; pub y : i32; pub w : i32; pub h : i32; }
```

It is the same marker as the one on a function, in a different position,
because it is the same statement: this belongs to the other side. One word to
learn, and the position says what it governs — a call there, a layout here.

`hir_builder::type_def` records the type in `HirProgram::layout_repr` at
the single point the declaration is read. The value is a
[`LayoutRepr`](/crates/0-base/axle_hir_core/src/ty/repr/layout_repr.rs) —
`C` for the marker alone, `CPacked` when `@layout(packed)` refuses the padding too —
and an absent entry is the ordinary, permutable layout. Both passes consult
it:

- `field_layout` never permutes such a type.
- `field_inline` refuses it on **both** sides of a field: an `extern "C"` parent
  because folding a child in moves every field after it, an `extern "C"` child
  because the sub-object would then sit at whatever offset the parent's packing
  gives it.

---

## What stays in declaration order

The slot is a **layout** fact. Field **indices** are unchanged: sema keeps
stamping `HirFieldExpr.index` in declaration order, the synthesised destructor
still releases fields in reverse declaration order, and the stdlib metadata
still exports them as written. Only codegen's final addressing consults the
permutation, through the single translation point
`ProgramCodegen::phys_field_index`.

## See also

- [`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md) — how codegen reads both tables
- [`../../memory/README.md`](../../memory/README.md) — the allocation tiers the inlining removes a trip to
- [`decision-journal.md`](decision-journal.md) — how a refusal is recorded

---

## `@layout(packed)`, and measuring a promised layout

`extern "C"` keeps declaration order and pads each field to its alignment —
what a C compiler does. `@layout(packed)` beside it refuses the padding as well:
every field sits immediately after the previous one and the record aligns to 1.
The two are the `LayoutRepr` variants `C` and `CPacked`. The only thing codegen
does differently about the second is the `packed` flag it passes to LLVM's
`set_body`, because LLVM takes that as a property of the type, not as an
arrangement it can be handed.

`@layout(packed)` without the marker is **E0751**. Padding is only observable to
something outside the program reading the bytes, so without the marker the
annotation gives up density for no audience.

`sizeof<T>()` and `offsetof(T, field)` lower to `HirExprKind::LayoutQuery` and
survive to codegen, where `axle_codegen_lowering::expr::layout_query` reads the answer
off `AbiLayout`. Sema decides **what may be measured**, not what it measures
to:

| Form | Accepts |
|---|---|
| `sizeof<T>()` | scalars, `ptr`, a static array of those, a record with a `layout_repr` |
| `offsetof(T, f)` | only the last of those |

Anything else is **E0752**. The rule is one sentence: *a number a program can
write down has to be a number the compiler is bound to keep.* An ordinary
record is arranged by the heuristic above, which is free to improve — so its
size is a decision, and publishing it would turn a density choice into a
compatibility promise nobody made. The refusal costs a declaration that has to
say `extern "C"`; accepting would cost a file format written against a number
the next release moves.

`offsetof` translates the declaration index through `phys_field_index`, the
same translation every field *read* goes through, so a measurement and a read
of one field cannot disagree about where it went.

Two further refusals keep a promise keepable, both in
`hir_checks/ffi/extern_layout.rs` (a whole-program check, because both questions
need the finished type table):

- **E0749** — a field with no C representation. A `string` is the runtime's
  `{ ptr, len }` pair, a class field is a pointer into a refcounted
  allocation: an offset to either is honest about *where* and wrong about
  *what*. A bounded integer (`i32<0..28>`) is refused too: the other side can
  write any value of the base, and the analyses would trust the window.
- **E0750** — an `extern "C" class` something inherits from. A class with a
  subclass earns the leading `__type_id` word, which shifts every field after
  it — and the declaration that breaks the promise is the subclass's, written
  elsewhere.

The schedule table holds the order: `field_inline` requires `rtti_layout`, and
`field_layout` requires `field_inline`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Written-exactly-once field initialisation | not a clause: `ctor_inline` splices constructors before this runs | destructor clause in `field_inline/gate.rs` |
| `p?.a` on a nullable receiver | refused: a sub-object has no address to hand over | `hir_passes/nullability/safe_field_narrow.rs` narrows only a proven non-null receiver |
| User-written `drop()` releasing an inlined child | refused: the child can escape into the drop body | `field_inline/gate.rs` destructor clause |
| Packing of a record with a declared layout | not done: `extern "C"` and `@layout(packed)` keep declaration order | `field_layout` skip on `HirProgram::layout_repr` |
| Measuring an ordinary record | refused (E0752): its size is a density choice, not a promise | `hir_builder/expr/layout_query.rs` |
