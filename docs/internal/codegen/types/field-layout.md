# Field layout — where a field sits in its struct

**What.** The two decisions sema stamps about where a field lives: its slot in
the emitted struct body (a permutation), and whether a class-typed child is
stored **inside** its parent instead of behind a pointer.

**Why.** A struct's declared order is rarely its densest order, and an owned
child that never escapes its parent costs an allocation and an indirection for
nothing. Both are layout facts, so both are decided in sema and only *read* by
codegen. Codegen never recomputes a slot from the declaration.

**How.** `hir_analyses::layout` writes two side tables on `HirProgram`, keyed by
`TypeId`. `decl_types` emits the struct body in slot order, and every field
access maps its source index through one function, `phys_field_index`.

| Table | Stamped by | Read by |
|---|---|---|
| `field_slots: HashMap<TypeId, Vec<u32>>` | `hir_analyses::layout::field_layout` (`hir_analyses/layout/field_layout/mod.rs`) | `ProgramCodegen::phys_field_index`, the one translation point |
| `inline_fields: HashMap<TypeId, HashSet<FieldIndex>>` | `hir_analyses::layout::field_inline` | `read::class::inlined_child`, the one reader |
| `layout_repr: HashMap<TypeId, LayoutRepr>` | `hir_builder::type_def::layout_decl`, from `extern "<abi>"` and `@layout(packed)` | both passes, as the author's refusal; `decl_types`, for packing |

Absence is the identity in both directions. A type with no `field_slots` entry is
laid out in declaration order. A `(type, field)` pair absent from `inline_fields`
is a pointer field allocated separately. An un-run pass therefore reads as the
unoptimised answer, never as a wrong one.

```text
 hir_builder ──► layout_repr ──┐
                               ▼
 field_inline ──► inline_fields ──► decl_types::map_field_types ─► field types
 field_layout ──► field_slots ────► decl_types::permute ─────────► field order
                       │
                       └──────────► phys_field_index ◄── every field access
```

**`extern "C"` keeps declaration order; `@layout(packed)` beside it also removes padding.** `decl_types` sets the LLVM body packed when `read::class::layout_repr` says so. `@layout(packed)` without `extern` is **E0751**.

```
struct M { a : i8; b : i64; c : i8; }
  as declared   { i8, i64, i8 }   24 bytes, 14 of them padding
  as emitted    { i64, i8, i8 }   16 bytes
```

## Permutation

`field_layout` packs each type by descending alignment and records the
permutation in `HirProgram::field_slots`. `decl_types::permute` places each field
type at its stamped slot. A table that is not a permutation is refused with an
internal error, because two fields on one slot is a layout every access would
address wrongly, with no diagnostic.

Three properties hold this together:

- **One translation point.** `HirFieldExpr.index` is a `FieldIndex`, and counts in
  declaration order everywhere: sema, the synthesised destructor, the stdlib metadata.
  `ProgramCodegen::phys_field_index` (`types/rtti_tag.rs`) is the single place it becomes a slot. It
  composes two independent displacements: sema's permutation among the user
  fields, then the `__type_id` header in front of all of them
  ([`rtti-tag.md`](rtti-tag.md)). `class_header_slots` answers the header count as
  a fact instead of reading it off `phys_field_index(ty, 0)`.
- **Absent means identity.** A type sema declined to permute has no entry, and no
  entry *is* declaration order. An un-run analysis, or an excluded type, lays out
  exactly as before. A layout optimisation degrades to no optimisation, never to
  a wrong offset.
- **What is excluded, and why.**
  - stdlib types: their layout is frozen in the embedded `stdlib.bc`
    (`is_stdlib_build` in `field_layout`);
  - throwable classes: the runtime's `ExceptionPayload { message@0, type_id@8 }`
    ABI;
  - machine frames: an ABI shared with the coroutine runtime, which resumes a
    frame it did not lay out;
  - classes in an inheritance chain: a base's fields are flattened into the child,
    so one permutation would have to hold for both;
  - types with fewer than two fields, where there is nothing to reorder;
  - anything declared `extern "C" struct` / `extern "C" class`: the one exclusion
    the compiler cannot infer, because a type whose offsets C computes looks
    exactly like any other.

  The rank is a coarse, target-independent proxy. A mis-ranked field produces a
  layout that is merely less dense, because codegen emits whatever order the slots
  say and every access maps through the same table. No ranking makes a program
  wrong, only fatter. See [`../../sema/analyses/object-layout.md`](../../sema/analyses/object-layout.md).

Guard: `test_phys_field_index_applies_the_permutation_before_the_header_shift` (`types/rtti_tag_tests.rs`), `read/class/layout_tests.rs`.

## Inline children

A class-typed field is a pointer to a separate allocation, unless
`hir_analyses::layout::field_inline` proved the child is created by the parent and
never observed apart from it. In that case the parent holds it **by value**:

```
class Pair { a : Wrap; b : Wrap; }
  as declared   { ptr, ptr }              three allocations, two indirections
  as emitted    { %T.Wrap, %T.Wrap }      one allocation, one cache line
```

`read::class::inlined_child` is the single reader of that decision. Four sites
consult it:

- `decl_types::map_field_types` emits the child's struct type instead of a pointer;
- `mem::field` returns the GEP instead of loading through it, because a class
  value *is* its address, so a sub-object's value is its address in the parent;
- the assignment path constructs into that GEP instead of allocating;
- the drop statements for such a field are deleted upstream by `field_inline`,
  because a sub-object goes away with its parent; a release that still reaches
  `alloc/free.rs` is an internal error (`read::place::refuse_inlined_release`),
  since lowering it would hand the allocator an interior pointer.

The set is per program and user-only. Stdlib types, throwables, machine frames,
`extern "C"` types and anything in a class hierarchy are excluded. An absent entry
is the pointer field every class had before.

### Bodies are emitted in topological order

A Phase-1 opaque struct is a good *pointee*, which is what makes mutual recursion
work. It is not a member LLVM can size. `decl_types::body_order` walks the inline
edges, which `field_inline` already proved acyclic, and the payload types of enum
variants, whose storage is measured from them. A child's body therefore exists
before its parent references it.

## See also

- [`type-mapping.md`](type-mapping.md) — the `Repr` each type maps to, and where the struct bodies come from
- [`rtti-tag.md`](rtti-tag.md) — the header slot that shifts every user field of a class
- [`../pipeline/overview.md`](../pipeline/overview.md) — pass 1 declares the bodies this page orders
- [`../../sema/analyses/object-layout.md`](../../sema/analyses/object-layout.md) — the sema side of both decisions
