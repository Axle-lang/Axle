# axle_codegen_kernel — L0 LLVM IR construction kernel

The low-level, **HIR-agnostic** mechanism on which `axle_codegen` builds
its lowerers. It owns the raw LLVM plumbing a back-end repeats — behind a
small carrier that exposes intention-named operations.

Depends on `inkwell`, and on the **mechanism** half of `axle_common`:
`IntKind` / `IntBits`, the vocabulary of a machine integer, which names no
language. It reads none of that crate's policy — `limits` states where a field
of an Axle object lives, `abi` names Axle's runtime symbols, and both stay
above. It references no HIR / Axle type (`HirProgram`, `HirExpr`, …). All three
halves are enforced by `tools/watchdogs/check_l0_purity.sh` (rule R-09), with
`tools/watchdogs/check_layers.sh` pinning the edge itself.

## What belongs here

**Any LLVM mechanism that names no Axle type.** `axle_codegen` does not depend
on `inkwell` at all, so a mechanism it needs is a door this crate is missing —
the back end reads stamped HIR fields and chooses shapes, and never re-derives
how to call an intrinsic. The test is mechanical: if the code would still make
sense to a back-end for a different language, it belongs here.

`axle_internal_lint`'s `raw-builder-in-codegen` protects that boundary: every
codegen IR op goes through this crate's guarded `FnBuilder` (via `cg.ir()`), and
a raw `cg.mcg.builder` use — re-implementing an op this crate already exposes,
such as `extract_value` / `int_add` / `int_compare` / `is_null` — is rejected.
The rule is asked of the syntax tree rather than of the text: a text scanner is
written against one spelling of a shape, and rustfmt produces another by
splitting a chain across lines, so a reformatted violation reads as compliance.
Its fixtures are in
[`crates/7-dev/axle_internal_lint/tests/passes.rs`](../../7-dev/axle_internal_lint/tests/passes.rs).

## `unsafe`

`#![deny(unsafe_code)]`, with nine audited `#[allow]`s in production —
`builder/gep.rs`, `builder/flags.rs`, `builder/symbol.rs`,
`attributes/value_range.rs`, `metadata/distinct.rs`, `metadata/rewrite.rs`,
`ir_module.rs`, `lld.rs`, `link_needed.rs` — and no others. (`src/tests/gep.rs` carries one too, to
exercise the `unsafe fn` GEP family the first of them owns.)

Each covers an operation LLVM offers no safe path to, and each is here rather
than in the back-end for the same reason: the alternative is every call site
re-deriving the same raw plumbing behind its own `// SAFETY:` note.

- **`builder/gep.rs`** — inkwell marks `build_gep` / `build_in_bounds_gep`
  `unsafe` because nothing in the type system keeps the computed address inside
  the allocation. That proof belongs to the caller and **no wrapper can
  discharge it**, so the GEP family stays `unsafe fn` and propagates the
  obligation. What it owns is the mechanism: the block-position guard, the
  `IrError` mapping, one place where the contract is written down.
- **`builder/flags.rs`** — no inkwell constructor builds an `add` carrying both
  `nsw` and `nuw`, so the flag bits are set through `llvm-sys` after the
  instruction is built, guarded by an opcode check.
- **`attributes/value_range.rs`** — inkwell has no constructor for a
  constant-range attribute, so `range(iN lo, hi)` is created through `llvm-sys`
  from a `ValueRange`, whose only constructor refuses the empty, the full and the
  reversed set that LLVM's verifier rejects.
- **`metadata/distinct.rs`** — a `distinct !{<self>, …}` node needs operand 0
  rewritten in place, which inkwell exposes no constructor for.
- **`metadata/rewrite.rs`** — LLVM's C API cannot erase a named metadata or drop
  one of its operands, so the text a foreign toolchain left in `llvm.ident` is
  changed in place instead, through the same operand rewrite.
