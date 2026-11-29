# IR construction kernel — guarded LLVM building

`axle_codegen_kernel` — the HIR-agnostic mechanism `axle_codegen` builds its lowerers on.

The crate is `#![deny(unsafe_code)]` — `deny` rather than `forbid` so exactly
the audited modules below can carry an `#[allow(unsafe_code)]`, each for an
operation no safe path reaches:

- `builder/gep.rs` — inkwell marks `build_gep` / `build_in_bounds_gep` `unsafe`
- `builder/flags.rs` — no constructor builds an `add` or `sub` carrying exactly the `nsw` / `nuw` a caller proved; `int_arith_flags` patches the bits on the instruction it just built, after checking its opcode
- `attributes/value_range.rs` — no inkwell constructor builds a constant-range attribute, so `range(iN lo, hi)` is created through `llvm-sys` from a `ValueRange`, whose one constructor refuses the empty, full and reversed sets LLVM rejects; `apply_fn_plan` screens the slot's width before attaching it
- `metadata/distinct.rs` — a self-referential node needs an operand rewritten in place
- `metadata/rewrite.rs` — a named metadata can be neither erased nor trimmed through LLVM's C API, so the strings a foreign toolchain left in `llvm.ident` are rewritten in place (`Module::overwrite_named_metadata_strings`, with `Module::rename_producer` as the producer-name door codegen calls after the fold)
- `ir_module.rs` — deleting a function is `unsafe` because a remaining operand would dangle
- `builder/symbol.rs` — clearing a function's personality function, which has no inkwell door (the item carries the grant)
- `link_needed.rs` — the C surface of `link_shim.cpp`, for lazy bitcode loading and `Linker::LinkOnlyNeeded`, which have no C API
- `lld.rs` — LLD's entry point is C++, so the call goes through a shim and reaching it is `unsafe`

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
nothing to compare them. With one way in, narrowing a door to `pub(crate)` is a
deletion the compiler reports at every remaining call site. The raw GEP family,
`switch` and `branch_to_with` are not on the surface for that reason: no back end
calls them, and the guarded regions above them are the doors that are meant.

### Why namespaces rather than one flat list

A flat list leaves a call site nothing to keep. G-7 asks a free function to hold
its module the way `mem::take` does, because the module is the only thing in the
line that answers *where does this come from* — and `expect_int(v)` answered
nothing, reading as a helper of whatever file called it.

So the surface groups by job: `ir`, `regions`, `unwinding`, `bounds`, `calls`, `downcast`,
`types`, `compare`, `widths`, `atomics`, `fp`, `word`, `prefetch`, `heap`, `annotate`,
`module`, `machine`, `caches`, `dispatch`. A free function or a const takes its namespace —
`downcast::expect_int(v)`, `types::int_type_of(ctx, kind)`,
`machine::DEFAULT_RELOC`. A type keeps the bare name, because a type carries its
own domain: `Addr`, `FnBuilder`, `IntCmp`.

The grouping is by job and not by source file because the two split for
different reasons. A file is one responsibility under a 450-line cap, which
makes `builder/` two dozen of them — a distinction no caller has a use for. A
caller asks *how do I name a type*, not *which file holds the type family*, so
`types` is one namespace over several modules and `ir` one over several more.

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

[`Context`]: ../../../../crates/3-codegen/axle_codegen_kernel/src/context.rs
[`FnBuilder`]: ../../../../crates/3-codegen/axle_codegen_kernel/src/builder/mod.rs

## `module` — `Module`, and the symbols it holds

[`Module<'ctx>`] is the translation unit: `declare_function` / `declare_global`
mint symbols, `function(name)` / `global(name)` read them back, `functions()` /
`globals()` walk them, and `ir_text` / `bitcode` / `verify` render or check the
whole. `Linkage` and `TlsModel` are named enums rather than LLVM's, and
`Linkage` carries the five the back end emits — `External`, `Internal`,
`Private`, `AvailableExternally`, `LinkOnceOdr` — plus `Other` for a linkage a
parsed unit may hold and this crate never writes. Collapsing the folding
linkages into `External` would make every assertion about a folded leaf vacuous,
which is the reason the list is the emitted set and not a convenient subset.

[`Function`] and [`Global`] are the symbol handles: `linkage` / `set_linkage`,
`section` / `set_section`, `param`, `blocks`, `address`, `text`, `is_unused`.
`Function::erase_if_unused` is the one that refuses: it deletes only a function
nothing names, because LLVM's precondition *is* that guard, and a caller holding
`delete` would carry the obligation to re-prove it at every site.

[`Module<'ctx>`]: ../../../../crates/3-codegen/axle_codegen_kernel/src/ir_module.rs
[`Function`]: ../../../../crates/3-codegen/axle_codegen_kernel/src/builder/symbol.rs
[`Global`]: ../../../../crates/3-codegen/axle_codegen_kernel/src/builder/symbol.rs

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
leaves the rest as it was. Nothing refuses it, nothing faults, and the program
answers wrongly — only a test that reads the value back can see it. The read
side is the same shape: `load i64` from a slot holding a pointer is valid IR
under opaque pointers, and reads whatever the address happens to hold.

`Addr<'ctx>` is a pointer together with the type it addresses, and
`FnBuilder::store_at` / `load_at` take one instead of a `(type, pointer)` pair.
The type is then stated **once, where the address is born**, and every access
takes it from there rather than restating it:

- `slot_in_entry(ty, name)` — an entry `alloca`, back as an `Addr` already.
- `element_addr` / `struct_gep` and the other address computations — each
  already knew the type it landed on, since it needed it to compute the offset.
  Carrying that answer forward in the value is what lets the access check
  instead of trust.
