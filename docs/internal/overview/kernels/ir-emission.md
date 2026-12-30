# IR emission — calls, metadata, attributes, the target and the file

**What.** The doors that turn a built function into an artefact: the arguments and signature of a call, the metadata a value carries, the attribute plan of a function, the target machine and what a module records about it, the pass pipeline, and the write to a file.

**Why.** Each of these carries a fact a wrong argument quietly corrupts: a call declared from a second list of types, a `!range` at the wrong width, an attribute landing on the wrong parameter slot, a pass spec set by a mutable bag, an object written from an unverified module. The kernel states each fact once and refuses what LLVM would only report later.

**How.** A call takes its values alone and derives the signature from them. Attributes are computed as data, screened, and only then applied. The target is built by one constructor, and the module is verified before any byte is written.

## `call_args` — the arguments, and the signature they imply

A call assembled by hand keeps two lists: the values it passes, and the
parameter types it declares the callee with. The second is derivable from the
first — every LLVM value carries its type — so keeping both writes one fact
twice, and the two can disagree.

Nothing is loud about it: a declaration built from the wrong list is a valid
declaration, and what LLVM eventually refuses is a call against it, several
layers from the site that mis-typed the argument.

`CallArgs` holds the values alone. `fn_type` / `fn_type_void` /
`shaped_fn_type` derive the parameter types on the spot and store nothing, and
`FnBuilder::call` takes the same value. So the two
lists become one, and the intrinsic sites that spell their parameters
beside their arguments — the bit family, the vector reduces, `fma`, the string
comparisons, the seeded hash — declare exactly what they pass.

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
where a node was meant is a compile error rather than a runtime refusal.

The primitives underneath — `md_node` / `md_string` / `kind_id` / `set_metadata`
— are crate-private: reaching past `MdBuilder` would assemble a node the door
never checked and pair it with a kind chosen somewhere else.

`MdNode::distinct_self_referential` builds the one shape LLVM will not unique,
for the consumers that key on identity.

`MdBuilder` is the context carried as a receiver rather than passed as an
argument. Each primitive takes a `&Context`, so a back end that stamps metadata
threads one through every function that does — which is how `inkwell` stays
named in a module whose whole subject is `!range`.

The carrier also collapses the order every stamp repeats: build the operands,
build the node, resolve the kind, attach. `stamp` takes the kind and the
operands together, so a node cannot reach the wrong kind.

`MdOperand` is what those doors answer with. A node's operand and a call's
argument are the same inkwell enum and unrelated in meaning, so nothing but a
distinct type stops an operand list from being handed to a call; `MdNode::base_node`
answers the one question a caller asks back of a built node, which keeps the
operand-by-operand walk in this crate too.

Its three operand doors differ in **whose** width they state, which is the
distinction a bare constant loses.

`int_operand` states the metadata's own (`i64` for a byte count, `i32` for a
hint count); `flag` the `i1` a boolean property carries, which is not an
`IntKind` because nothing in the language is a bit wide; `int_operand_of_width`
the annotated value's, for `!range`'s endpoints.

A wrong width here is silent all the way down — LLVM attaches it, the module
verifies, and the consumer reads a different number or skips the property as
unrecognised.

## `layout` — `AbiLayout`

Datalayout-driven size / alignment oracle a back-end queries for concrete `align N` /
`dereferenceable(N)` operands. It also answers the target's byte order
(`byte_order`), which a word access reads to decide whether its bytes swap.

## `globals` — module-global definition

Module-global definition (`get_or_define_tls_global`), the linkage / storage-class
plumbing a back-end would otherwise open-code against inkwell. Get-or-define,
like the sibling `intrinsics::get_or_create_global`: a second call for one name
returns the first global instead of letting LLVM rename it `name.1` — two
thread-local slots where the caller means one is valid IR nothing else would catch.

`define_content_addressed` is the other door: a global whose identity is its
**contents**, so the linker may fold equal ones. It sets `constant`, `Private`
linkage and `unnamed_addr` together, and takes the initializer, because the fold
needs all four and a subset is reported nowhere — the binary is simply larger,
or wrong.

`FnBuilder::global_string_ptr` marks its own global the same way, which is how
one interned-string site got the attributes and the other did not.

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
`module.verify()` — far from the site that asked.

The stems stay the back end's (`axle_codegen_lowering::labels`, CONV-006); the
join is the kernel's. An intrinsic overloaded on two types
(`llvm.fptosi.sat.i32.f64`) or on a vector (`llvm.vector.reduce.fadd.v8f32`)
mangles differently and keeps its own factory.