- **`ir_module.rs`** — deleting a function is `unsafe` because a remaining
  operand would dangle. `Function::erase_if_unused` is the safe door over it:
  LLVM's precondition *is* the use check, so proving it once here is what keeps
  every caller from re-proving it.
- **`lld.rs`** — LLD's entry point is C++, so the call crosses a shim and
  reaching it is `unsafe`. Driving the linker in-process is what keeps it from
  being a version other than the one the compiler was built against.
- **`link_needed.rs`** — lazy bitcode loading and `Linker::LinkOnlyNeeded` have
  no C API, so the fold by need crosses a second shim (`link_shim.cpp`), whose
  order handle `NeededFold` owns and frees exactly once.

Centralising `unsafe` is what `unsafe` encapsulation is for; `deny` rather than
`forbid` exists only to make those nine `allow`s expressible.

## The surface

Every implementation module is **private**. The crate's whole surface is the
namespaces `lib.rs` publishes, grouped by the job a name does rather
than by the file it lives in. An implementation
module a consumer could also import would be a second front door onto the same
crate: the two would answer differently about what is delivered, and a name
reachable by only one of them is a name nobody decided to publish. Keeping the
namespaces the only way in makes "what does this crate offer" a question with
one answer, and makes narrowing a door to `pub(crate)` a change the compiler
reports rather than a change nothing notices.

The namespaces are what lets a call site answer *where does this come from*. A
free function keeps its namespace the way `mem::take` does —
`downcast::expect_int(v)`, `types::int_type_of(ctx, kind)`,
`module::get_or_declare_fn(m, name, ty)` — while a type carries its own domain
and is written bare (`Addr`, `FnBuilder`, `IntCmp`), which is what G-7 asks of
each. A caller imports one line per namespace it uses.

| namespace | what it answers |
|---|---|
| `ir` | the carrier, and the values it hands back |
| `regions` | control flow as regions rather than blocks |
| `unwinding` | the entries of a LIFO stack above a depth floor, released newest first |
| `bounds` | the guard skeleton, and the proof it mints |
| `calls` | a call's operands, and the signature they imply |
| `downcast` | reading a value or an instruction back, fallibly |
| `types` | the LLVM types a back end names |
| `compare` | the relation, and how the operands are read |
| `widths` | reconciling two widths that have to meet |
| `atomics` | how far an operation synchronises |
| `fp` | the fast-math bundle, and its stamping |
| `prefetch` | the prefetch hint, as three independent axes |
| `heap` | allocation as one unit: call, attributes, refusal |
| `annotate` | attributes and metadata on what was emitted |
| `module` | defining and folding at module level |
| `machine` | target, its measures, optimisation, emission |
| `caches` | remembering a value, and the keys that find it again |
| `dispatch` | routing a builtin id to its lowering |

A namespace groups by job, not by source file: a file is one responsibility
under a line cap, which makes `builder/` two dozen of them, a distinction no
caller has a use for.

The five sections below walk those doors. A module name in them is the
name of a **private** file — it says where a thing is implemented and where to
go to change it, never how to import it; the door is always the namespace the
table above lists.

### The builder — `ir`, `types`, `compare`, `widths`, `atomics`, `fp`, `prefetch`

`builder/` is the crate's floor: `FnBuilder<'ctx, 'a>` holds the context and
the builder, and every op goes through it. The current function is derived
from the insert block, so acquiring one is cheap and infallible.

A back end holds none of LLVM's own types. `ir::Context` is the root it gets:
`types()` for the representation family, `open_module` for a translation unit,
`open_builder` for a builder whose `ir()` is the only way to a `FnBuilder`. The
crossing itself — `Wraps`, carrying `wrap` in and `llvm` out — is crate-private
and sealed, so a consumer can neither unwrap a value to reach the dependency's
surface nor wrap one to get back in.