- The `ObjectHeaders` trait in `axle_codegen` (`hir_codegen/mem/object_header.rs`) names `array_len_field` / `array_cap_field` / `string_len_field`, and
  `shared_strong_field` with its two siblings — the header slots that sit
  *behind* a user-visible payload pointer. Offset and width come out of the
  same `axle_common::limits` block, so a hand-written offset beside a separately
  typed width cannot reach the wrong slot at the wrong width — a read that takes
  half a field and the bytes next to it, and that opaque pointers leave LLVM
  nothing to object to. `header_slot` is the checked
  primitive underneath: a slot not wholly inside the declared header is a
  typed refusal, not a walk into whatever precedes the buffer.
- `Addr::assume(ptr, holds)` — for a pointer the builder did not compute: a
  parameter, a global, a value a call returned. Named `assume` because the
  claim is the caller's, and named so it is one grep.

**What still states its type at the access, and why that is not a gap.** A
handful of loads and stores in the back end still pass a type alongside a
pointer, and they fall in three groups, none of which an `Addr` would improve.
The pointer may come from the HIR, its type being `type_mapper.map(&expr.ty)` —
computed at the site, so there is no earlier address to have carried it. The
store may target storage a `malloc` just returned, with no typed allocation to
ask. Or the width is a language fact rather than an ABI one: a string's element
is a byte, and an exception's `message` is a pointer, which opaque pointers
leave nothing to disagree about. What made the restatement dangerous was
*distance* — a type declared far from the access, free to drift from it — and
that is the case the doors above removed.

`load_int_at` / `load_ptr_at` finish the same thought on the read side. An
address already carries its pointee type, so the shape of what comes back is
settled before the load is emitted; answering the union and letting the caller
downcast asks the same question twice, and puts the invariant in a string at
each site that asks. They refuse against the **address** rather than against a
value that would have been loaded anyway — the address is the thing that was
wrong.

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
settles a program's machine shapes long before there is a function to emit
into. [`Types`] is the family they get — every constructor, and nothing else
the context has — so the match over `IntBits` exists once and holding a context
stops being the way to reach a width.

A constant is minted on the representation that holds it for the same reason.
It has no position, so demanding a builder for one is what sends a caller
looking for the context again; `FnBuilder`'s constant doors are one line over
the representation's.

[`Types`]: ../../../../crates/3-codegen/axle_codegen_kernel/src/builder/repr.rs

What pays is narrower: a width that is an **ABI contract stated twice**. The
refcount counters, the exception class id, and the array and string headers are
each named once as an `IntKind` in `axle_common`, the neighbouring field's
offset derives from that same constant, and the kernel builds the LLVM type
from it — so the lowering site reads the width off what it is handed. A width
that is merely a `HirType`'s translation belongs to `HirTypeMapper` instead,
and a local `i1` predicate belongs to neither.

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
LLVM accepts. An enum rather than a `bool` because the question has no name at
the call site otherwise (CONV-015), and because this is the direction that goes
wrong quietly — a mask filled with ones where zeroes were meant is a valid
constant, and the `and` that keeps those bits reports nothing. `SignFill::of_signed`
and `::from_signed` are the bridges for a site that *computes* the answer rather
than writing it: a negative literal's own sign, or an `IntKind::is_signed`
already in hand.

A site that needs "a one, as wide as this" asks `const_exact(value.repr(), 1)`: taking the width from the operand keeps a mask and the value it masks from drifting apart.

### Position scoping

**Emitting elsewhere in the function never moves the caller.** `alloca_in_entry`
and the `with_position_before` / `with_position_after` scopes run their excursion
on a *detached* builder. Nothing saves and restores an insertion point, because
inkwell exposes no `get_insert_position`: `get_insert_block` yields the block and
loses the position within it, so a save/restore helper silently promotes a
mid-block caller to the end of its block. `position_before` — the one operation
that can leave a builder mid-block — is therefore crate-private.

Two `axle_internal_lint` rules enforce the funnel:
- `raw-builder-in-codegen` — every IR op goes through `cg.ir()`, no raw `cg.mcg.builder`
- `axle_internal_lint` `panicking-downcast` — no panicking `into_*_value()` / `into_*_type()` in codegen

## `bounds` + `window` — the guard skeleton, and the proof it mints

One shape, three riders: a compare, a cold block that calls and never returns,
and an ok block execution resumes in.

- `FnBuilder::guard_split(bad, SplitLabels)` is the skeleton alone — the two
  blocks, the branch, and the fold of a compare that cannot be true (`None`,
  nothing emitted, the builder untouched). It leaves the builder **inside** the
  abort block and hands back a `GuardSplit` receipt; `resume_after_guard`
  consumes it to reach the ok path, so no caller has to name that block itself.
  A caller whose abort body is not one call takes this door. A block that
  already ends is refused before either block is appended.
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
  `IntWindow::holds_all_of` is the reading a caller uses to decline a guard
  that could never fire, before emitting anything.

