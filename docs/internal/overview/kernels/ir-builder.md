# IR construction kernel — guarded LLVM building

`axle_codegen_llvm_kernel` — the HIR-agnostic mechanism `axle_codegen` builds its lowerers on.

This page covers the builder, the guard it applies, and the proofs a memory access carries.

The crate is `#![deny(unsafe_code)]` — `deny` rather than `forbid` so exactly
the audited modules below can carry an `#[allow(unsafe_code)]`, each for an
operation no safe path reaches:

- `builder/mem/gep.rs` — inkwell marks `build_gep` / `build_in_bounds_gep` `unsafe`
- `builder/operators/flags.rs` — no constructor builds an `add` or `sub` carrying exactly the `nsw` / `nuw` a caller proved; `int_arith_flags` patches the bits on the instruction it just built, after checking its opcode
- `annotate/attributes/value_range.rs` — no inkwell constructor builds a constant-range attribute, so `range(iN lo, hi)` is created through `llvm-sys` from a `ValueRange`, whose one constructor refuses the empty, full and reversed sets LLVM rejects; `apply_fn_plan` screens the slot's width before attaching it
- `annotate/metadata/distinct.rs` — a self-referential node needs an operand rewritten in place
- `annotate/metadata/rewrite.rs` — a named metadata can be neither erased nor trimmed through LLVM's C API, so the strings a foreign toolchain left in `llvm.ident` are rewritten in place (`Module::overwrite_named_metadata_strings`, with `Module::rename_producer` as the producer-name door codegen calls after the fold)
- `module/ir_module.rs` — deleting a function is `unsafe` because a remaining operand would dangle
- `builder/values/symbol.rs` — clearing a function's personality function, which has no inkwell door (the item carries the grant)
- `module/fold/link_needed.rs` — the C surface of `link_shim.cpp`, for lazy bitcode loading and `Linker::LinkOnlyNeeded`, which have no C API
- `machine/lld.rs` — LLD's entry point is C++, so the call goes through a shim and reaching it is `unsafe`
- `machine/features.rs` — the backend's feature table has no C API, so it is read through the C surface of `feature_shim.cpp`

The choice each one settles is *where* the `unsafe` lives: in one audited kernel
module, or re-derived at every back-end call site. Centralising it keeps the
guarded surface whole with no exception carved out of it.

## One front door

Every implementation module is private, and the crate's surface is the
namespaces `lib.rs` publishes, each grouped by the job a name does. The
headings below name where code *lives*; they are not import paths.

Two front doors onto one crate is the defect that removes: a name reachable
through an implementation path but absent from every namespace was published by
nobody, and the two answers to "what does this crate deliver" drift apart with
nothing to compare them.

With one way in, narrowing a door to `pub(crate)` is a deletion the compiler
reports at every remaining call site. The raw GEP family, `switch` and
`branch_to_with` are not on the surface for that reason: no back end calls them,
and the guarded regions above them are the doors that are meant.

### Why namespaces rather than one flat list

A flat list leaves a call site nothing to keep. G-7 asks a free function to hold
its module the way `mem::take` does, because the module is the only thing in the
line that answers *where does this come from* — and `expect_int(v)` answered
nothing, reading as a helper of whatever file called it.

So the surface groups by job: `ir`, `regions`, `bounds`, `calls`, `downcast`,
`types`, `compare`, `widths`, `atomics`, `fp`, `word`, `prefetch`, `heap`,
`annotate`, `module`, `machine`.

The mechanisms that name no LLVM value at all — the caches, the release walk,
the builtin router — are a crate of their own:
[`codegen-core.md`](codegen-core.md). A free function or a const takes its
namespace — `downcast::expect_int(v)`, `types::int_type_of(ctx, kind)`,
`machine::DEFAULT_RELOC`.

A type keeps the bare name, because a type carries its own domain: `Addr`,
`FnBuilder`, `IntCmp`.

The grouping is by job: a caller asks *how do I name a type*, not *which file
holds the type family*, so `types` is one namespace over several modules and
`ir` one over several more.