What it buys is refusal. The invalid-IR shapes `module.verify()` would catch
downstream are rejected up front, in **every** build profile, as
`IrError::Shape`: an empty φ, a type-mismatched φ, a φ naming one predecessor
twice with two different values, and any second terminator on a block already
closed. Both φ builders — one-shot `phi` and two-phase `PhiSeal` — report a
given malformation in the same words.

It also types what LLVM leaves untyped. `Block`, `Cond`, `Addr` and `InBounds`
are opaque handles rather than raw inkwell values, so a branch takes a `Cond`
and not whatever integer is to hand, and an address carries the type it is read
at instead of leaving each load to restate one. What the handle buys is that the
assumption has a name and a place to be stated: `Cond::assume` and
`Addr::assume` are the doors a back end passes a bare value through, and
each call site says in one string why the value has the shape claimed. It is not
a proof — it is the difference between an invariant written down once and one
nobody wrote. The `expect_int` / `expect_float` / `expect_ptr` / `expect_struct` /
`expect_vector` downcasts are the `IrResult` alternative to LLVM's panicking
narrowing: the caller states its operand-kind invariant, and a mismatch
surfaces as the named `Shape` error instead of an abort.

Four of its families are worth naming. `SyncScope` says how far a fence
synchronises, and `fence` takes no name — a fence is void-typed, so naming one
is invalid IR, and a parameter whose only legal value is `""` is a trap the door
removes rather than documents. `FastMath` is LLVM's fast-math
bitset with its stamping: the layout, the opcode guard and the refusal that
guard licenses discarding, all in one place, while *which* bundle a source-level
floating-point mode has earned stays with the back end, because that names a
type only the language has. `Abi64Encoding` says how one value
crosses a uniform `i64` slot — a width plus an extension rule, a float bit
pattern, a pointer, or a boxed aggregate whose address travels — and
`widen_to_abi64` / `narrow_from_abi64` are two projections of that **one**
value, so the directions cannot drift apart into a corruption that crosses a
thread boundary and surfaces far from its cause. `IntWrapFlags` builds an
addition carrying exactly the no-wrap flags asked for, including the both-flags
form inkwell has no constructor for. `type_size_i64` / `type_align_i64`
normalise the ABI measures as `i64` operands, the SSA counterpart of what
`layout` answers as a compile-time number. `load_aligned_to` /
`store_aligned_to` are the memory doors that state an alignment a front end
**proved**, taking a `ProvenAlignment` rather than a number so neither can
over-claim. `assume_int_in_range`, with `IntBounds` and `RangeAssumeLabels`
(under `bounds`), states a proven integer range as `llvm.assume`; it refuses a
bound the value's width cannot hold, and equally a value its bound is a
constant proof against — an `assume(false)` is UB, not a hypothesis.

### The regions — `regions`

A region owns a control-flow shape end to end — its blocks, its branches, and
the φ that joins it. Each is `#[must_use]`, so an unsealed arm is a compile
error rather than a block LLVM rejects far from the site that built it.
Every one of them ends in the same private join, which decides on the **edges**:
a returning arm owes no incoming, and a dead pair ends in `unreachable` rather
than an empty φ.

| region | the shape it owns |
|---|---|
| `cond_branch` | two arms that rejoin (`CondBranch`), and one guarded body (`CondGuard` / `NullGuard`) |
| `fast_path` | a hot path whose n preconditions share one fallback, sunk behind the hot blocks so a dump reads in the order control takes |
| `counted_loop` | `for i in 0..bound` — header, latch and the `+1`, with the slot type checked against the bound |
| `loop_skeleton` | the header, body, optional update and exit of a source loop, appended in source order with no edge wired; refuses a terminated block before appending anything |
| `tag_switch` | the n-way branch on an integer tag |
| `synth_fn` | a function the compiler invents mid-emission: declared `Internal`, and the caller's insertion point **restored**, the step whose omission emits the caller's next instruction into the helper and still verifies |