- `FnBuilder::assume_int_in_range(assume, value, bounds, reading, labels)` states
  a proven interval to the optimiser in the value's own width and reading.
  `bounds` is an `IntBounds` (`IntBounds::new(lo, hi)` refuses an empty range up
  front). The bounds are checked against `IntWindow::signed` / `unsigned` of the
  value's width **before** anything is emitted: a bound the width cannot hold
  (`200` at a signed `i8`, `-1` at an unsigned one, anything at a width past 64
  bits) or a non-integer value is an `IrError::Shape`. The predicate is
  `IntCmp::ordered(rel, reading)`, so a `u8` `255` is never compared as `-1`; a
  bound equal to the window's own edge emits nothing. The `llvm.assume`
  declaration stays with the caller, as for `prefetch`.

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
(the caller's word, `assume_static`). What a token proves is an index against
the *length its guard was given*. Nothing the kernel can check ties that length
to the allocation the address is formed over: it sees SSA values, not
allocation extents, and the base is commonly re-loaded between the guard and
the GEP, so binding the proof to the base value would refuse correct code. The
association between a length and its buffer is a fact sema stamps
(`HirLenSource`), and the codegen site reads it.

## `word` — a word access into a byte buffer

`FnBuilder::word_out_of_range(index, len, bits)` is the span guard a 16-, 32- or
64-bit access needs: `index u>= len || len − index u< bytes`, never
`index + bytes`, which wraps near the top of the index's width and passes.
`load_word` / `store_word` form the address from a `WordSpan` — minted by
`WordSpan::guarded` from that guard's `InBounds` evidence, or by
`WordSpan::assumed(index, reason)` for a span proved before emission — through
`gep`'s `word_addr`, the one audited byte GEP. The access is unaligned, and
the door emits no metadata: it hands back the access instruction (`WordLoad`
for a read, the store for a write) for the caller to tag with the buffer
element's type through `stamp_byte_type_on_word` — never the word's, which
would tell the optimiser the byte accesses cannot see it. A byte
order other than the target's (`AbiLayout::byte_order`) swaps through a
`ByteSwap`, which only `WordShape::swap` mints from the access's order and the
target's — so the swap and the order cannot disagree. The `llvm.bswap.iN`
declaration stays module state, as every intrinsic's does: the caller's closure
declares it at `byte_swap_type`'s signature.

## `diamond` — the φ-join every region shares

`Diamond::seal` joins a 2-way split with a φ, handling the three live shapes —
both arms live, one, neither. It is **not a door**: it is `pub(crate)`
(`crates/3-codegen/axle_codegen_kernel/src/diamond.rs`), and every caller reaches
it through a region — `CondBranchElse::seal`, `CondGuard::seal` /
`CondGuard::seal_cond`, and `NullGuard`'s pair, each documented under its own
`cond_branch` section below. `FastPath::otherwise` hands back a
`CondBranchElse`, so the hot-path shape seals through the same one. A back end
names none of them.

The split is the point. Which shapes a φ can have is a property of LLVM and is
written once here; *which blocks the arms actually end in* is a property of the
lowering, and it is the half a hand-rolled copy gets wrong (see `cond_branch`
below for the three ways). Handing `Diamond::seal` an `(value, exit_block)`
pair directly is exactly the mistake the regions exist to remove, which is why
no caller outside this crate can.

## `call_args` — the arguments, and the signature they imply

A call assembled by hand keeps two lists: the values it passes, and the
parameter types it declares the callee with. The second is derivable from the
first — every LLVM value carries its type — so keeping both writes one fact
twice, and the two can disagree. Nothing is loud about it: a declaration built
from the wrong list is a valid declaration, and what LLVM eventually refuses is
a call against it, several layers from the site that mis-typed the argument.

`CallArgs` holds the values alone. `fn_type` / `fn_type_void` /
`shaped_fn_type` derive the parameter types on the spot and store nothing, and
`FnBuilder::call` takes the same value. So the two
lists become one, and the intrinsic sites that spell their parameters
beside their arguments — the bit family, the vector reduces, `fma`, the string
comparisons, the seeded hash — now declare exactly what they pass.

`mismatch_against` is the check that only becomes possible once the signature
comes from somewhere *else*: against a catalogue row, an argument of the wrong
width is a real disagreement, where against a signature derived from the
arguments it was a tautology. It answers with `ArgMismatch` — which argument,
and what the two sides declare — and leaves the sentence to the back end
(CONV-008).

`FnParams` is the same builder where there are no values yet: a function about
to be *defined*, whose parameter types come from the front end. It is what
`code_fn_type` takes, so the fat convention's trailing environment is still
appended in one place.

`Callee` is the other end of that convention: the resolved function value an
indirect call goes through, a variant per shape — `Thin` is the code pointer
alone, `Fat` carries the `{code, env}` pair. The environment is part of the
variant rather than a parameter beside a shape, so a fat call cannot be spelled
without it, and `Callee::shape()` derives the signature the call is made
against from that same variant.

What both remove from the back end is `BasicMetadataValueEnum` and
`BasicMetadataTypeEnum` — inkwell's words for "thing in an argument position",
which name nothing in the language being compiled. Together with `MdOperand`,
which gives a metadata node's operands a type of their own, `axle_codegen`
names neither.

## `metadata` — nodes, and the carrier that stamps them

`MdNode` is what LLVM will accept on an instruction, so handing a bare string
where a node was meant is a compile error rather than a runtime refusal. The
primitives underneath — `md_node` / `md_string` / `kind_id` / `set_metadata` —
are crate-private: reaching past `MdBuilder` would assemble a node the door
never checked and pair it with a kind chosen somewhere else.
`MdNode::distinct_self_referential` builds the one shape LLVM will not unique,
for the consumers that key on identity.

`MdBuilder` is the context carried as a receiver rather than passed as an
argument. Each primitive takes a `&Context`, so a back end that stamps metadata
threads one through every function that does — which is how `inkwell` stays
named in a module whose whole subject is `!range`. The carrier also collapses
the order every stamp repeats: build the operands, build the node, resolve the
kind, attach. `stamp` takes the kind and the operands together, so a node cannot
reach the wrong kind.

`MdOperand` is what those doors answer with. A node's operand and a call's
argument are the same inkwell enum and unrelated in meaning, so nothing but a
distinct type stops an operand list from being handed to a call; `MdNode::base_node`
answers the one question a caller asks back of a built node, which keeps the
operand-by-operand walk in this crate too.

Its three operand doors differ in **whose** width they state, which is the
distinction a bare constant loses. `int_operand` states the metadata's own
(`i64` for a byte count, `i32` for a hint count); `flag` the `i1` a boolean
property carries, which is not an `IntKind` because nothing in the language is a
bit wide; `int_operand_of_width` the annotated value's, for `!range`'s
endpoints. A wrong width here is silent all the way down — LLVM attaches it, the
module verifies, and the consumer reads a different number or skips the property
as unrecognised.

## `layout` — `AbiLayout`

Datalayout-driven size / alignment oracle a back-end queries for concrete `align N` /
`dereferenceable(N)` operands. It also answers the target's byte order
(`byte_order`), which a word access reads to decide whether its bytes swap.

## `dense_map` — `DenseMap`

Monotone-`u32`-keyed id → slot store the back-end's per-function binding state
rides instead of a `HashMap` (direct indexing for ids minted in order).

## `globals` — module-global definition

Module-global definition (`get_or_define_tls_global`), the linkage / storage-class
plumbing a back-end would otherwise open-code against inkwell. Get-or-define,
like the sibling `intrinsics::get_or_create_global`: a second call for one name
returns the first global instead of letting LLVM rename it `name.1` — two
thread-local slots where the caller means one is valid IR nothing else would catch.

`define_content_addressed` is the other door: a global whose identity is its
**contents**, so the linker may fold equal ones. It sets `constant`, `Private`
linkage and `unnamed_addr` together, and takes the initializer, because the fold
needs all four and a subset is reported nowhere — the binary is simply larger, or
wrong. `FnBuilder::global_string_ptr` marks its own global the same way, which is
how one interned-string site got the attributes and the other did not.

### The symbol a declaration is keyed on

Both doors key on a symbol *name*, so the name is the thing that must not be
built two ways. `get_or_declare_fn` / `get_or_create_global` guard the second
half — a name already declared at a different shape is a typed refusal rather
than a silent second spelling — and `int_intrinsic_symbol` owns the first, for
the one family where the name is computed: an `llvm.*` intrinsic overloaded on a
single integer type mangles as *stem* `.iN`.

That rule is LLVM's, not a back end's, which is why it lives here. A site that
formats the suffix itself can put a different width in the name than in the
signature it declares the intrinsic with, and LLVM reports that only at
`module.verify()` — far from the site that asked. The stems stay the back end's
(`axle_codegen::labels`, CONV-006); the join is the kernel's. An intrinsic
overloaded on two types (`llvm.fptosi.sat.i32.f64`) or on a vector
(`llvm.vector.reduce.fadd.v8f32`) mangles differently and keeps its own factory.

## `passes` — running the pass manager

`run_pipeline(module, machine, PassPipeline { spec, tail, merge_functions })`.
`PassBuilderOptions` is a mutable bag filled in before the run, so two sites
wanting the same pipeline can disagree about it silently; making the option part
of the request means a caller states the whole pipeline or none of it. `spec` is
LLVM's grammar (`default<O2>`, `globaldce`, …); `tail` is more of the same
grammar appended after it in the same run. An unparseable spec or tail comes back
as an `IrError`, never a panic. Which spec a level asks for stays in
`axle_codegen`: that is the Axle-side choice.

## `emit` — verify, then write

`verify_and_write(machine, module, EmitFormat, path)` verifies before it writes,
so an invalid module leaves nothing on disk. `EmitFormat` is `Object` or
`Assembly` — named here rather than taken from LLVM, because a caller states the
artefact it wants and never reaches for the backend's vocabulary to say it.

## `machine` — the target, and what a module records about it

`Machine` is the target machine every emit, pass and layout scrape runs
against, and `build_machine(triple, cpu, features, opt, reloc)` is its one
constructor. There is no code-model parameter: every caller wanted `Small`, and
a parameter no caller varies is a knob whose other settings nothing checks.
`MachineCache` memoises by `MachineKey` — every argument the constructor takes,
named rather than positional, because three of them are `String` and the
inversion the tuple invited is exactly what would serve one caller's machine to
another.

[`Reloc`] names the two relocation models that mean something to a link, out of
LLVM's four. The omitted pair is the reason the type exists: a link line asks
only *is this static* and treats every other answer as position-independent, so
`Default` or `DynamicNoPic` would put PIC flags on a link over code that is not,
and nothing between LLVM and the linker would report it. `OptLevel` is the same
shape for the pipeline's effort: a back end's `-Os` / `-Oz` are its own
vocabulary, so what crosses is only what LLVM has.

What a module records about its target lives here for the same reason:

- `pin_to_triple(module, triple)` installs the triple and its data layout. It
  runs on an **empty** module, because LLVM reads a load's ABI alignment from
  the layout in force *when the instruction is created* — a layout installed
  later leaves every already-built instruction carrying the alignments of
  whatever was in place before.
- `pin_reloc_flags(module, reloc, types)` stamps the PIC / PIE levels, and only
  for `Reloc::Pic`: a static build is position-*dependent*, and the flags would
  contradict the absolute relocations codegen emits. Idempotent, because a
  module flag is write-once and a second write is what `verify()` rejects.
- `records_pic(module)` reads that back.
- `host_triple` / `host_cpu` answer what the compiler is running on, and
  `ensure_backends_for(triple)` registers the backends a triple needs — called
  by every door above, so a back end never has to remember to.

[`Reloc`]: ../../codegen/binary/object-emit.md

## `builder::signature` — a function's shape, and the ABI row's

`nth_param` and `array_type_of` refuse what LLVM's `u32` cannot carry rather
than narrowing it; `abi_fn_type` turns an `abi::runtime_fn` row — `ParamTy` /
`ReturnTy`, which name no LLVM type — into the `FunctionType` a runtime extern
is declared with. It lives here because a caller assembling the parameter list
itself would import inkwell's type enums to do it.

## `builder::fp_flags` — the fast-math bundle

`FastMath` is LLVM's bitset, `Instruction::stamp_fast_math` (and `Value::stamp_fast_math`,
which is silent on a constant) puts it on an instruction that
accepts one. Which bundle a source-level floating-point mode has *earned* is
policy and stays in `axle_codegen`. Every refusal here resolves to fewer flags:
a missing flag costs a fold, while a flag the program has not earned lets LLVM
assume away a NaN and change what the program computes.