## `passes` — running the pass manager

`run_pipeline(module, machine, PassPipeline { spec, tail, merge_functions })`.
`PassBuilderOptions` is a mutable bag filled in before the run, so two sites
wanting the same pipeline can disagree about it silently; making the option part
of the request means a caller states the whole pipeline or none of it.

`spec` is LLVM's grammar (`default<O2>`, `globaldce`, …); `tail` is more of the
same grammar appended after it in the same run. An unparseable spec or tail
comes back as an `IrError`, never a panic. Which spec a level asks for stays in
`axle_codegen`: that is the Axle-side choice.

## `emit` — verify, then write

`verify_and_write(machine, module, EmitFormat, path)` verifies before it writes,
so an invalid module leaves nothing on disk. `EmitFormat` is `Object` or
`Assembly` — named here rather than taken from LLVM, because a caller states the
artefact it wants and never reaches for the backend's vocabulary to say it.

## `machine` — the target, and what a module records about it

`Machine` is the target machine every emit, pass and layout scrape runs against,
and `build_machine(triple, cpu, features, opt, reloc)` is its one constructor (`build_machine_for_key` hands it the fields of a `MachineKey`).
There is no code-model parameter: every caller wanted `Small`, and a parameter
no caller varies is a knob whose other settings nothing checks.

`MachineCache` memoises by `MachineKey` — every argument the constructor takes,
named rather than positional, because three of them are `String` and the
inversion the tuple invited is exactly what would serve one caller's machine to
another.

[`Reloc`] (defined in `axle_common::target::relocation`, re-exported by the
kernel's `machine`) names the two relocation models that mean something to a
link, out of LLVM's four.

The omitted pair is the reason the type exists: a link line asks only *is this
static* and treats every other answer as position-independent, so `Default` or
`DynamicNoPic` would put PIC flags on a link over code that is not, and nothing
between LLVM and the linker would report it.

`OptLevel` is the same shape for the pipeline's effort: a back end's `-Os` /
`-Oz` are its own vocabulary, so what crosses is only what LLVM has.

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
  by `build_machine`, so a back end never has to remember to.

[`Reloc`]: ../../codegen/binary/object-emit.md

## Where the other `machine` and `module` doors are documented

| Door | What it does | Page |
|---|---|---|
| `emit_units` | runs one emit per codegen unit, each on its own context, errors collected in unit order | [`codegen-units.md`](../../codegen/binary/codegen-units.md) |
| `lld_link` | the one call into the linked-in LLD | [`linker.md`](../../codegen/binary/linker.md) |
| `Features`, `Processors`, `CpuNameFault` | what a target's CPU and feature strings mean, and which are refused | [`object-emit.md`](../../codegen/binary/object-emit.md) |
| `link_bitcode_module`, `link_bitcodes_by_need`, `NativeIrRegistry` | folding foreign bitcode into the unit | [`bitcode-fold.md`](../../codegen/pipeline/bitcode-fold.md) |

## `builder::calls::signature` — a function's shape, and the ABI row's

`nth_param` and `array_type_of` refuse what LLVM's `u32` cannot carry rather
than narrowing it; `abi_fn_type` turns the kernel's `AbiParam` / `AbiReturn` into the `FunctionType` a runtime extern is declared with; codegen translates each `abi::runtime_fn` row (`ParamTy` / `ReturnTy`, which name no LLVM type) first. It lives here because a caller assembling the parameter list
itself would import inkwell's type enums to do it.

## `builder::operators::fp_flags` — the fast-math bundle

`FastMath` is LLVM's bitset, `Instruction::stamp_fast_math` (and `Value::stamp_fast_math`,
which is silent on a constant) puts it on an instruction that
accepts one. Which bundle a source-level floating-point mode has *earned* is
policy and stays in `axle_codegen`. Every refusal here resolves to fewer flags:
a missing flag costs a fold, while a flag the program has not earned lets LLVM
assume away a NaN and change what the program computes.

## `builder::mem::atomics` — `SyncScope`

A fence's scope is a two-variant type, not the `bool` LLVM's C API takes: the
two differ by whether other threads observe the ordering at all, which is the
whole question a fence is emitted to settle. The same door takes no `name`,
because a fence is void-typed and naming a void instruction is invalid IR. It
also refuses `Relaxed`, the one ordering of the five that orders nothing, which
LLVM rejects only at `verify()`.

## `builder::mem::atomics` — ordered access to a cell