### Releasing down to a floor — `unwinding`

An abrupt exit releases what was registered after its target scope was entered
and spares the rest. `Floor` is the depth snapshot, and `Pending` lifts the
entries above it off a stack — copied with `above`, or removed with
`detach_above` and owed back through `reattach` — then releases them newest
first with `run_top_down`. A floor at or past the stack's length is an empty
`Pending`, not an error. `Termination` is the policy, an enum rather than a
flag: `Ignore` releases every entry, `StopWhen(predicate)` ends the walk once
the context says the block ended, checked before each entry. A detached entry
is absent from the stack while it runs, so an exit emitted from inside it sees
only what lies below the floor.

### The guard, and the proof it mints — `bounds`, `calls`, `downcast`, `heap`

An indexed access is two acts that must not be spelled apart: the compare that
establishes the index is inside the allocation, and the address computation that
claims it is. `bounds` makes them one. `GuardSplit` is the skeleton — a compare,
a cold block that calls and never returns, an ok block execution resumes in —
and what it hands back is an `InBounds`, the claim minted by *that* guard about
*that* index. `IndexProof` is where it is spent: `element_addr` takes one, so an
`inbounds` GEP cannot rest on a compare about another index, and the arm that
rests on nothing is `IndexProof::Unbounded { because }`, which names its silence
and routes to the GEP that makes no claim. The asymmetry is why the proof is a
value and not a `bool`: an unguarded `inbounds` lets the optimiser fold against
a range nobody established, and a bounds check further down disappears — a clean
trap becomes a wrong read. `IntWindow` and `WindowGuard` are the same shape for
a narrowing cast, and `InBounds::assume_static` is the door for a claim the
front end proved rather than the guard, carrying the reason it was allowed. Each claim names its `ProofOrigin` (`Guarded`, `ConstChecked`,
`Asserted`), and what it proves is an index against the length its guard was
given, not the allocation the address is later formed over.

`calls` keeps a call's operands and its signature from being stated twice:
`CallArgs` holds the values and derives the parameter types from them, so the
two cannot disagree, and `FnParams` is that builder where there are no values
yet. `Callee` is the resolved function value a call goes through — a variant per
shape, the fat one carrying its environment, so the signature derived from it and
the operands it appends are one fact. `heap` is an allocation as one unit — the
call, its attributes and the null refusal — because an allocator call that skips
any of the three is the one that is wrong. `downcast` is how a value or an
instruction is read back fallibly, including `instruction_of`, which recovers the
instruction a metadata stamp attaches to.

### Types, attributes, metadata — `annotate`

`attr_plan` carries `FnAttrPlan` — one function's LLVM attribute set as
comparable data, so a back-end derives a plan and tests it by equality with no
LLVM context; `apply_fn_plan` is the single site that attaches one, and the one
that refuses an operand LLVM would reject. `attributes` is the raw attachment
beneath it, and `metadata` builds and attaches the nodes. A metadata stamp needs
no builder — it annotates an instruction that already exists — so `MdBuilder`
holds the context alone. `attributes` also owns the two operands whose validity
is decidable ahead of the attach: `ProvenAlignment`, an alignment a front end
*proved* (minted by `claim`, which refuses a non-power-of-two and caps at
`MAX_CLAIMABLE_ALIGN`, or by the total `from_exponent`), and `AllocFnKind`, the
`allockind` role mask built only from its named constants.

The answers that are *not* annotations leave by other doors, and are listed here
because they are what a reader of this section goes on to want: `layout` for
datalayout size and alignment, `identity` for turning an LLVM value or type into
a typed key a map can hold, and `strength_reduce` for a division's
magic-multiply constants — all three under `support` — plus `intrinsics`, the
get-or-declare-by-canonical-name registry, under `module`.

### Emission and linking — `machine`, `module`