## `builder::ops` — `SyncScope`

A fence's scope is a two-variant type, not the `bool` LLVM's C API takes: the
two differ by whether other threads observe the ordering at all, which is the
whole question a fence is emitted to settle. The same door takes no `name`,
because a fence is void-typed and naming a void instruction is invalid IR. It
also refuses `Relaxed`, the one ordering of the five that orders nothing, which
LLVM rejects only at `verify()`.

## `builder::atomics` — ordered access to a cell

`Ordering` names the five orderings the back end emits (`Relaxed`, `Release`,
`Acquire`, `AcquireRelease`, `SequentiallyConsistent`); `Unordered` and
`NotAtomic` are absent because `atomicrmw` refuses them. The doors are
`atomicrmw` (`Add`, `Sub`, `Xchg`, answering the old value), `atomic_load`,
`atomic_store` and `cmpxchg`, which answers a `CmpxchgOutcome` — the old value
and a `Cond` for whether it was swapped — rather than LLVM's `{T, i1}` pair.

A pairing LLVM has no instruction for (a load that releases, a store that
acquires) is refused as an `IrError::Shape` at the door. `cmpxchg` takes one
ordering and derives the failure half from it, since a failure may not release.
An atomic access keeps its type's natural alignment and is never narrowed to
what allocated storage guarantees: an access less aligned than its width is not
atomic, so the alignment is the caller's contract.