## The tree follows the surface

Six namespaces are folders, and the folder's `mod.rs` is the namespace and
nothing else:

```
src/
├── lib.rs        wiring: the namespaces
├── ir/           who owns LLVM: the context, the cache identities
├── builder/      FnBuilder, and every door that needs its private state
│   ├── values/     what a program computes
│   ├── types/      the machine representation a value has
│   ├── blocks/     blocks, and the terminators that leave them
│   ├── operators/  computing on values
│   ├── mem/        reading, writing, addressing
│   ├── guards/     the guard, and the proof it mints
│   └── calls/      a call, and the signature it implies
├── regions/      control flow as regions
├── heap/         allocation as one unit
├── annotate/     attributes and metadata
├── module/       the translation unit
│   └── fold/       folding foreign code into it
├── machine/      from a module to a file
└── tests/        the same tree, mirrored
```

`builder/` is the one folder that is not a namespace. Its files add methods to
`FnBuilder` and read its private fields, which Rust grants only to the
descendants of the module that defines the type. Ten namespaces are fed from
it (`bounds`, `calls`, `downcast`, `types`, `compare`, `widths`, `atomics`,
`fp`, `word`, `prefetch`) and published from `lib.rs`.

`machine/` and `module/fold/` are the part only a driver reads: no lowerer
runs a pass, writes an object or folds bitcode.

The name `downcast` rather than `read` is deliberate: `axle_codegen` has a
`read` module of its own, and a namespace that shadows a back-end module a
caller also imports costs the caller an alias at every such file.

## `ir` — who owns LLVM

A back end holds no LLVM type. It holds a [`Context`], and everything it needs
comes out of that one root: `types()` for the type family, `open_module(name)`
for a translation unit, `open_builder()` for a builder, and `parse_ir(text,
label)` for a unit read back from bitcode. `Builder::ir()` is the only way to
reach a [`FnBuilder`], so the emitting surface is behind a door rather than
beside one.

That the root is a type of this crate rather than inkwell's is the whole
mechanism. `Wraps` — the trait carrying `wrap` in and `llvm` out — is
crate-private and sealed, so a back end cannot unwrap a value to reach the
dependency's surface, and cannot wrap one to get back in. The crossing exists
in exactly the places this crate writes it, and `axle_codegen` names `inkwell`
in neither its production code nor its manifest.