`target` names the vocabulary of machine construction. LLVM offers four
relocation models; `Reloc` names the two that have a linker half, because a link
line asks only *is this static* and treats every other answer as
position-independent — a third value would put PIC flags over code that is not,
with nothing in between to report it. `emit`'s `EmitFormat` does the same for
the artefact kind, so a caller states which one it wants without reaching for
the backend's own spelling.

`emit` holds `verify_and_write`, the one place either codegen crate names
`TargetMachine::write_to_file` — it verifies and *then* writes, and returns both
durations rather than letting a caller run one without the other.
`write_to_file` accepts an invalid module, writes an object the linker takes,
and the build stays green until the program does not;
`axle_internal_lint` `object-emit-outside-door` gates the call, because a rule about
verifying has nothing to grep — the path that skipped it is the path with no
`verify` line to find.

`units` is the thread and `Context` mechanism behind building one program as
several object files. Each worker gets its own `Context` (LLVM's is not `Send`,
so no `Module` may cross a thread), and results come back **in unit order**
whatever order the workers finish in — the link line is a function of the
partition, not of the scheduler. Every failing unit is collected rather than
raced, and a worker that unwinds is reported by index instead of leaving the
build one object short.

`passes` runs LLVM's New Pass Manager: the back end decides *which* pipeline a
compile deserves — an optimisation level is an Axle-side choice — and hands over
a `PassPipeline` carrying the spec and every option the spec string does not,
so two sites wanting the same pipeline cannot disagree about the option bag one
of them forgot to set.

`link` folds one module into another, `link_bitcodes_by_need` folds only what a
module reaches of a set of blobs and lays it out as the whole fold would
([`docs/internal/codegen/pipeline/bitcode-fold.md`](../../../docs/internal/codegen/pipeline/bitcode-fold.md)),
`lld` drives the linker over a set of
objects, `redirect` points every call to one function at another, and
`native_ir` is the registry behind folding a named Rust leaf into the IR.
`Module::rename_producer` changes in place the producer string a folded foreign
blob left in `llvm.ident` — the one edit LLVM's C API allows to a named metadata.
`globals` carries `define_content_addressed` — a global defined `private
constant unnamed_addr`, the triple that lets the linker fold every definition
holding the same bytes. The initializer is part of the call for the same reason
the three attributes are one act: a `constant` claim nothing has yet made true
is as silent a defect as a missing `unnamed_addr`. `FnBuilder::global_string_ptr`
marks its own, because a C string is read and never compared by address, so
every one of them wants the fold. Beside them, `get_or_define_tls_global` and
`GlobalScope` — whether a
module-scope global is private to this module or one slot the whole binary
shares, plus the local-exec TLS model the binary-wide scopes pin. That
distinction only bites for *state* — an allocator cursor, a hash key — where two
`internal` copies agree on the symbol and disagree on the storage.

### Caches and dispatch — `caches`, `dispatch`

Not IR: the stores a back end would otherwise re-invent, and the keys that find
them again — an `SsaId` exists so a cache can key on a value LLVM gives no name
to, which is why the identities sit with the caches rather than with the types
they name. `builtins` is
`BuiltinDispatcher<C, A, V, E>`, the generic id → (arity, lowering) router: a
back-end registers each builtin with an `Arity` contract, then dispatches, and
the kernel validates the count and routes or hands back a shaped error.
`scoped_cache` invalidates a group of value caches by the scope each declares,
and its `live_entries()` is what makes a flush test honest — a cache missing
from the registration contributes nothing to the count, so the seeded-before
assertion fails and names the omission. `dense_map` is the vec-backed map for a
monotone `u32` key.

## Consumers

`axle_codegen` reaches this crate through `ProgramCodegen::ir()` and maps
`IrError` back to `CodegenError` via one `From` impl (structural
violations render through `error::msg::ir_shape_violation`). The decision
of *what* to emit — reading the HIR — stays in `axle_codegen`; this crate
only assembles the IR it is told to.