### Three alignment doors for a plain load and store

A plain `load` / `store` claims the type's natural alignment, capped by
`claimable_align`. `load_unaligned` / `store_unaligned` claim none (`align 1`),
for an address the caller computed as a byte offset. Between them,
`load_aligned_to` / `store_aligned_to` state the alignment a front end *proved*
for the address. They take a `ProvenAlignment` rather than a number: the only
way to hold one is `ProvenAlignment::claim(bytes)`, which refuses anything that
is not a non-zero power of two and caps the rest with `claimable_align`. A
caller that mis-sums a proof therefore cannot make the kernel promise more than
any allocator on these targets returns — the over-claim that faults an aligned
move on a 16-aligned allocation. None of the three attaches alias or range
metadata; those are claims about the bytes, made elsewhere or not at all. The
guard is `tests::proven_alignment` in the kernel's suite, which reads the printed
instruction beside the claim-free door to catch a door that ignores its argument.

## `attr_plan` — attribute set as data

An LLVM attribute set as **data**, computed before it is applied. Attributes come
from many independent facts (purity, nullness, escape, allocation shape, calling
convention), and a back-end that attaches each one where it derives it ends up
with a stamping chain whose order is tacit and whose result can only be inspected
by parsing the printed IR back.

`FnAttrPlan` splits derivation from effect: deriving yields a value a test can
assert on, applying is one step. An attribute landing on the wrong parameter slot
reads identically to one landing on the right slot in a substring search — which is
why the plan is a value.

`apply_fn_plan` screens the whole plan before attaching anything, so a refused
plan leaves the function exactly as it was found rather than half-attributed.
What it can refuse is every operand LLVM would reject and only report at a
module-wide `verify()`: a parameter slot past the arity, and an `allocsize`
operand naming an argument the function does not have — the last being the one a
caller derives from a table rather than from the signature in front of it, which
is where an index and a declaration drift apart. A parameter's `align` operand is
not among them: the plan holds a `ProvenAlignment`, whose constructors refuse a
value LLVM has no encoding for before it can enter the plan. It also refuses the
one incoherence a plan can carry while every operand is well-formed: two
parameter entries claiming the same slot — the merge door `FnAttrPlan::param`
prevents it, but a literal aggregate reaches around it, and applying both lands
the later entry on top of the earlier. `AllocSizePlan::bytes` / `::elements` name
the two allocator shapes, because the two argument indices swap between them.

Attachment itself is `attributes/`, one file per question: `kind` the spellings
and their constructors behind the closed `AttrKind` enum, `effects` the
`memory(...)` summary, `align` the domain of an alignment operand, `declare` the
attachment on a declaration, `call_site` the attachment on a call. Closed rather
than a string means an LLVM spelling can never be a stray literal, which is the
failure that reads as an attribute silently doing nothing.

## `builder::abi64` — uniform i64 ABI boundary

One value decides both directions of a uniform `i64` ABI boundary. A runtime that
hands every result through one `i64` slot (a task handle, a resumed coroutine
result) needs a widen and a narrow that are exact inverses; written as two
independent `match`es, their drift is a value silently corrupted across a thread
boundary, surfacing far from the site that encoded it.

