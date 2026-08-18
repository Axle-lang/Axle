# `field_inline` + `field_layout` — where a field sits, and whether the child sits inside

Two analyses, one decision in two halves: **which owned children live inside
their parent**, then **what order the remaining fields are laid out in**. They
run in that order and the second reads the first, because a child that moved
inside is a struct with its own alignment, not the pointer its type spells.

Both store a **side table whose absent entry is the identity**. A type neither
pass touched is laid out exactly as declared, which is what makes an excluded
type, a skipped pass, or a disabled feature cost density and nothing else.

| Pass | Writes | Read by |
|---|---|---|
| `hir_analyses/field_inline/` (`gate` + `scan`) | `HirProgram::inline_fields: HashMap<TypeId, HashSet<u32>>` | `read::class` (codegen) |
| `hir_analyses/field_layout.rs` | `HirProgram::field_slots: HashMap<TypeId, Vec<u32>>` | `read::class::field_slots` (codegen) |

Schedule position: after `rtti_layout`, which is where `tagless_classes` — the
set of classes whose RTTI tag provably can never be read — becomes available.
`field_inline` needs it; `field_layout` needs `field_inline`.

---

## `field_inline` — the child in the parent

An Axle class is a reference type, so `class Pair { a : Wrap; b : Wrap; }` is
three allocations and two indirections: the pair, and a separate `Wrap` behind
each field. When the children live and die with the parent — which is what an
`own` field *means* — that is two trips to the allocator that buy nothing, and
a dependent load on every `p.a.value` where a fixed offset would do.

The analysis decides **eligibility only**. The layout change reads the set.
Keeping them apart is what makes the decision reviewable on its own: an
eligibility bug is a use-after-free, and it should not have to be read through
a layout diff to be seen.

### What codegen does with it

Through one reader, `read::class::inlined_child`, and nowhere else:

| Site | Without the fold | With it |
|---|---|---|
| `decl_types::map_field_types` | `ptr` | `%T.Child` by value — and bodies are emitted in topological order, since LLVM cannot size a struct holding an opaque one |
| `mem::field` (read) | GEP, then load | the GEP **is** the value: a class value is its address |
| `assignment` (write) | allocate, then store the pointer | `alloc::construct_in_place` at the GEP — this is where the allocation disappears |
| `stmt::dispatcher` (`Free`) | `free(self.f)` | nothing: a sub-object goes away with its parent |

One ordering is load-bearing and only appears on this path: the constructor's
**arguments are evaluated before the storage is zeroed**. Over a fresh
allocation the order is unobservable; over a live sub-object,
`self.a = new Wrap(self.a.value + 1)` reads the very bytes the memset is about
to clear.

### The gate

Every clause is stated as a reason to **refuse**, because that is the safe
direction — a field left alone costs an allocation, a field wrongly inlined is
a dangling pointer.

| Clause | Refuses |
|---|---|
| owned class field | `Shared<T>` / `Weak<T>` — a co-owner's handle would point into a parent it does not own |
| child is monomorphic (`tagless_classes`) | a child addressable as a base whose layout the parent does not have |
| neither side stdlib / throwable / async frame / `native` | the four frozen ABIs (`stdlib.bc`, `ExceptionPayload`, the coroutine frame, the C layout) |
| neither side is in a class hierarchy | a flattened layout shared with another class, and a base-typed field holding a subclass |
| every write gives it a **fresh** allocation | a value somebody else may still hold |
| the child has no destructor | an overwrite skipping a teardown the pointer field performed |
| never read except **through**, or *lent* | `return p.a`, `q.x = p.a`, `&p.a`, `p?.a`, `let w = p.a` |
| no type cycle | a class containing itself by value — unbounded size |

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
`free(self.a); free(self.b);` — it reads every owned field as a value. Taken as
an observation that refuses every field the feature exists for, since a class
with owned children is precisely a class with a destructor. It is not one: the
release is the operation inlining *deletes*. So `free(self.f)` inside `C::__dtor`
where `C` declares `f` is exempt — and nothing broader is, because a
user-written `drop()` can hand the child anywhere.

### Lending: a child that is lent is not a child that escaped

`p.a.method()` — a call with the child as argument zero — was refused outright,
on the grounds that "most methods only borrow their receiver" is not a proof and
the retention question belonged to an analysis this one did not have. That
refusal is what made the feature miss the shape it exists for: a class owning
its parts and passing them to helpers is a composition root, and there was not
one hit across the whole demo corpus.

The proof did exist, in two pieces, both already computed and both conservative
by default:

- **`nocapture` on the parameter** (`param_ref_attrs`) — no copy of the pointer
  outlives the call.
- **`no_free` on the callee** (`nofree`) — the call, transitively, frees
  nothing. Required *on top*: `nocapture` permits a callee to `free` the pointer
  it was handed, since destroying an object is not keeping a copy of it. Against
  a pointer field that is a double-free the program already had; against a
  sub-object it is a `free` of an interior pointer, which is new and worse.

An argument position where both hold is *lent*, not materialised, and the field
survives. Anything unresolvable — a trait dispatch, an indirect call, a native
shim with no body to walk — answers no on both, which is the old behaviour
exactly.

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

Sorting by descending alignment is the classic answer and the whole algorithm:
every field then sits at an offset its own alignment already satisfies, so
padding appears only once, at the end. A third off `M` is a third more of them
per cache line — an L2/L3 lever, not an instruction-count one.

Declaration order breaks every tie, which is what makes the result
reproducible: two fields of the same rank must land in a fixed order, or the
layout would depend on the sort's internals and a rebuilt compiler could
disagree with a baked one.

### The rank is a heuristic, and its failure mode is benign

`align_rank` is a coarse, target-independent proxy, not the ABI's answer — that
belongs to `AbiLayout`, on the other side of the pipeline. It does not need to
be exact: codegen emits whatever order the slots say and *every* access maps
through the same table, so a mis-ranked field produces a layout that is merely
less dense. **No ranking makes a program wrong, only fatter.** That asymmetry
is what lets sema decide this without owning the target's ABI.

### Exclusions

`is_stdlib_build`, every stdlib type in a user build (layouts frozen in the
embedded `stdlib.bc`), throwable classes (the runtime's
`ExceptionPayload { message@0, type_id@8 }` ABI), `async fn` frames (an ABI
shared with the coroutine runtime, which resumes a frame it did not lay out),
`HirProgram::frozen_layout_types` (below), and types of fewer than two fields
(nothing to permute).

Everything excluded is simply absent from the table, and absent is the
identity.

---

## `native struct` / `native class` — the exclusion the compiler cannot infer

Every other exclusion is a layout the compiler *knows* is frozen. A type whose
fields are read by code on the other side of the FFI boundary, at offsets that
side computed, looks exactly like any other type — nothing in the declaration
reveals it. So it is declared, the way a `native fn` declares that its *call*
crosses:

```axle
native struct SDL_Rect { pub x : i32; pub y : i32; pub w : i32; pub h : i32; }
```

The spelling reuses `native` rather than minting a keyword, because the meaning
is the same one in a different position: this belongs to the other side.

`hir_builder::type_def` records the type in `HirProgram::frozen_layout_types` at
the single point the declaration is read. Both passes consult it —
`field_layout` never permutes such a type, and `field_inline` refuses it on
**both** sides of a field: a `native` parent because folding a child in moves
every field after it, a `native` child because the sub-object would then sit at
whatever offset the parent's packing gives it.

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