[`Context`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/ir/context.rs
[`FnBuilder`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/builder/fn_builder.rs

## `module` — `Module`, and the symbols it holds

[`Module<'ctx>`] is the translation unit: `declare_function` / `declare_global`
mint symbols, `function(name)` / `global(name)` read them back, `functions()` /
`globals()` walk them, and `ir_text` / `bitcode` / `verify` render or check the
whole.

`Linkage` and `TlsModel` are named enums rather than LLVM's, and `Linkage`
carries the five the back end emits — `External`, `Internal`, `Private`,
`AvailableExternally`, `LinkOnceOdr` — plus `Other` for a linkage a parsed unit
may hold and this crate never writes.

Collapsing the folding linkages into `External` would make every assertion about
a folded leaf vacuous, which is the reason the list is the emitted set and not a
convenient subset.

[`Function`] and [`Global`] are the symbol handles: `linkage` / `set_linkage`,
`section` / `set_section`, `param`, `blocks`, `address`, `text`, `is_unused`.
`Function::erase_if_unused` is the one that refuses: it deletes only a function
nothing names, because LLVM's precondition *is* that guard, and a caller holding
`delete` would carry the obligation to re-prove it at every site.

[`Module<'ctx>`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/module/ir_module.rs
[`Function`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/builder/values/symbol.rs
[`Global`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/builder/values/symbol.rs

## `builder` — `FnBuilder<'ctx, 'a>`

Holds the `Context` + `Builder` and exposes intention-named operations:

```
append / position / br / cond_br / unreachable / phi / alloca_in_entry / zero_of / …
```

### The guard: invalid-IR shapes rejected upfront

The guard that keeps generated IR well-formed: the invalid-IR shapes only a
downstream `module.verify()` would catch are refused up front as a typed
`IrError::Shape`:

- empty or type-mismatched φ, and a φ that names one predecessor twice with two different values
- any **second terminator** on an already-terminated block

### Fallible downcasts

The `expect_int` / `expect_float` / `expect_ptr` / `expect_struct` / `expect_vector`
downcasts are the fallible `IrResult` alternative to inkwell's panicking
`into_*_value()`: the caller states its operand-kind invariant and a mismatch
surfaces as the named `Shape` error, which `?` propagates.

`IrError::Shape { invariant, detail }` keeps both halves:
- `invariant: &'static str` — stable wording the back-end phrases its diagnostic around
- `detail` — datum only the kernel held: which symbol drifted, which slot exceeded arity

### `Addr` — the pointee type, stated once

An LLVM pointer carries no pointee type, so nothing about `store v, ptr` says
whether `v` is what that slot holds. Storing an `i8` into a slot laid out
`{ i1, i8 }` is well-formed IR: it writes one byte at the field's base and
leaves the rest as it was.

Nothing refuses it, nothing faults, and the program answers wrongly — only a
test that reads the value back can see it. The read side is the same shape:
`load i64` from a slot holding a pointer is valid IR under opaque pointers, and
reads whatever the address happens to hold.

`Addr<'ctx>` is a pointer together with the type it addresses, and
`FnBuilder::store_at` / `load_at` take one instead of a `(type, pointer)` pair.
The type is then stated **once, where the address is born**, and every access
takes it from there rather than restating it:

- `slot_in_entry(ty, name)` — an entry `alloca`, back as an `Addr` already.
- `element_addr` / `struct_gep` and the other address computations — each
  already knew the type it landed on, since it needed it to compute the offset.
  Carrying that answer forward in the value is what lets the access check
  instead of trust.
- The `ObjectHeaders` trait in `axle_codegen`
  (`axle_codegen_lowering/src/mem/object_header.rs`) names `array_len_field` /
  `array_cap_field` / `string_len_field`, and `shared_strong_field` with its two
  siblings — the header slots that sit *behind* a user-visible payload pointer.

  Offset and width come out of the same `axle_common::limits` block, so a
  hand-written offset beside a separately typed width cannot reach the wrong
  slot at the wrong width — a read that takes half a field and the bytes next to
  it, and that opaque pointers leave LLVM nothing to object to.

  `header_slot` is the checked primitive underneath: a slot not wholly inside
  the declared header is a typed refusal, not a walk into whatever precedes the
  buffer.
- `Addr::assume(ptr, holds)` — for a pointer the builder did not compute: a
  parameter, a global, a value a call returned. Named `assume` because the
  claim is the caller's, and named so it is one grep.

**What still states its type at the access, and why that is not a gap.** A
handful of loads and stores in the back end still pass a type alongside a
pointer, and they fall in three groups, none of which an `Addr` would improve.

The pointer may come from the HIR, its type being `type_mapper.map(&expr.ty)` —
computed at the site, so there is no earlier address to have carried it. The
store may target storage a `malloc` just returned, with no typed allocation to
ask.

Or the width is a language fact rather than an ABI one: a string's element is a
byte, and an exception's `message` is a pointer, which opaque pointers leave
nothing to disagree about.

What made the restatement dangerous was *distance* — a type declared far from
the access, free to drift from it — and that is the case the doors above
removed.

`load_int_at` / `load_ptr_at` finish the same thought on the read side. An
address already carries its pointee type, so the shape of what comes back is
settled before the load is emitted; answering the union and letting the caller
downcast asks the same question twice, and puts the invariant in a string at
each site that asks.

They refuse against the **address** rather than against a value that would have
been loaded anyway — the address is the thing that was wrong.

A mismatch between an address and the value stored through it is a typed
`Shape` refusal. A group of slots whose types are declared together (`ChunkSlots`'
base pointer and its `i64` offset cap) cannot be swapped at a call site, because
they do not have the same type.

### Widths come from a fact, not from a spelling

`FnBuilder` exposes `int_type(IntBits)` and no `i64_type()` / `i32_type()`,
and the difference is the whole of the rule. A width that arrives as a *value
of a width type* cannot name a width no target has, and a site that means "the
ABI's counter width" passes the `IntKind` the ABI states rather than re-typing
`64`. A width that arrives as a spelling checks against nothing.

The door is on the carrier because a lowerer holds one. Two other holders need
the same answer with no builder in reach: the metadata writer, which annotates
an instruction that already exists, and the back end's type mapper, which
settles a program's machine shapes long before there is a function to emit into.

[`Types`] is the family they get — every constructor, and nothing else the
context has — so the match over `IntBits` exists once and holding a context
stops being the way to reach a width.

A constant is minted on the representation that holds it for the same reason.
It has no position, so demanding a builder for one is what sends a caller
looking for the context again; `FnBuilder`'s constant doors are one line over
the representation's.

[`Types`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/builder/types/type_family.rs

What pays is narrower: a width that is an **ABI contract stated twice**.

The refcount counters, the exception class id, and the array and string headers
are each named once as an `IntKind` in `axle_common`, the neighbouring field's
offset derives from that same constant, and the kernel builds the LLVM type from
it — so the lowering site reads the width off what it is handed.

A width that is merely a `HirType`'s translation belongs to `HirTypeMapper`
instead, and a local `i1` predicate belongs to neither.

### Two doors for an integer constant, and the site picks

A length, an offset, a limit is a **value**: it means the number it says, and a
width that cannot hold it is a mistake. `1 << sign_pos`, an `int_min` mask, a
tag is a **bit pattern**: it means the bits it names, and a width that truncates
it is what the hardware does. The two want opposite answers from the same call,
and only the site that wrote the constant knows which it wrote.

| door | takes | a width that does not hold it |
|---|---|---|
| `const_exact(repr, value)` / `const_int(bits, value)` | an `i128` value | refused as a typed `Shape` error |
| `const_bits(repr, v, fill)` / `const_of_kind(kind, value)` | a `u64` pattern | truncates, as the pattern intended |

The checked door admits **either reading** of the width — `0xFF` and `-1` are
both eight-bit — because an LLVM integer type carries no signedness for the
caller to state. Refusing is the conservative direction: a rejected constant is
an error at the site that asked, while an accepted wrong one is a literal no
later pass has reason to question.

`SignFill::{SignExtended, Zeroed}` is the pattern door's second answer — what
fills the width *above* the pattern. It is not a property of the number: `0xFF`
at `i32` is `255` zero-filled and `-1` sign-extended, and both are constants
LLVM accepts.

An enum rather than a `bool` because the question has no name at the call site
otherwise (CONV-015), and because this is the direction that goes wrong quietly
— a mask filled with ones where zeroes were meant is a valid constant, and the
`and` that keeps those bits reports nothing.

`SignFill::of_signed` and `::from_signed` are the bridges for a site that
*computes* the answer rather than writing it: a negative literal's own sign, or
an `IntKind::is_signed` already in hand.

A site that needs "a one, as wide as this" asks `const_exact(value.repr(), 1)`: taking the width from the operand keeps a mask and the value it masks from drifting apart.

### Position scoping

**Emitting elsewhere in the function never moves the caller.** `alloca_in_entry`
and the `with_position_before` / `with_position_after` scopes run their
excursion on a *detached* builder.

Nothing saves and restores an insertion point, because inkwell exposes no
`get_insert_position`: `get_insert_block` yields the block and loses the
position within it, so a save/restore helper silently promotes a mid-block
caller to the end of its block.

`position_before` — the one operation that can leave a builder mid-block — is
therefore crate-private.

Two `axle_internal_lint` rules enforce the funnel:
- `raw-builder-in-codegen` — every IR op goes through `cg.ir()`, no raw `cg.mcg.builder`
- `axle_internal_lint` `panicking-downcast` — no panicking `into_*_value()` / `into_*_type()` in codegen

## `bounds` + `window` — the guard skeleton, and the proof it mints

One shape, three riders: a compare, a cold block that calls and never returns,
and an ok block execution resumes in.

- `FnBuilder::guard_split(bad, SplitLabels)` is the skeleton alone — the two
  blocks, the branch, and the fold of a compare that cannot be true (`None`,
  nothing emitted, the builder untouched).

  It leaves the builder **inside** the abort block and hands back a `GuardSplit`
  receipt; `resume_after_guard` consumes it to reach the ok path, so no caller
  has to name that block itself. A caller whose abort body is not one call takes
  this door. A block that already ends is refused before either block is
  appended.
- `FnBuilder::guard_condition(bad, GuardLabels, GuardAbort)` is that plus the
  one call-and-`unreachable` an abort that takes its arguments as data needs.
  The abort call is checked against its callee before the split, so a refused
  call leaves the function as it was.
- `FnBuilder::guard_index(idx, len, …)` is `guard_condition` with the single
  unsigned compare an index needs: `uge` covers both ends, because a negative
  index sign-extended to the pointer width reads as a huge unsigned value.
- `FnBuilder::guard_int_window(value, source, target, of, …)` is one
  `guard_condition` per bound the source can actually miss — which of them is
  needed is a question about the two `IntWindow`s, and how they are compared
  comes from the **source's** reading, because a negative `i32` must compare
  below a `u8`'s zero where an unsigned predicate reads it as very large.

  `IntWindow::holds_all_of` is the reading a caller uses to decline a guard that
  could never fire, before emitting anything.

- `FnBuilder::assume_int_in_range(assume, value, bounds, reading, labels)`
  states a proven interval to the optimiser in the value's own width and
  reading. `bounds` is an `IntBounds` (`IntBounds::new(lo, hi)` refuses an empty
  range up front).

  The bounds are checked against `IntWindow::signed` / `unsigned` of the value's
  width **before** anything is emitted: a bound the width cannot hold (`200` at
  a signed `i8`, `-1` at an unsigned one, anything at a width past 64 bits) or a
  non-integer value is an `IrError::Shape`.

  The predicate is `IntCmp::ordered(rel, reading)`, so a `u8` `255` is never
  compared as `-1`; a bound equal to the window's own edge emits nothing. The
  `llvm.assume` declaration stays with the caller, as for `prefetch`.

What the kernel deliberately does not decide: which symbol aborts and what it
is told (`GuardAbort` carries both as data, so no caller's error type reaches
here), and how cold the abort path is — the branches are handed back for the
caller to annotate, because that is a judgement about the program.

### `InBounds` — the claim as a value

`getelementptr inbounds` is a promise, not a description: claimed on an index
that can run past the allocation, the optimiser is entitled to fold against it,
including deleting a bounds check a few instructions later — a clean trap
becomes a wrong read. Carried as an `unsafe` block and a `// SAFETY:` paragraph naming the guard
above it, the obligation has nothing tying the two together: moving the guard
leaves the paragraph still reading true.

So the claim is a value, and so is its absence. `FnBuilder::element_addr` takes
an **`IndexProof`**, and the two arms route to different instructions:

- `IndexProof::Bounded(InBounds)` → `getelementptr inbounds`.
- `IndexProof::Unbounded { because }` → `element_gep_unchecked`, the GEP that
  claims nothing. The address is still formed — the program addresses it — and
  the optimiser is told nothing about the range.

That is what makes an unbacked `inbounds` **unrepresentable** rather than
merely discouraged: there is no path from a caller to the keyword that does not
pass through an `InBounds`, and there is somewhere honest for a caller with no
proof to go. A `&'static str` the caller writes is not evidence.

Three doors mint an `InBounds`, and each carries the index it is *about*:

- `guard_index` / `guard_condition` mint one by **emitting** the branch that
  makes the out-of-range path unreachable. That one cannot be forged.
- `InBounds::from_const_bound(idx, len)` is the kernel's own: it checks
  `idx < len` itself and returns `None` otherwise — a refusal, not a claim.
- `InBounds::assume_static(idx, reason)` asserts on the caller's behalf, for a
  bound settled before emission (a stamped element count, a length sema proved
  against). Named separately so every asserted claim is one grep.

The **index** field is not decoration. `guard_condition` mints a proof for any
condition a caller guarded — the narrowing window guard mints one for an
integer range check with no GEP near it — so a token with no identity could be
carried from there to an unrelated address and claim a bound nothing
established. `element_addr` compares the two and refuses a mismatch.

Each token also says **who vouches** for it: `InBounds::origin()` answers
`Guarded` (the kernel emitted the compare, or saw it fold to constant false),
`ConstChecked` (the kernel compared a constant with a constant) or `Asserted`
(the caller's word, `assume_static`).

What a token proves is an index against the *length its guard was given*.

Nothing the kernel can check ties that length to the allocation the address is
formed over: it sees SSA values, not allocation extents, and the base is
commonly re-loaded between the guard and the GEP, so binding the proof to the
base value would refuse correct code.

The association between a length and its buffer is a fact sema stamps
(`HirLenSource`), and the codegen site reads it.

## `word` — a word access into a byte buffer

`FnBuilder::word_out_of_range(index, len, bits)` is the span guard a 16-, 32- or
64-bit access needs: `index u>= len || len − index u< bytes`, never
`index + bytes`, which wraps near the top of the index's width and passes.

`load_word` / `store_word` form the address from a `WordSpan` — minted by
`WordSpan::guarded` from that guard's `InBounds` evidence, or by
`WordSpan::assumed(index, reason)` for a span proved before emission — through
`gep`'s `word_addr`, the one audited byte GEP.

The access is unaligned, and the door emits no metadata: it hands back the
access instruction (`WordLoad` for a read, the store for a write) for the caller
to tag with the buffer element's type through `stamp_byte_type_on_word` — never
the word's, which would tell the optimiser the byte accesses cannot see it.

A byte order other than the target's (`AbiLayout::byte_order`) swaps through a
`ByteSwap`, which only `WordShape::swap` mints from the access's order and the
target's — so the swap and the order cannot disagree.

The `llvm.bswap.iN` declaration stays module state, as every intrinsic's does:
the caller's closure declares it at `byte_swap_type`'s signature.

The control-flow shapes (a diamond, a counted loop, the two-way and tag-switch branches, a hot path, a synthesised function) are in [`ir-regions.md`](ir-regions.md). The call, metadata, attribute, target and emission doors are in [`ir-emission.md`](ir-emission.md).

Guard: `crates/3-codegen/axle_codegen_llvm_kernel/src/tests/`, which mirrors the source tree.

## Error mapping

`IrError` maps back to `CodegenError` through one `From` on the codegen side
(structural violations render via `error::msg::ir_shape_violation`).

The decision of *what* to emit stays in `axle_codegen`; the kernel only assembles
the IR it is told to.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Typed loads and stores that still pass a type beside a pointer | Left by design: the pointer comes from a HIR type computed at the site, from a `malloc` with no typed allocation, or from a language-fixed width (see `Addr`) | An `Addr` at the producing site, if one ever carries its type |
| `Linkage::Other` as a request | Read-back only: a caller cannot ask for it, and it has no LLVM spelling of its own | Not planned |

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`codegen-core.md`](codegen-core.md) — the back end's neutral core
- [`../crate-layout.md`](../crate-layout.md) — R-09 (L0 purity)
- [`ir-regions.md`](ir-regions.md) — the control-flow shapes each region opens and seals.
- [`ir-emission.md`](ir-emission.md) — the module, call, attribute and emission doors.
- `crates/3-codegen/axle_codegen_llvm_kernel/src/` — implementation, where each name on this page lives