`Abi64Encoding` makes `widen_to_abi64` / `narrow_from_abi64` two projections of
one enum, so a new encoding is a compile error in both — reciprocity becomes a
property of the type instead of a convention.

## `counted_loop` — `for i in 0..bound`

Five blocks, two branches and an induction variable, as one value. The counter
slot is the caller's, because where a stack slot is allocated is a rule the
back-end owns: a walk may itself run inside a user loop, and only an
entry-block alloca survives that without growing the frame once per iteration.
`open` leaves the builder in the body with `iv()` live; `close` emits the latch
and reaches the exit. `#[must_use]`, because an open loop that is never closed
is a body with no way back.

## `loop_skeleton` — the blocks a source loop runs through

`LoopSkeleton::open` appends header, body, the optional update block and exit,
in that order, and wires nothing. It is not a `CountedLoop`: there is no counter
slot and no latch, because a `while`, a `do-while`, a `for` and a range loop each
branch their own way. What they share is the order the blocks exist in; appended
as each predecessor wants them, they would read in emission order, which dumps
as a different loop. The door refuses an open on a terminated block, or on no
function, before the first append, so a refused open leaves the function as it
found it. `update: None` appends no block.

## `unwind` — releasing an abrupt exit's debts down to a floor

A back end keeps stacks of what an abrupt exit owes — a lock, a buffer, a
`finally` body — and each exit leaves only the entries registered after its
target scope. `Floor` is the depth snapshot; `Pending` holds the entries above
it and releases them newest first. The walk is split from the stack because
releasing needs the caller's whole context mutably and that context owns the
stack: entries are lifted out first, `Pending::above` copying them and
`Pending::detach_above` removing them, then released against the context.

A detached set is the re-entrancy bound: while it runs, an exit emitted from
inside an entry sees only what lies below the floor, so a `finally` that itself
returns cannot release itself again. `reattach` puts the set back, on the error
arm too. `Termination` is the policy as data: `Ignore` releases every entry,
`StopWhen` ends the walk once the context reports the block ended, checked
before each entry, because an entry that ended the block supersedes the rest.
A floor at or past the length is an empty `Pending`; the first error ends the
walk and is returned.

## `compare` — the relation, and how the operands are read

LLVM packs two decisions into one token: `slt` and `ult` are the same relation
over the same bits, and the letter is a claim about the operands that nothing
checks. A wrong one verifies — a negative index read unsigned is a huge
positive that passes an upper-bound test — and nothing between there and the
binary says a word.

`IntCmp` splits them. Only an ordering carries a `Signedness`, because only an
ordering has one; equality is a single instruction either way, and a door that
asked for a reading there would be asking for an answer it discards. `FloatCmp`
is the same split over the axis floats have instead: one variant per source
operator, each carrying the NaN answer that operator means, since `==` answers
false on a NaN and `!=` answers true.

`Signedness` is one name for the question the counted loop's bound, the window
guard and every ordered comparison all ask. They pass the same value through,
so a reading proven at one door is the reading another reads.

## `cond` — the `i1` a branch is allowed to test

LLVM spells a predicate and an integer the same way — both are `iN`, and `br`
accepts any `i1` — so nothing in the type system stops a caller branching on the
low bit of a truncated `i64`. That is not a predicate; it is whatever the bottom
of some arithmetic left there. The IR verifies, the program runs, and it takes
the wrong arm exactly on the values where the low bit and the comparison
disagree.

`Cond` makes it unwritable instead of discouraged. It is minted only by
operations that *produce* a truth — `int_compare`, `float_compare`,
`ptr_compare`, `is_null`, `is_not_null`, `const_bool`, the overflow bit of
`call_overflow_intrinsic` — and consumed by the ones that need one: `cond_br`,
`select`, `guard_split`, and every region built on them. There is no conversion
from an integer, because no operation on integers *produces* a truth: the ones
that look like it (`and`, `trunc`) produce a number the caller then interprets,
and interpreting is what the type exists to stop being implicit.

Boolean combination stays inside the type — `cond_and`, `cond_or`, `cond_not` —
for the same reason: the combination of two truths is a truth, and sending the
caller through the integer `and` would be the one place the type could be
laundered without writing a word that reads wrong. They are branchless: the
short-circuiting `&&` of the source language is two blocks and a φ, not these.

`Cond::assume` is the one door in from outside, and it is named for what it is.
Two callers legitimately hold one: a `bool`-typed HIR expression, where sema
typed it and the mapper made it `i1`, and a runtime callee whose ABI declares it
answers `i1`. Codegen reaches it through `ProgramCodegen::lower_cond`, so the
first of those assumptions is stated once rather than at each `if`, loop and
guard.

`as_int` is the way back out, for the paths that *store* or *return* a predicate
rather than branch on it — a `bool` local, a `bool` return, a call argument. It
answers the same `i1`: an operation wanting a wider integer still has to widen
it, which is the cast it would have needed anyway.

When both arms of a guard are predicates, `CondGuard::seal_cond` and its
`NullGuard` twin answer a `Cond` rather than the union. There is no type
argument either: a predicate's is `i1` and nothing else. That closes the last
place a region hands out less than it knows. Passing the seal's answer through
`Cond::assume` would use the door meant for facts the kernel *cannot* see, for
one it has just held.

`select` and `blend` are separate for the same reason the type exists. LLVM
spells both with `select`, but a vector mask answers per lane and has no arm
taken or skipped — it is not a predicate, so it cannot be a `Cond`, and letting
one operation accept both would put the conflation back.

## `cond_branch` — the two-way branch on a condition