`Ordering` names the five orderings the back end emits (`Relaxed`, `Release`,
`Acquire`, `AcquireRelease`, `SequentiallyConsistent`); `Unordered` and
`NotAtomic` are absent because `atomicrmw` refuses them.

The doors are `atomicrmw` (`Add`, `Sub`, `Xchg`, answering the old value),
`atomic_load`, `atomic_store` and `cmpxchg`, which answers a `CmpxchgOutcome` —
the old value and a `Cond` for whether it was swapped — rather than LLVM's
`{T, i1}` pair.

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
for the address.

They take a `ProvenAlignment` rather than a number: the only way to hold one is
`ProvenAlignment::claim(bytes)`, which refuses anything that is not a non-zero
power of two and caps the rest with `claimable_align`.

A caller that mis-sums a proof therefore cannot make the kernel promise more
than any allocator on these targets returns — the over-claim that faults an
aligned move on a 16-aligned allocation. None of the three attaches alias or
range metadata; those are claims about the bytes, made elsewhere or not at all.

The guard is `tests::proven_alignment` in the kernel's suite, which reads the
printed instruction beside the claim-free door to catch a door that ignores its
argument.

## `attr_plan` — attribute set as data

The code is under `crates/3-codegen/axle_codegen_llvm_kernel/src/annotate/`.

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
is where an index and a declaration drift apart.

A parameter's `align` operand is not among them: the plan holds a
`ProvenAlignment`, whose constructors refuse a value LLVM has no encoding for
before it can enter the plan.

It also refuses the one incoherence a plan can carry while every operand is
well-formed: two parameter entries claiming the same slot — the merge door
`FnAttrPlan::param` prevents it, but a literal aggregate reaches around it, and
applying both lands the later entry on top of the earlier.

`AllocSizePlan::bytes` / `::elements` name the two allocator shapes, because the
two argument indices swap between them.

Attachment itself is `attributes/`, one file per question (with `alloc_kind`,
`vector_variant` and `labels` beside them): `kind` the spellings and their
constructors behind the closed `AttrKind` enum, `effects` the `memory(...)`
summary, `align` the domain of an alignment operand, `declare` the attachment on
a declaration, `call_site` the attachment on a call.

Closed rather than a string means an LLVM spelling can never be a stray literal,
which is the failure that reads as an attribute silently doing nothing.

## `builder::operators::abi64` — uniform i64 ABI boundary

One value decides both directions of a uniform `i64` ABI boundary. A runtime that
hands every result through one `i64` slot (a task handle, a resumed coroutine
result) needs a widen and a narrow that are exact inverses; written as two
independent `match`es, their drift is a value silently corrupted across a thread
boundary, surfacing far from the site that encoded it.

`Abi64Encoding` makes `widen_to_abi64` / `narrow_from_abi64` two projections of
one enum, so a new encoding is a compile error in both — reciprocity becomes a
property of the type instead of a convention.

## `identity` — `SsaId` / `LlvmTypeId`, what a cache is keyed on

A cache keyed on "the same GEP" or "the same struct type" needs *identity*, not
structure: two `getelementptr` instructions with equal operands are still two
instructions, and folding them into one slot hands a caller the value computed
for the other. LLVM already has that identity — the address it interns the value
or type at — and `value.ssa_id()` is the door onto it.

Two types rather than one `u64`, because a GEP key holds three at once: a base
pointer, an index, an element type.

Transposing two compiles and returns the address computed for a different GEP,
and the third comes from LLVM's *type* table while the other two come from its
value table — two unrelated spaces whose numbers can collide with nothing in a
`u64` to say which is which.

Neither type hands its number back; comparing and hashing are all a cache does
with it.

An identity is stable while the module lives and unique among live values, which
is all a per-block or per-function cache needs. It is **not** a name, not stable
across runs, and meaningless once the module is dropped — LLVM reuses the
storage, so an id outliving its value can collide with an unrelated one. That is
the one misuse this module cannot prevent, and the reason every cache built on it
is scope-bound (below).

Guard: the kernel suite, `crates/3-codegen/axle_codegen_llvm_kernel/src/tests/`, mirrors the source tree.

## See also

- [`ir-builder.md`](ir-builder.md) — the builder these doors are called on, and the guard it applies.
- [`ir-regions.md`](ir-regions.md) — the control-flow regions whose blocks the emission doors fill.
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — which function attributes the codegen decides to state, and why.
- [`../../codegen/binary/object-emit.md`](../../codegen/binary/object-emit.md) — the object and assembly artefacts `verify_and_write` produces.