`CondBranch::open(cond)` appends the three blocks, emits the `cond_br` and
positions the builder in the `then` arm. `otherwise(then_value)` seals that arm
and hands back a `CondBranchElse` with the builder in the other one, and only
that closes: `seal(ty, else_value, label)` for the φ, `close()` for a region
that produces nothing.

Two types because there are two states, and the second is reachable only
through the first. A caller cannot close a region whose first arm it never
sealed — there is no value of the right type to call `close` on — so the "what
if `otherwise` was skipped" case has no runtime answer to get wrong, and the
one-armed shape is `CondGuard`'s alone.

`Diamond::seal` already owned the φ's live-shape cases — two live arms, one, or
neither. What `CondBranch` adds is the pair of exit blocks that φ is keyed on,
and that is the half a hand-rolled copy gets wrong:

| mistake | what LLVM reports |
|---|---|
| the φ names the arm's **entry** block, but the arm opened control flow of its own and ends elsewhere | a φ whose incoming block is not a predecessor — a malformed function |
| an arm that `return`ed is still given a branch to the join | a block with two terminators |
| an arm that `return`ed is still given a φ incoming | a φ operand with no reaching edge |

None of the three is visible at the arm. No region here asks the caller for a
block: one `FnBuilder::branch_to_with` reads the builder's position when the
arm is sealed, which is by construction the block the arm ends in, and answers
a `BranchOutcome` — an arm that terminated itself reads as the dead outcome,
with no edge and no value. All three regions call it, so they cannot answer
that question differently.

The condition, the values and the branch stay the caller's. The branch is
handed back by `CondBranch::branch` for a caller with a weight profile to
attach, the way `NullGuard::branch` does: which side is hot is a fact about the
program, and the kernel has none.

`CondGuard` is the one-armed form — `open` / fill / `close`, two blocks, no φ,
or `seal` for the version that answers a question. Two blocks and not three:
its skip edge branches straight to the join instead of through an empty `else`,
which LLVM would remove but a reader of a `-O0` dump would still have to
account for.

Which edge runs the work is a `GuardedEdge`, not a positional `bool`: at a call
site `true` says only that somebody chose, and a guard opened on the wrong edge
produces IR that verifies and runs the wrong body — the one failure here that
nothing downstream reports.

`NullGuard` is that guard with its condition and its edge already chosen
(`is_null`, `WhenFalse`), and it carries no mechanism of its own. A null test
reads as "skip when null", so spelling it `WhenTrue` would need an `xor` in the
IR for a symmetry nobody reads. Because the three share one implementation, the
refcount increment's valueless region and the decrement's value-producing one
are the same code with the same φ rules — which keeps the decrement
from tracking its own φ predecessor by hand.

## `fast_path` — a hot path whose preconditions share one fallback

`FastPath::open(fb, labels)` appends the fallback and the join and leaves the
builder where it is; `require(cond, next)` appends `next`, emits the `cond_br`
that reaches it when `cond` holds and the fallback otherwise, and positions the
builder in `next`.

`otherwise(fb, value)` seals the hot path, moves the fallback behind it, and
hands back a `CondBranchElse` positioned in the fallback. That region is the
one that closes the shape: its `seal(ty, fallback_value, label)` joins with the
φ, and its `close()` joins without one.

At one precondition that is exactly `CondBranch`. Past one it is not, and the
difference is why the sites that need it cannot use a two-way region: the second test
lives *inside* the first's then-arm, after work the first made safe, and its
false edge has to reach the region's `else` block. A two-way region hands that
block out only through `otherwise` — deliberately, because an arm branching
into its sibling is how a join ends up with a predecessor nobody planned for.
So the fallback is named once, at the open, and every test routes to it by
construction rather than through a block each step carries down.

`__string_clone` is the shape: three preconditions — a non-null source, a
payload under the allocation ceiling, an allocator that answered — and one slow
block that is the runtime shim, which owns the out-of-memory contract.

The blocks are re-ordered at the close. The fallback has to exist before the
first test can branch to it, so it is appended first and every later step lands
behind it; left that way the dump opens on the cold block and reads backwards.
`otherwise` sinks the fallback and the join behind the hot path, so the listing
is the order control takes. That is invisible to `verify()` and to every
assertion about the CFG, which is why it is held by a test on the block order
itself.

Each `require` answers the branch it emitted, the way `CondBranch::branch`
does: which edge is cold is a fact about the program — an exhausted arena
chunk, a null string argument — and the kernel has none.

## `tag_switch` — the `n`-way branch on a tag

`TagSwitch::open` remembers the block the builder sits in and appends the
continuation; `arm(tag)` appends a case block and positions the builder in it;
`close(default)` emits the `switch` **in the remembered block** and leaves the
builder at the continuation.

Three things go wrong when the shape is written by hand, and none of them is
visible in the source:

| mistake | what LLVM reports |
|---|---|
| the `switch` emitted in the last case rather than the block that dominates them | a malformed function — the cases are unreachable |
| a case block left without a branch to the continuation | a block with no terminator |
| a branch added to a case that already returned | a block with two terminators |

All three are reported by `verify()` far from the site that caused them, which
is the argument for one copy. The tag constants stay the caller's — only it
knows whether a case is a discriminant, a class id or an exception tag — and so
does the default arm: what an unmatched tag *means* is the dispatch's decision,
not the kernel's.

## `synth_fn` — a function the compiler invents, mid-lowering

A spawn thunk, a function-value adapter, a join-resume state machine: none of
them is in the source, each is built while a lowering is part-way through a
caller's body, and each is finished before that body resumes. `SynthFn::open`
takes a `SynthFnPlan` — symbol, signature, entry label, named rather than three
positionals of which two are strings that nothing would catch transposed.

Two properties, and both fail silently without the region.

**The caller's insertion point comes back.** `open` remembers the block the
builder was in and `close` returns to it. Forgotten, the caller's next
instruction lands in the helper's body: the lowering continues, the module
verifies, and the program computes something else. Nothing goes red — which is
why `close` consumes the region and the type is `#[must_use]`, so dropping one
instead is a compile error.

**The helper is never externally visible.** `Internal` linkage is decided here
rather than at each site, because the failure is not local: an `External` helper
survives `globaldce`, is interposable, and collides with the same-named helper of
another module.

What the region opens is the entry block and nothing else. The body is the
caller's to emit and to terminate, since what a synthesised function computes is
exactly the part the kernel cannot know.

## `identity` — `SsaId` / `LlvmTypeId`, what a cache is keyed on

A cache keyed on "the same GEP" or "the same struct type" needs *identity*, not
structure: two `getelementptr` instructions with equal operands are still two
instructions, and folding them into one slot hands a caller the value computed
for the other. LLVM already has that identity — the address it interns the value
or type at — and `value.ssa_id()` is the door onto it.

Two types rather than one `u64`, because a GEP key holds three at once: a base
pointer, an index, an element type. Transposing two compiles and returns the
address computed for a different GEP, and the third comes from LLVM's *type*
table while the other two come from its value table — two unrelated spaces whose
numbers can collide with nothing in a `u64` to say which is which. Neither type
hands its number back; comparing and hashing are all a cache does with it.

An identity is stable while the module lives and unique among live values, which
is all a per-block or per-function cache needs. It is **not** a name, not stable
across runs, and meaningless once the module is dropped — LLVM reuses the
storage, so an id outliving its value can collide with an unrelated one. That is
the one misuse this module cannot prevent, and the reason every cache built on it
is scope-bound (below).

## `scoped_cache` — scope-tagged memoisation

Scope-tagged value caches, invalidated without a hand-kept list. A back-end
memoises SSA values it has materialised, and each cache is valid only within a
scope: an entry made in one block is a wrong answer in a block that one does not
dominate, and an entry describing memory is a wrong answer after a call that may
have written through an alias.

Hand-written, that is one `.clear()` per cache at every invalidation point,
enumerated from memory — and a cache left out of one enumeration is neither a
compile error nor a failing test, it is a stale value reused across a block
boundary.

A cache wrapped in `BlockScoped` / `FnScoped` states its scope where the field
is declared, and `ScopedCacheSet` is asked instead of a list being recited. One
list survives — the `add` calls that build the set — and it is the one that can
be *counted*: `live_entries` and `registered` turn "is every cache wired in"
into a number, so the test asserts an equality rather than walking a third
enumeration of field names. `axle_codegen`'s `BlockCaches` is the consumer, and
a cache that is not a map, such as an `Option`, is counted like the others, so no
enumeration of maps can leave it out.

## Error mapping

`IrError` maps back to `CodegenError` through one `From` on the codegen side
(structural violations render via `error::msg::ir_shape_violation`).

The decision of *what* to emit stays in `axle_codegen`; the kernel only assembles
the IR it is told to.

## See also

- [`../kernels.md`](../kernels.md) — the L0 kernels overview
- [`../crate-layout.md`](../crate-layout.md) — R-09 (L0 purity)
- `crates/3-codegen/axle_codegen_kernel/src/` — implementation

## Limits / Uncabled

Every door this page describes was matched to a definition or to a kernel test. The kernel source under `crates/3-codegen/axle_codegen_kernel/src/` is where each name lives.

| Item | State | Where it would plug in |
|---|---|---|
| Typed loads and stores that still pass a type beside a pointer | Left by design: the pointer comes from a HIR type computed at the site, from a `malloc` with no typed allocation, or from a language-fixed width (see `Addr`) | An `Addr` at the producing site, if one ever carries its type |
| `Linkage::Other` as a request | Read-back only: a caller cannot ask for it, and it has no LLVM spelling of its own | Not planned |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The `[Types]` link targets `builder/repr.rs` | `Types` is defined in `builder/type_family.rs`; `repr.rs` does not define it | stale | `crates/3-codegen/axle_codegen_kernel/src/builder/type_family.rs`, `Types` |
| `ensure_backends_for` is called by every door above (`pin_to_triple`, `pin_reloc_flags`, `records_pic`, `host_triple`) | Only `build_machine` calls it; the other doors never do | wrong | `crates/3-codegen/axle_codegen_kernel/src/target.rs`, `ensure_backends_for` and `build_machine` |
| `abi_fn_type` turns an `abi::runtime_fn` row (`ParamTy` / `ReturnTy`) into the signature | It takes the kernel's own `AbiParam` / `AbiReturn`; the row is translated in codegen before the call | wrong | `crates/3-codegen/axle_codegen_kernel/src/builder/signature.rs`, `abi_fn_type`; `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/runtime_decl.rs` |
| `Cond::assume` has "two callers" that legitimately hold one | Its doc lists four grounds: a `bool` HIR expression through `lower_cond`, a runtime ABI answering `i1`, an LLVM intrinsic answering `i1` (mask reduce), a tagged nullable's present flag | missing | `crates/3-codegen/axle_codegen_kernel/src/builder/cond.rs`, `Cond::assume` |
| `attributes/` is one file per question: `kind`, `effects`, `align`, `declare`, `call_site` | The folder also holds `alloc_kind.rs`, `vector_variant.rs` and `labels.rs`, which the page does not describe | missing | `crates/3-codegen/axle_codegen_kernel/src/attributes/mod.rs` |
