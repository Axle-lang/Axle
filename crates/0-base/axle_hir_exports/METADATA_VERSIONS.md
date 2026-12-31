# `stdlib_meta.bin` — the schema version log

One entry per bump of `CURRENT_SCHEMA_VERSION`
(`crates/0-base/axle_hir_exports/src/schema/mod.rs`), newest last.

## Why this log exists at all

The blob is **bincode**: positional, not self-describing. It never learns that
a field was added, removed or moved — it reads the next bytes as whatever the
current struct says comes next, and every field after the change reads one
position out. `#[serde(default)]` does not save it: that only supplies a value
when the *format* reports a field missing, which a self-describing format does
and bincode cannot. So a stale blob is not read short, it is read **wrong**,
silently, in a stdlib body the user never sees.

`decode_checked` rejects a blob whose version is not the current one, and this
file is what makes that rejection reviewable. Each entry names three things:

- **what changed** in the serialised shape,
- **why the bytes move** — an appended field, an inserted one, or a variant
  inserted into an enum (bincode writes a variant *index*, so placement inside
  an enum is as much a schema change as a new field is),
- **what the mis-decode would cost** if the version had not been bumped. That
  third one is the reason the entries are long: several of these would have
  been a wrong bounds guard, a wrong ABI, or a load of a type tag as a string
  pointer.

## Bumping it

A change to any serialised shape bumps `CURRENT_SCHEMA_VERSION`, adds an entry
here, and re-pins `PINNED_SCHEMA_VERSION` in
`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`. That test also snapshots
`size_of` for the carried types — a conservative proxy that cannot tell a
skipped field from a carried one, and cannot see a variant inserted into
an enum at all. **The snapshot is not the gate; the version is.** A bump costs
a rebuild where a missed one costs a mis-decode.

---

## v15

The `Shared<T>` closure-capture co-ownership work grew the
serialized HIR — `HirStmtKind::DropClosureEnv` gained `field_tys` /
`owned_fields` and the new `OwnedEnvField` type — a bincode
(non-self-describing) layout change no `#[serde(default)]` can rescue,
so a pre-existing v14 blob must be rejected, not silently mis-decoded.

## v16

Added serialized HIR fields —
`HirFunction::returns_fresh_alloc`, `LoadAbiAttrs::dereferenceable`, and
`ParamAbiAttrs::{readonly, nocapture}`. Even though the `size_of`
snapshot is unchanged (they pack into padding), bincode reads fields
positionally, so the extra bytes shift the wire format — a stale v15
blob must be rejected, not read short.

## v17

The `writeonly` out-param analysis added `ParamAbiAttrs::writeonly`.
Same story as v16 — one more positional bool on the serialized parameter
shifts the bincode wire format, so a stale v16 blob must be rejected.

## v18

Loop bounds-check hoisting added `HirForOfStmt::bounds_prechecks` and
`HirWhileStmt::bounds_prechecks` (`Vec<HirBoundsPrecheck { receiver, bound }>`).
Extra positional fields on the serialized loop statements shift the bincode
wire format, so a stale v17 blob must be rejected — never read short (which
would mis-decode a loop body and, via a dropped precheck, un-guard an
index).

## v19

The `Shared<T>` borrows/consumes calling convention added
`HirParameter::rc_convention` (`ParamRcConvention`). One more positional
field on the serialized parameter shape (reached through a class's
`default_body` / `generic_body` `HirFunction`) shifts the bincode wire
format, so a stale v18 blob must be rejected — never read short.

## v20

Method privacy became a stamped HIR field — `HirFunction::visibility`
(`Visibility`), materialised from the `__`-name convention at build time so
analyses read it instead of re-parsing the name. One more positional field
on the serialized `HirFunction` (a carried `default_body` / `generic_body`)
shifts the bincode wire format, so a stale v19 blob must be rejected — never
read short (which would mis-decode a carried body and, via a dropped
`visibility`, silently flip a private stdlib method to public).

## v21

`HirFunction::accessor` — the container-accessor shape (bounded read /
bounded write / length accessor), recognised once and stamped, so a stdlib
container's `get` / `set` / `size` carry what they *are* rather than being
re-derived from their bodies each compile. `#[serde(skip)]`, so the wire
format is unchanged; the bump follows the rule below rather than a byte
moving, and v22 then cites this one as its precedent.

## v22

`HirFunction::nonneg_locals` — the proven-non-negative local set,
stamped by `index_signedness` for the introspection tools; the analyses
ask `relational::proven_nonneg_locals`, which recomputes it over the body in
hand. Like `accessor` (v21) it is `#[serde(skip)]`, so the *wire*
format is unchanged; the bump follows v21's precedent because the canary in
`axle_stdlib`'s `ffi_symbols` suite watches `size_of` — a deliberately
conservative proxy that cannot tell a skipped field from a carried one, and
a version bump costs a rebuild where a missed one costs a mis-decode.

## v23

The length-source stamp added four serialized HIR fields —
`HirIndexExpr::len_source`, `HirLValue::Index`'s `len_source`,
`HirArrayLen::len_source` and `HirBoundsPrecheck::len_source`. Each carries
`#[serde(default)]`, which is **not** a wire-compatibility mechanism here:
bincode is positional and not self-describing, so it never learns a field
was absent — it reads the next bytes as the new field and every field after
it shifts. `serde(default)` only supplies a value when the *format* reports
the field missing, which a self-describing format does and bincode cannot.
A stale v22 blob must therefore be rejected outright rather than
mis-decoded, and mis-decoding here is the expensive kind: `len_source` is
what tells codegen whether an access has a length at all, so a shifted read
turns a guarded index into an unguarded one.

## v24

Covers **two** changes to the serialized shape, and both have to be
named or the next reader concludes the untouched one is wire-compatible:

* the loop trip-count stamp added `HirLoopMeta::trip_count`
  (`HirTripCount`), reached through every serialized `While` / `DoWhile` /
  `ForLoop` / `ForOf` payload. It carries `#[serde(default)]` for spelling
  consistency with its siblings, which — exactly as v23 spells out — is
  not a wire-compatibility mechanism under bincode: the extra positional
  field shifts every byte after it;
* `VectorOp` gained `EqMovemask`, and it was inserted *between*
  `Movemask` and `Extract` rather than appended. bincode writes an enum's
  variant **index**, so `Extract` and `Insert` are renumbered: a stale
  blob's `Extract` reads back as `Insert`, silently, on a node whose
  lowering is a different LLVM instruction. Placement inside the enum is
  therefore as much a schema change as a new field is.

Either one alone makes a v23 blob something to reject rather than read
short.

**Snapshot:** unmoved. Loop statements sit behind `HirBlock`'s `Vec<HirStmt>`,
so the new field is heap-indirected out of every measured type.

## v25

`HirFunction::returns_fresh_alloc` became a
`crate::Stamped<bool>` — the value plus the pass and rule
that concluded it. Where a bare `bool` was one byte, the stamp writes three,
so every field after it on a serialized `HirFunction` (reached through a
carried `default_body` / `generic_body`) shifts. The mis-decode this rejects
is the expensive kind: the flag is what stamps return-position `noalias`, and
a byte read out of position can assert uniqueness of a pointer that aliases
the caller's own storage.

The same change added several HIR fields that are **not** part of the wire
format and so do not, by themselves, motivate this bump —
`HirArithBinary::div`, `HirAllocation::ctor` and the three per-call-site
facts on `CallEffect` all carry `#[serde(skip)]`, because each is a
conclusion drawn against one compilation's node numbering and a serialized
template body is monomorphised into a numbering that conclusion was never
made against.

**Snapshot:** moved. The node-level facts landing in the same change
(`DivFacts`, `CallSiteFacts`) are `#[serde(skip)]` and boxed, so they move
neither the wire format nor the sizes.

## v26

`HirFunction::self_abi` — how the receiver crosses the ABI, written by
the pass that gives a function a receiver instead of recovered downstream
from the spelling of its name. One byte inserted between `params` and
`return_type`, so every field after it on a serialized `HirFunction` shifts
and a v25 blob must be rejected rather than read one position out. The
mis-decode this closes is an ABI one: a receiver shape read out of position
decides whether a function's LLVM signature carries the `self` pointer at
all, and a declaration whose parameter count disagrees with its call sites
does not survive verification.

The same change added carriers that are **not** part of the wire format and
so do not, by themselves, motivate this bump — the `unwind` edge on
`HirAllocation` / `HirArenaAllocation` / `HirAwait` / `HirAwaitTimeout`
carries `#[serde(skip)]` (a cleanup list names one frame's owned locals in
one build), and `HirTypeDef` is not serialized at all, so the `ClassFacts`
group on its `Class` variant reaches no blob.

**Snapshot:** unmoved — `HirFunction`'s field sizes already summed to seven
bytes under its 8-byte-aligned 464, so the new byte lands in that tail
padding.

## v27

`HirClassExport::is_exception` — which of the two type circuits the
declaration belongs to, `Class` or `Exception`. `HirTypeDef` itself is not
serialized, so the variant chosen at the declaration could not cross the
crate boundary and the user-compilation side re-derived it from a hardcoded
list of class *names*. The flag carries the fact instead, and the lists are
gone. One byte appended to a class entry, so every export after it in a
module shifts and a v26 blob must be rejected rather than read one position
out. The mis-decode this closes is a layout one: throwability decides
whether the RTTI tag sits in the leading or the trailing slot, i.e. whether
`message` is physical field 0 — and the throw path loads it with a bare load
that would otherwise read the type tag as a string pointer.

## v28

`HirFunctionExport::returns_borrowed_field` — whether the method's body
returns a field of its own receiver. The consumer sees stdlib and runtime
methods bodiless, so it classified a `string` result by signature
(`is_native` + returns `String` ⇒ a shim's fresh buffer). That reading frees
`Exception::getMessage`'s result, which is the exception's own `message`
field: a glibc abort, previously reachable only when the caller *bound* the
result. One byte appended per function entry, so every export after it shifts
and a v27 blob must be rejected rather than read one position out.

## v29

Adds `HirCastExpr::narrowing_fit`, the witness that a narrowing cast
keeps its operand's value. It is `#[serde(default)]`, so a v28 blob decodes
into the `Unknown` default and would merely lose the `nsw` on the stdlib's own
truncations — but the field sits inside `HirExprKind`, whose bincode layout is
positional, so a stale blob is read one position out. Rejecting it is the
cheaper failure: a version bump costs a rebuild where a missed one costs a
mis-decode.

## v30

Widens that same `narrowing_fit` from a bare enum to a
`Stamped`, so the witness carries which pass proved
it and under which premise — the two writers prove it from different
premises and must not clear each other. Two bytes appended inside a
positionally-encoded `HirExprKind`, so a v29 blob is read one position out
from that point on and is rejected for the same reason v29 rejected v28.

## v31

Adds `crate::HirFunction::upsert_role`, the part a method declared it
plays in its container's lookup-then-update. It rides inside the
`generic_body` a generic stdlib class carries, and `HirFunction` is encoded
positionally like everything else here — so a v30 blob is read one position
out from that field on, and is rejected rather than mis-decoded.

## v32

Adds `HirClassExport::is_checked`, the `@checked` marker that replaced
the compiler's built-in list of checked-exception names. One byte appended
inside a positionally-encoded class entry, so every export after it in a
module shifts and a v31 blob must be rejected rather than read one position
out.

## v33

Adds `HirTypeRef::{U8, U16, U32, U64}`, the metadata spelling of the four
unsigned primitives. They are declared immediately after `I64` rather than
appended, because `HirTypeRef` is encoded by variant **index** and either
placement moves the same bytes: appending would leave `F32` where it is but
put the new widths where nothing looks for them, while inserting keeps the
eight integers readable as one block and shifts `F32` onward by four. The
version is what makes the choice free — a v32 blob is rejected either way,
so the placement is chosen for whoever reads the enum next.

Mis-decoded rather than rejected, a v32 blob would read every `f32` in a
stdlib signature as a `u8`: a lane type, a parameter, a return — each one a
type error at a boundary the compiler trusts, or worse, a silent width
change on a value crossing FFI.

**Snapshot:** unmoved. `HirTypeRef`'s size is set by its widest variant
(`Function`, three `Vec`/`Box` fields), and four unit variants change no
discriminant width — the tag already had room. Nothing here is measurable;
the version is the whole gate.

## v34

Adds `crate::HirBitBinary::signedness`, the witness that decides `ashr` against
`lshr` on `>>` and `sext` against `zext` when `& | ^` reconcile two widths.

The field is `#[serde(default)]`, so a v33 blob would *decode* — every shift in
it reading back as `Signed`, which is what it meant, since no unsigned value
could reach one. That is why the version is the gate and not the decode: the
struct sits inside `generic_body` and is encoded positionally, so the default
only covers a field appended at the end of *this* struct, and says nothing
about the fields of whatever follows it in the enclosing sequence.

**Snapshot:** `HirBitBinary` grows by the enum's size. It is a leaf of the
expression tree rather than a variant payload measured by the canary, so the
pinned `size_of` set is unchanged — the version is what rejects the stale blob.

## v35

Adds `crate::HirExprKind::Prefetch`, the cache hint minted by
`hir_passes::gather_prefetch`. The variant is declared immediately before
`Error`, and `HirExprKind` is encoded by variant **index**, so `Error` moved
one position: a v34 blob decodes an `Error` node as a `Prefetch` and then
reads a `Box<HirExpr>` out of whatever follows it. Rejecting the blob is the
cheap failure; the alternative is a stdlib body silently mis-parsed from
that node on.

**Snapshot:** unmoved, and that is the point. The payload is a `Box` and
`HirExprKind` was already wider than eight bytes, so no measured size changes
at all — a variant inserted into an enum is invisible to the canary. The
version is the only gate here.

## v36

`crate::HirType::Tuple` carries a `TupleShape` instead of a bare
`Vec<HirType>`, so the tuple's element names — `(w: i32, h: i32)` — travel
with the type. The payload was a sequence and is now a struct, and the two
are not the same bytes: a v35 blob's element list is read as `TupleShape`'s
first field only if the format is self-describing, and bincode is not. What
follows a tuple in the enclosing sequence is then read from the wrong offset,
which is a stdlib signature silently taking a different shape rather than a
decode failure.

**Snapshot:** unmoved, deliberately. `TupleShape` is `Vec<HirType>` plus an
`Option<Box<TupleLabels>>`, which is the size of the `Vec`'s spare capacity
word — `size_of::<TupleShape>() == size_of::<Vec<HirType>>()` is asserted in
`ty/tuple.rs`, so `HirType` did not widen and neither did anything embedding
it. The canary measures sizes; only the version rejects this blob.

## v37

`HirClassExport::is_checked` is **removed**. It carried the `@checked` verdict
from a stdlib `.axle` source to the user compilation, where it selected the
lenient arm of the error model — the one under which an unchecked exception
could propagate undeclared. No compilation selects that arm any more: every
throwable is declared or caught on both sides of the standard-library seam, and
the annotation the field carried is gone with it.

The field was the **last** in the struct, and its removal still moves the bytes:
what follows a `HirClassExport` in the enclosing sequence is now read one `bool`
early. A v36 blob decoded against v37 therefore reads the next class's
`name` length from `is_checked`'s byte — a stdlib class whose name is one byte
long and whose remaining fields are garbage, which surfaces as an
`undefined_function` cascade in a program that never mentioned it, not as a
decode failure.

**Snapshot:** unmoved, and `HirClassExport` *is* one of the measured types — so
this is the canary's documented blind spot rather than an absence of one. The
removed field is a `bool` beside other `bool`s, and the struct's size is rounded
to its alignment either way: a byte left the layout without the total changing.
A canary that measures sizes cannot see a field that fits in padding, which is
why the version is the gate and this is only the alarm.

`HirPattern` moves too, and in the way the log's preamble calls out as the
worst kind. `StringLiteral { value, scrutinee_nullable }` is **inserted between
`CharLiteral` and `NullLiteral`**, so every variant after it — `NullLiteral`,
`IntRange`, `ConstEq`, `Or`, `Struct`, `EnumVariant`, `Unsupported` — answers to
an index one higher than it did; and `ConstEq` additionally **gains a
`scrutinee_nullable: bool`**. Patterns reach the blob through `HirMatchArm`,
carried inside `HirFunctionExport::generic_body` and
`HirTraitMethodExport::default_body`, so a stdlib generic body or trait default
containing a `match` is what decodes. A v36 blob read against v37 turns every
`NullLiteral` in such a body into a `StringLiteral` over a `StringId` read from
whatever followed — an arm that compares the scrutinee's *content* against an
arbitrary interned string instead of testing it for null. The `!` sets and the
symbol names all still decode, so nothing announces it.

**Snapshot:** blind by construction. `size_of::<HirPattern>()` is the size of its
widest variant, and neither the insertion nor a `bool` added to a variant with a
`Box` in it changes that. This is the enum-variant case the preamble names: the
version is the only gate there is.

## Not a version: `HirFunction::expanded_size`

`HirFunction` widened by eight bytes for a `#[serde(skip)]` field, and the
canary in `ffi_symbols.rs` fired on three rows — the struct itself plus
`HirFunctionExport` and `HirTraitMethodExport`, which embed it. **The schema did
not move**: a skipped field is neither written nor read, so every v37 blob
decodes identically before and after. Only the size snapshot was re-pinned.

Recorded because the canary's message used to say "bump the version" without
qualification, and the two are separable in exactly this direction: a size move
with no format move. The opposite — a format move with no size move, a variant
inserted into an enum — is the case the log's other entries describe, and it is
the one the canary cannot see at all.

## v38 — `HirClassExport::ctor_throws`

The constructor was the one declaration whose error set never crossed the
boundary. `HirClassExport` carried `ctor_params`, `ctor_param_names` and
`ctor_doc` — everything the LSP popup needed — and not the `throws`. It could
not be read back from the module function exports either: those are filtered
to names the AST declares at top level, and `Class::__ctor` is not one.
`collect_throws_names` compounded it by walking `ClassMember::Method` only, so
a `ClassMember::Constructor` was never read in the first place.

**What it cost:** `register_external_ctor` built the user-side ctor with an
empty `throws`, its own comment calling that "its real (empty) `throws`". So
`may_throw::compute` saw a constructor that cannot fail, the call site was
compiled with no landing pad, and a `throw` in the body went nowhere —
`new C(bad)` returned a **zero-initialised object** where the caller had asked
for a refusal, with no diagnostic at either end. `E0005` did not fire either:
a caller was never told it had an error set to handle.

It looked like it worked whenever the same `try` held another throwing call —
the landing pad that call needed caught the constructor too. That is why
`FileInputStream` appeared correct: every use of it closes the stream.

**Snapshot:** `HirClassExport` 296 → 320, one `Vec<String>`. Visible, unlike
the enum-variant cases above.

## 39 — `HirTypeExportKind::Struct` carries a field record, not a pair

**What changed:** the `Struct` variant's payload went from
`Vec<(String, HirTypeRef)>` to `Vec<HirStructFieldExport>`, a record that adds
the field's visibility and its declared constant default (`ConstDefault`, one
of four literal shapes). Both new fields sit *after* the two that were already
there, and the default is `Option`.

**Why the bytes move:** the payload is a sequence of structs instead of a
sequence of pairs, so every element after the first is at a different offset —
each one now carries a visibility tag and a `None`/`Some` discriminant that
the old shape did not write. Nothing was inserted into an enum, so the variant
indices of `HirTypeExportKind` are unchanged.

**What the mis-decode would have cost:** nothing, and that is the whole point
of the bump. The `Struct` variant was never *produced* before this change —
the builders emitted enums only — so no released blob contains one and no
consumer has read one. The version moves because the shape did, so that a
future reader cannot conclude from a matching version number that a blob's
struct exports are in this format when they are in the older one.

The variant now has two producers, the same two every other export has: the
AST prediscovery pass in `axle_stdlib/build.rs`, which is the only place the
`= <literal>` default is visible at all (the lowered `HirTypeDef::Struct`
does not carry it), and `build_modules/metadata.rs`, which re-emits what
prediscovery built rather than deriving a second, defaultless copy. A stdlib
struct whose default is not one of the four literal shapes fails the build
where it is declared.

## 40 — a module-level `pub const` crosses

**What changed:** `HirModuleExport` gained `consts: Vec<HirConstExport>`, a
name / type / literal-value triple per module-level `pub const`.

**Why the bytes move:** an appended field on a struct every module carries, so
every module's record grows by a length-prefixed sequence and everything after
the modules list shifts. `#[serde(default)]` does not save a stale blob here —
bincode is positional and reports no missing field, it reads the next bytes as
the sequence length and every field after that one position out.

**What the mis-decode would have cost:** the module list is the whole blob, so
a stale reader would take a class table's first bytes as a count of constants
and walk off it — not a wrong value in one place, an unreadable blob. The
version gate is what turns that into a refusal.

**Why the field exists.** A `const` was the one thing a `use` leaf could name
and not reach: `use std::ffi::runtime::PATH_TOO_LONG;` resolved to nothing, so
a sibling module needing the value copied the literal — the drift a constant
exists to prevent, and the reason four path-refusal codes had a single
authority on the Rust side and none on the Axle one. Consumed by
`stdlib_class::synthesize_const`, which registers a `HirGlobal` in the
consuming program: a constant is a value, so there is no type definition to
mint and the ordinary identifier path reads it without knowing where it came
from. The text is **re-interned** — a `HirConstValue::Str` holds a `StringId`
into the table of the program that built it, and the stdlib's is not the
consumer's.

Both producers carry it, for the reason the struct export gave: the value is
source, and the lowered `HirGlobal` has already folded it into an id that
means nothing on the other side. A `pub const` whose value is not a literal
fails the stdlib build where it is declared.

## 41 — a stdlib factory's freshness crosses

**What changed:** `HirFunctionExport` gained `returns_fresh_alloc: bool`, the
verdict `drop_insertion` stamped on the body in the build that compiled it.

**Why the bytes move:** one byte appended per function entry, so every export
after the first shifts by one position — the same shape as v28.

**What the mis-decode would have cost:** a stale reader would take this byte as
the first byte of the next function's name length and walk off the table.

**Why the field exists.** A consumer receives a stdlib method bodiless, so
`returns_fresh` had nothing to prove its result fresh from: `Json::parse`
returns an object it allocated, the caller registered no release, and every
parse leaked. Consumed through `HirFunctionExport::returns_fresh_alloc_stamp`,
which restates the verdict on the declaration `stdlib_class` synthesises;
`returns_fresh` seeds its fixpoint from it. Prediscovery writes `false`, superseded by the
lowered-HIR export exactly as `returns_borrowed_field` is.

## 42 — the throw statement says who owns what it threw

**What changed:** `HirThrowStmt` gained `value_owned: bool`, stamped by the
front end's `throw` lowering and reachable through
`HirFunctionExport::generic_body` — a generic stdlib method body may hold a
`throw`.

**Why the bytes move:** one byte appended per `Throw` statement inside an
embedded body, so everything after that statement shifts by one position.

**What the mis-decode would have cost:** a stale reader would take this byte as
the first discriminant byte of the next statement, and decode a body into a
different statement list — an arbitrary miscompilation of a stdlib method,
reported by nothing.

**Why the field exists.** A throw of a stdlib exception class leaves the frame
through `axle_native_throw(name, message)`, which carries the message and
nothing else: the constructed instance has no later owner and was abandoned,
one leak per throw. The stamp is `true` for the canonical `throw X(args)`,
where this statement built the object and no other name reaches it, so codegen
releases it at the throw site; `false` for `throw e` and `throw makeError()`,
which may have another holder and are left as they were.

## 43 — an access says what it may claim about its bytes

**What changed:** `HirFieldExpr`, `HirIndexExpr`, `HirLValue::Field` and
`HirLValue::Index` each gained `bytes: AccessBytes`, stamped by
`hir_analyses::access_bytes` and reachable through
`HirFunctionExport::generic_body` and `HirTraitMethodExport::default_body`.

**Why the bytes move:** one enum discriminant appended to every field and
index access inside an embedded body, so everything after the first such
access shifts by one position.

**What the mis-decode would have cost:** a stale reader would take the
discriminant as the first byte of whatever follows the access — the next
expression's kind index, or a field's `load_attrs` — and decode a stdlib
method body into a different tree, reported by nothing.

**Why the field exists.** Whether an access may carry an alias tag, a value
range and natural alignment is a property of its whole addressing chain:
`(*p).f` reads bytes a raw pointer reached, whatever `f` was declared as.
Codegen answered it by walking the chain at emission; the stamp puts the
decision in sema and codegen reads it.

## 44 — a C-style `for` carries bounds prechecks

**What changed:** `HirForLoopStmt` gained `bounds_prechecks:
Vec<HirBoundsPrecheck>`, written by `hir_passes::auto_vectorize` on the vector
main loop and reachable through any embedded body holding a C-style `for`.

**Why the bytes move:** a length-prefixed vector is inserted between `body`
and `meta` in every `ForLoop` statement, so everything after the first one
shifts.

**What the mis-decode would have cost:** a stale reader would take the empty
vector's length as the first byte of `meta` — a loop's vectorize hint or its
arena flags read from the wrong bytes.

**Why the field exists.** The vector lanes of an auto-vectorised loop carry no
per-access guard. A buffer whose scalar access was guarded is restated as a
precheck on the loop that replaced it, instead of the guard being dropped.

## 45 — a hoisted bounds precheck can cover a displaced index

**What changed:** `HirBoundsPrecheck` gained `displacement:
Option<HirBoundsDisplacement>`, carrying the loop-invariant `offset` and the
literal `start` of a loop whose guarded accesses are `receiver[offset + i]`
rather than `receiver[i]`. Stamped by `hir_analyses::loop_bounds_hoist` and
reachable through the `bounds_prechecks` of `HirForOfStmt`, `HirWhileStmt` and
`HirForLoopStmt`.

**Why the bytes move:** an option discriminant, and behind it an expression and
an integer, are inserted into every precheck those statements already carry —
so everything after the first precheck in a loop shifts.

**What the mis-decode would have cost:** a stale reader would take the
discriminant as the first byte of the following field and read a precheck's
`bound` from the wrong offset, comparing a length against garbage. The benign
half of that is a spurious abort; the half that matters is a displaced precheck
read as `None`, which emits the *direct* obligation `bound <= length` — true of
a loop the displaced access does not stay inside, so the guards it replaced are
gone with no check that covers them.

## 46 — the loop's start moves to the precheck, and a displacement carries a stride

**What changed:** `HirBoundsPrecheck` gained `start: i64`; `HirBoundsDisplacement`
lost it and gained `stride: u32` (`receiver[offset + stride * i]`). Both forms now
test `bound > start` at runtime, since a range that forms no index owes nothing.

**Why the bytes move:** an integer is inserted between `len_source` and the
`displacement` discriminant; inside a displacement, the eight-byte start becomes a
four-byte stride.

**What the mis-decode would have cost:** a non-zero start read as the
discriminant's `Some` decodes `bound` from the wrong offset, or a displaced loop is
checked as a direct one, or as unit-stride — each dropping guards nothing covers.

## 47 — a displacement carries its index type's limit

**What changed:** `HirBoundsDisplacement` gained `index_limit: Option<i64>` —
`2^(bits - 1)` for a signed index narrower than 64 bits, the ceiling the
precheck also holds so the narrow access forms the value it checked.

**Why the bytes move:** an option discriminant, and behind it an integer, are
appended to every displacement a precheck carries, so everything after the
first displaced precheck in a loop shifts.

**What the mis-decode would have cost:** a limit read as absent drops the check
that keeps a wrapped narrow index from reaching an unguarded GEP; a following
field read from the limit's bytes misplaces the rest of the precheck.

## 48 — a local knows whether it can hold a null its type denies

**What changed:** `HirLocal`, `Capture` and `OwnedEnvField` gained `nullability:
PointerNullability`, stamped by `hir_passes::local_nullability` and read for the
refcount null guard and the `!nonnull` load stamp.

**Why the bytes move:** an enum is appended to every local, capture and co-owned
env field of the generic bodies the blob carries, so everything after the first
one shifts by its variant index.

**What the mis-decode would have cost:** the tag read as the next local's id, a
capture's `mode` or a field's `index` — a `Local` read, refcount operation or env
layout aimed at the neighbouring slot.

## 49 — a precheck spans a nest and a window

**What changed:** `HirBoundsPrecheck` replaced `bound`, `start` and
`displacement` with `levels` (each loop of the nest it spans: first value,
limit, step, stride), `base` (the reference index on the first iteration),
`window`, `extent` and `index_limit`. `HirBoundsDisplacement` is gone.

**Why the bytes move:** every field after `len_source` is new or reshaped, and
the precheck vector rides on every counted loop of the generic bodies the blob
carries.

**What the mis-decode would have cost:** a level's limit read from a bound's
bytes, a base read from an offset — a precheck counting iterations the loop does
not run, or measuring a span the accesses do not form, over guards it already
elided.

## 50 — a precheck names the width of its span

**What changed:** `HirBoundsPrecheck` gained `width`, the `SpanWidth` sema picks
from the widths of the values the precheck reads.

**Why the bytes move:** an enum is appended to every precheck, and the precheck
vector rides on every counted loop of the generic bodies the blob carries.

**What the mis-decode would have cost:** the next precheck's receiver read one
position out — a length compared against the wrong buffer, over guards the
precheck already elided.

## 51 — a bulk copy says whether its range is checked

**What changed:** `HirArrayCopyStmt` gained `bounds`, a `BulkBounds` — proven,
or checked against the two lengths (`HirLenSource` each) before the copy.

**Why the bytes move:** an enum, with a payload in one variant, is appended to
every `ArrayCopy` statement of the generic bodies the blob carries.

**What the mis-decode would have cost:** a copy read as proven with a length
source's bytes taken for the next statement — a `memcpy` past a buffer with the
check that stood for its guards gone.

## 52 — a lane access names its bytes, a function its heat, and two views and the integer lane ops join their enums

**What changed:** `CallEffect` gained `buffer_bytes`, the `AccessBytes` verdict
a vector `load` / `store` carries for its buffer; `HirFunction` gained `heat`,
the `@heat(…)` a declaration states; `VectorOp` gained the integer lane
operations (`Convert`, `Saturate`, `Reinterpret`, `Permute`, the lane-wise
arithmetic, `StoreCompressed`), appended; `CastKind` gained
`SharedArrayPayload` and `SharedPayload`, and `Reason` gained
`SharedHandleHoldsTheArray`, both appended.

**Why the bytes move:** `buffer_bytes` is inserted in the middle of every call's
effect summary, and `heat` is appended to every carried function; the enum
variants are appended, so no existing index moves, but a stale reader meeting a
new index fails to decode rather than read it.

**What the mis-decode would have cost:** every field of a call's effect after
`preserves_caller_locals` read one position out — a fault disposition or an
argument range taken from the verdict's byte, over a stdlib body's calls — and
a carried function's trailing byte taken for the next record's first.


## 53 — a function states what it asks of inlining

**What changed:** `HirFunction` gained `inline_request`, the `@inline(always)` /
`@inline(never)` a declaration writes, appended after `heat`.

**Why the bytes move:** the field is appended to every carried function, so no
earlier field of that record shifts; a stale reader still meets one byte more
than it expects before the next record's first.

**What the mis-decode would have cost:** a carried function's trailing byte
taken for the next record's first, so the function after it would be read from
its own `inline_request` — a body's statements starting one field late, in the
generic bodies the blob carries.

## 54 — a local says whether its refcount pair cancels, a release whether it is the last

**What changed:** `HirLocal` gained `refcount_pair_is_net_zero`, the verdict that a
`Shared<T>` alias's retain and release are both dead; `HirExprKind::RefcountDec`
gained `last_drop`, the [`LastDrop`] verdict `drop_insertion` stamps from the
release order of the frame that emits it, appended to that variant's payload.

**Why the bytes move:** `refcount_pair_is_net_zero` is inserted into every carried
local — the locals ride inside `HirFunction`, which the blob carries — and
`last_drop` is appended to the decrement payload, so no earlier field of that
variant shifts.

**What the mis-decode would have cost:** every field of a carried local after the
insertion read one position out, and a decrement's trailing verdict taken for the
next expression's first — a release read as ruled out when it is the one that
frees, or the reverse, over a generic body the user never sees.

## 63 — one handle type, frames that say whether they park, releases that are stamped

The blob before this one is 54, the one 0.15.0 published. Numbers 55 to 62 named
intermediate shapes no blob was ever published under — a `foreign_call` field on `HirFunctionExport`
among them, added and withdrawn before a release carried it — so a 54 blob meets every
change below at once. Each is listed with its own cost, because each moves the
bytes on its own.

### `HirTypeRef` dropped `Task`

**What changed:** `HirTypeRef` dropped its `Task(Box<HirTypeRef>)` variant. The
concurrency surface has one handle type, so a stdlib signature that used to read
`Task<void>` (the `Async::sleep` timer) now reads `Future<void>`.

**Why the bytes move:** bincode writes an enum variant *index*, so removing a
variant shifts every variant declared after it — `Future`, `Ptr`, `TypeParam`
and `Function` all read one index lower. A stale blob containing one of those
would be decoded as a different type reference. `#[serde(default)]` does not
save it: the format never reports a missing variant, it reads the next byte as
whatever the current enum says comes next.

**What the mis-decode would have cost:** a signature's `Task(T)` would decode as
`Future(T)` and a `Future(T)` as `Ptr(T)` — a stdlib method whose parameter or
result type is one position out, changing an FFI calling convention with no
diagnostic at either end.

### The two concurrency peeks swapped places in `HirExprKind`

**What changed:** `HirExprKind`'s two non-consuming peek variants changed which
question each one asks. The slot that read a handle's *liveness* now reads its
*readiness*, and the slot that read *readiness* now reads *liveness*:
`TaskIsAlive` → `HandleIsDone` at the first, `FutureIsDone` → `HandleIsAlive`
at the second. The variant count is unchanged, and neither was added nor
removed — only the question at each index.

**Why the bytes move:** bincode writes a variant *index*, and the two indices
now denote opposite questions. A 54 blob holds a liveness peek where its reader
expects a readiness peek, and answers the other question. The index is the same
width, so nothing is read short and nothing raises.

**What the mis-decode would have cost:** readiness is the async-lowering
transform's re-entry guard — "would consuming block?" — and liveness is a user's
`t.isAlive()` — "is the handle still owed a result?". Read through the other
slot, each answers the opposite question: the guard parks on a handle that has
settled, or consumes one still running, and `t.isAlive()` reports a running
task finished. The failure is a hang or a premature consume with no diagnostic
at either end.

**Why the two are separate nodes.** Wherever this thread's table holds the
handle the two are each other's negation; where it does not, they part. The
readiness peek (`crates/4-runtime/axle_runtime/src/concurrency/coro/create.rs`)
answers an absent handle *ready*, so the consume runs and raises the miss; the
liveness peek (`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs`)
answers it *alive* when it names the running task itself, whose block the
carrier holds rather than the table. So the guard cannot be spelled
`!isAlive()`, and the pair cannot share a slot.

### `HirSpawn` gained `runtime`

**What changed:** `HirSpawn` gained `runtime: SpawnRuntime`, appended after
`call`; it records which backing the launch runs on, so `Thread::run`,
`Thread::create` and a frame-level `spawn` reach codegen as one node. It carries
`#[serde(default)]` for consistency with its siblings — which, as the preamble
spells out, is not a wire-compatibility mechanism under bincode.

**Why the bytes move:** a `Spawn` payload inside every embedded body is longer
by one discriminant, so every field after it — within that payload and in
everything that follows the node — reads one position out.

**What the mis-decode would have cost:** the next field's first byte read as the
backing, and everything after the `Spawn` read out of place — a launch routed to
the wrong runtime door, then a body decoded from the wrong offset.

### `HirSpawn` gained `result`

**What changed:** `HirSpawn` gained `result: SpawnResult`, appended after
`runtime`; it records what becomes of the launched call's value — `Handed`,
widened into the handle's slot for a consumer, or `Discarded(Option<AsyncDropKind>)`,
released in place by the worker through the kind sema read off the result type
when the entry hands over ownership of the value. A serialised release is a
value the analysis that writes it (`thread_result_release`) overwrites on every
compilation that reads the body. It carries `#[serde(default)]` like its sibling,
which under bincode is not a wire-compatibility mechanism.

**Why the bytes move:** a `Spawn` payload inside every embedded body is longer by
one discriminant, and by the `Option` tag and kind when the value is discarded,
so every field after it reads out of place.

**What the mis-decode would have cost:** a discarded result read as handed parks
a value in a slot nothing consumes — a leak — and a handed one read as discarded
releases a value its consumer still narrows: a use after free. Either way the
bytes after the `Spawn` decode from the wrong offset.

### `HirAwait` dropped `runtime`

**What changed:** `HirAwait` no longer carries a `runtime` backing tag. One
handle space serves every backing, so the consuming `await` is one runtime door
whatever produced the handle, and the node says nothing a reader acts on.

**Why the bytes move:** an `Await` payload inside every embedded body is shorter
by the removed field, so whatever follows it reads one position earlier.

**What the mis-decode would have cost:** a 54 blob's tag read as the start of
the next node — every `Await` in a carried body desynchronising the rest of that
body.

### `HirSynchronizedStmt::lock` is no longer optional

**What changed:** `HirSynchronizedStmt::lock` went from `Option<HirExpr>` to
`HirExpr`. A key-less `synchronized` block is a parse error, so every block
names its lock.

**Why the bytes move:** bincode writes an `Option`'s tag before its value, and
the tag is gone from every `Synchronized` statement of every embedded body.

**What the mis-decode would have cost:** a 54 blob's tag read as the first byte
of the lock expression, and the lock and every statement after it decoded one
position out — a monitor keyed on the wrong address, or a body that fails to
decode in a place no diagnostic names.

### `HirFunctionExport` and `HirFunction` gained `wait`

**What changed:** `HirFunctionExport` gained `wait: Wait`, appended after
`returns_fresh_alloc`. The stdlib build writes it from a native's
`@wait(parks)` declaration and, for a function with a body, from the
frame-suspension fact computed over the module's lowered HIR — a wrapper around a
parking native parks too. `HirFunction` gained the same `wait` field, and it
travels whole inside `generic_body` and a trait method's `default_body`, so those
records grow by the same discriminant.

**Why the bytes move:** one enum discriminant is appended to every exported
function of every module, so every export after the first one — and everything
that follows the function list — reads one position later.

**What the mis-decode would have cost:** a stale reader would take the new byte as
the first byte of the next export's `name`, and decode every later function from
the wrong offset. The harm the field prevents is quieter than a crash: a consumer
that defaulted it would read every stdlib function as one that never parks, so an
`async fn` calling a channel's `receive` — or a wrapper that reaches one — would
compile, and the machine would share its stack with a frame that parks its task.

**Why the field exists.** Whether a native waits on another task is a fact about
its Rust body, which no compilation of Axle source can read; the declaration
states it. And a user compilation receives every non-generic stdlib function
bodiless, so the transitive answer — which wrappers reach a parking native — can
only be computed by the build that has the bodies, and has to cross with the
export.

### A coroutine's result and a join's element say how they are released

**What changed:** `HirFunction` gained `async_result_drop: Option<AsyncDropKind>`,
appended after `async_frame_drops`, and `HirJoinCreate` gained
`elem_drop: Option<AsyncDropKind>`, appended after `elem_result`. Both travel
whole inside `generic_body` and a trait method's `default_body`.

**Why the bytes move:** an `Option` tag is appended to every function record, and
to every `JoinCreate` node inside an embedded body, so every field after either
reads one position later.

**What the mis-decode would have cost:** a stale reader takes the tag as the first
byte of the next field — `is_template_body`, then everything after it in the
record — and reads it out of place. A stale `is_template_body` makes codegen emit
or skip a generic body wrongly; the drop kinds themselves would decode as `None`,
which leaks a cancelled coroutine's unawaited result rather than freeing it.

**Why the stamps exist.** Which release a discarded result needs is a fact about
the logical result type, which the lowered frame no longer spells; sema stamps it
so neither codegen nor the runtime re-derives it from a type they cannot see.

### `AsyncDropKind` carries its class as an `Option<TypeId>`

**What changed:** `AsyncDropKind::Shared` and `AsyncDropKind::Owned` carry the
class whose destructor the release runs as an `Option<TypeId>` — `None` for a
referent that is no class. The kind rides every `AsyncFrameDrop` of a carried
async function, and the two new stamps above.

**Why the bytes move:** an `Option` writes its tag before the id, so every
frame-drop entry of a carried async body is laid out differently from the one a
54 blob holds, and every entry after the first reads out of place.

**What the mis-decode would have cost:** a class id read from a tag byte, or a
tag from an id — a cancelled coroutine's owned field released through the wrong
class's destructor, or through none.

### `HirFunction` gained `atomic_lowering`

**What changed:** `HirFunction` carries `atomic_lowering: Option<AtomicLowering>`,
written right after `intrinsic`. `AtomicLowering` is a struct of two fieldless
enums (`AtomicCell`, `AtomicOperation`).

**Why the bytes move:** a field inserted into a positional record shifts every
field after it, and an `Option` writes its tag byte even when it is `None`, so
every function of the blob is one byte longer and everything from `upsert_role`
on reads one position out.

**What the mis-decode would have cost:** a stale reader takes the new tag as the
first byte of `upsert_role` and the rest of the record out of place — a method's
async frame, wait kind and carried body read from the wrong bytes, which is a
wrong ABI for the coroutine entries and a wrong suspension verdict for the
waits.

**Why the stamp exists.** Which stdlib methods are one hardware instruction is a
fact about the stub, settled once by sema, so codegen never recognises an atomic
by the spelling of its symbol.

### `HirSynchronizedStmt` gained `exclusion`

**What changed:** `HirSynchronizedStmt` carries `exclusion: MonitorExclusion`, a
fieldless enum written after `body`.

**Why the bytes move:** the statement is a positional record reached from the
blob through a generic method's carried body
(`HirFunctionExport::generic_body`), so a tag byte appended to it shifts
whatever follows that statement in the body. `#[serde(default)]` does not save
it: bincode reads a positional record by expecting every field, so a short
record is an error and a long one is read out of phase.

**What the mis-decode would have cost:** a stale reader takes the tag as the
first byte of the statement following the block and reads every statement from
there on out of place — a carried body decoded into a different statement list,
reported by nothing. The size canary cannot see it: `HirSynchronizedStmt` is
not the largest `HirStmtKind` variant, so its growth moves no pinned size.

**Why the stamp exists.** Whether a `synchronized` block's monitor can be
observed is settled once, by sema, and read by codegen, which then emits no
lock.

## 64 — `HirStmtKind::TryResources` is deleted, and every variant after it moves

**What changed:** the `HirStmtKind::TryResources(HirTryResourcesStmt)` variant,
its payload struct and the resource-declaration struct it carried are gone. The
statement has no producer — sema lowers `try (r : T = init; …) { … }` to a
`let` + `defer` block, so no node of that shape was ever built, and the variant
survived only as a tripwire for a codegen drift that cannot happen.

**Why the bytes move:** bincode writes a variant **index**, so deleting one
renumbers every variant declared after it — `Synchronized`, `Defer`, `Free`,
`FreeArray`, … all shift down by one. The enum is reached from the blob through
a generic method's carried body (`HirFunctionExport::generic_body`) and a trait
default's (`HirTraitMethodExport::default_body`).

**What the mis-decode would have cost:** a stale reader meeting a `synchronized`
block in a carried body would take its index for whichever variant moved into
that slot, read a block's struct as a different payload, and decode every
statement after it out of phase — a carried body silently becoming a different
statement list. Nothing reports it: the bytes are well-formed, and the size
canary below cannot see an enum that shrank.

## 65 — a statement releases a `Future<T>` handle nobody joins

**What changed:** `HirStmtKind::CancelFutureHandle { handle }` is added, after
`CloseStdlibHandle`, carrying the `Local` a drop-insertion pass stamps on an
abandoned `Future<T>` binding.

**Why the bytes move:** bincode writes a variant **index**, so inserting one
after `CloseStdlibHandle` renumbers `StackDtor`, `DropOwnedObject`,
`DropEnumPayload`, `DropArray`, `DropClosureEnv`, `SuperCall`, `Block`,
`ArrayFill`, `ArrayCopy`, `ArrayMove`, `NestedItem` and `Error`. The enum is
reached from the blob through a generic method's carried body
(`HirFunctionExport::generic_body`) and a trait default's
(`HirTraitMethodExport::default_body`).

**What the mis-decode would have cost:** a stale reader meeting a `stack_dtor`
in a carried body would take its index for `DropOwnedObject`, read the payload
as a different struct, and decode every statement after it out of phase — a
carried body silently becoming a different statement list, reported by nothing.

## 66 — `AtomicLowering` carries the ordering of the access

**What changed:** `AtomicLowering` gains `ordering: AtomicOrdering`, a fieldless
enum (`SequentiallyConsistent`, `Acquire`, `Release`, `AcquireRelease`) written
after `operation`.

**Why the bytes move:** `Some(AtomicLowering)` is reached from every atomic-method
stub of the blob through `HirFunction::atomic_lowering`; a tag byte appended to a
positional record shifts whatever follows it, and the stub's `Option` payload is
one byte longer than the one a 65 blob holds.

**What the mis-decode would have cost:** a stale reader would take the ordering
tag as the first byte of the field after `atomic_lowering` (`async_frame`) and
read the rest of the function record out of place — a wrong coroutine ABI for the
stub's neighbours, reported by nothing.

**Why the stamp exists.** Which ordering a stdlib atomic method carries is settled
once, by sema, from the method; codegen emits the stamped ordering and never
reads it out of a symbol name.

## 67 — a raw access can carry the alignment sema proved for its address

**What changed:** `AccessBytes` gains `ReinterpretedAligned(ProvenAlign)`, appended
after `Reinterpreted`; `ProvenAlign` is a fieldless enum (`Two`, `Four`, `Eight`,
`Sixteen`).

**Why the bytes move:** the variant is appended, so `Declared` and `Reinterpreted`
keep their indices, but the new index carries a one-byte payload that a 66 reader
does not know to consume. `AccessBytes` is reached from every field and index
access of a carried generic body, and from every call's effect summary
(`CallEffect::buffer_bytes`). The in-memory size does not move (the payload packs
into the tag's niche), so the `size_of` canary stays quiet.

**What the mis-decode would have cost:** a stale reader meeting the new index would
refuse to decode — or, were the index ever reused, take the alignment byte for the
first byte of the next field and read the rest of the access out of phase, which
for an index expression is its `bytes` verdict followed by nothing and for a call
effect shifts every later field.

### `Reason` gained the three loop-unroller verdicts

**What changed:** `Reason` gains `SourceAnnotationDecides` (a source `@unroll` /
`@vectorize` fixed the directive), `VectorMainLoopLatencyBound` (the vector main
loop `auto_vectorize` emitted) and `GatherBodyLatencyBound` (a small call-free body
reading through an index the loop does not walk in step), appended after
`SharedHandleHoldsTheArray`.

**Why the bytes move:** they do not, in the reading direction — a variant appended
at the end of an enum leaves every existing index where it was, so a 66 blob
decodes identically against 67. The change runs one way: a fresh blob may state one
of the three at a tag a 66 reader does not name, and that reader refuses the blob
rather than mis-decode it. `Reason` is never reached on its own — it rides the
`Stamped` fields a carried body holds (`HirFunction::returns_fresh_alloc`,
`HirCastExpr::narrowing_fit`), so the tags travel with whatever function carries
them.

**What the mis-decode would have cost:** nothing, and this entry is what keeps that
true. A variant appended to an enum is exactly the case the `size_of` canary cannot
see, and `Reason` is neither a measured type nor the widest variant of one — so the
naming here is the only record that the tag space grew.


## 68 — `Reason` gains the coalesce opening, and the canary is re-pinned

**What changed:** `Reason` gains `AccessorReadOpened`, appended after the loop-unroller
verdicts 67 added. It is the rule the new `accessor_coalesce` journal hook files when
it opens a `??` into the accessor's own guard — a rewrite that proves nothing about
the index, which the variant's own doc states.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append
leaves every index already written where it was, so a blob a 67 reader produced decodes
identically. `Reason` rides `Stamped<T>` on nodes a carried stdlib body holds, and the
append is what keeps that true — an insertion anywhere else would renumber every
variant after it.

**What the mis-decode would have cost:** nothing, and this entry is what keeps that
true — the case 67 already named. The bump is owed by the rule rather than by a byte:
the tag space grew and nothing mechanical can see it.

`PINNED_SCHEMA_VERSION` moves with it. The canary compares that constant to the
current version, so a bump that leaves it behind is a red test rather than a note.

## 69 — a stdlib trait states the type parameters it declares

**What changed:** `HirTraitExport` gains `generic_params: Vec<String>`, written after
`name` and before `methods`. A trait method slot that names one was already exported as
`HirTypeRef::TypeParam(i)`; the names now cross with it.

**Why the bytes move:** a length-prefixed sequence is inserted in the middle of every
trait entry of every module, so `methods` and `extends` of each trait, and every module
after the first trait, read one position out.

**What the mis-decode would have cost:** a stale reader takes the sequence's length byte
for the first byte of `methods` — a trait's contract decoded as a different list, so a
class that conforms is refused (or a wrong signature accepted) with the stdlib's own
traits as the source of the confusion.

**Why the field exists.** `trait Iterator<T>` was imported with `next : TypeParam(0)` and
nothing to bind it, so conformance compared an unbound parameter against the class's
concrete return type and refused every implementer. The names let the importing side
hold a class's `: Iterator<i32>` clause to the trait's arity; the arguments themselves
live on `HirProgram::trait_edge_args` (read through `edge_args_of`), which is never serialised.

**Snapshot:** `HirTraitExport` 72 → 96, one `Vec<String>`.

## 70 — a coroutine frame lists its owned `T[]` fields

**What changed:** `HirFunction` gains `async_array_drops: Vec<AsyncFrameArrayDrop>`, written
after `async_result_drop`. `AsyncFrameArrayDrop` is `{ field: u32, release: ArrayRelease }`,
and `ArrayRelease` is `Walked { array: HirType, element_cleanup: ArrayElementCleanup }` or
`Buffer { has_header, free_size }` — the body's own `FreeArray` or `DropArray`, carried
whole. `AsyncFrameDrop` and `AsyncDropKind` are unchanged.

**Why the bytes move:** a length-prefixed sequence is inserted in the middle of every
serialised `HirFunction` (a carried `default_body` / `generic_body`), so each field after
`async_result_drop` — `is_template_body`, the type parameters, the body — reads one position
out.

**What the mis-decode would have cost:** a stale reader takes the sequence's length byte for
the next field's first byte: a carried coroutine's body decoded out of phase, which for a
stdlib generic would surface as a wrong release or a wrong guard in code nobody sees.

**Snapshot:** the `Vec` is 24 bytes inline in the struct, so `HirFunction` 528 → 552 and the
two exports that carry one by value follow: `HirFunctionExport` 816 → 840,
`HirTraitMethodExport` 712 → 736. The encoded length of a default `HirFunction` moves
74 → 75, the empty sequence's length byte. The nodes behind the `Vec` (`ArrayRelease`'s
`HirType`) move nothing pinned.

## 71 — a generic class lists the abstract instances it names

**What changed:** `HirClassExport` gains `abstract_instances: Vec<AbstractInstanceExport>`, written
after `method_slots`. An entry is `{ name, template, args: Vec<HirTypeRef>, method_slots }` — a
generic class applied to type parameters of the class that names it (`ArrayListIterator<T0>` inside
`ArrayList<T>`), dependencies first.

**Why the bytes move:** a length-prefixed sequence is inserted in the middle of every class entry of
every module, so `is_exception` and every class after the first read one position out.

**What the mis-decode would have cost:** a stale reader takes the sequence's length byte for
`is_exception` — a class's circuit flipped, so a throwable is laid out with its tag in the wrong slot
and `message` is no longer physical field 0 — and every later entry of the module is decoded out of
phase.

**Why the field exists.** A carried generic body names an abstract instance by a declared name no stdlib
class has, so the user side could not resolve the class's own fields, signatures or bodies. Synthesis
mints each entry first; `method_slots` is what re-maps the `MethodId` of a call on it, since the user-side
method table does not share the stdlib build's order.

**Snapshot:** `HirClassExport` 320 → 344, one `Vec`.

## 72 — a trait applied to type arguments is a type of its own

**What changed:** `HirType` gains `TraitObject { trait_id, args }`, declared after
`User(id)` and before `TypeParam(u32)`. It is the type of a trait *application*
— `Source<i32>` written in a type position — which the language could not spell
before: the name resolved to `User(trait_id)` and its arguments were dropped, so
a call through the value typed its result from an unbound `TypeParam`.

**Why the bytes move:** bincode writes an enum variant **index**, and the variant
is *inserted* rather than appended, so `TypeParam` and `Error` each move one
index. `HirType` reaches the blob from every carried signature, field, local and
expression type — `HirFunctionExport::generic_body` and
`HirTraitMethodExport::default_body` embed whole `HirFunction`s — so a stale
reader meeting a `TypeParam` decodes `TraitObject`, and reads a `TypeId` and a
`Vec<HirType>` out of a `u32`.

**What the mis-decode would have cost:** a stdlib generic body's type-parameter
slot read as a trait application — the substitution that monomorphises the body
would find nothing to bind, and the body would be emitted over a type nothing
substituted, with no diagnostic at either end. `#[serde(default)]` does not save
it: bincode is positional and reports no missing variant.

**Snapshot:** unmoved. `HirType`'s size is set by its widest variant
(`Function(FunctionSig)`), and this payload is a `TypeId` beside a `Vec` — a
variant inserted into an enum is exactly the case the `size_of` canary cannot
see, so the version is the whole gate here.

## 73 — a `malloc<T>(k)` buffer states whether it lives in its frame

**What changed:** `HirNewArray` gains `confinement: FrameConfinement`, written after
`zero_data` (`supersedes` is `#[serde(skip)]` and writes nothing). `FrameConfinement` is the
two-variant enum `{ Escapes, Confined }`; a buffer is `Confined` when its one binding is never
re-bound and only indexed or measured, and sema may then place a constant-count, plain-scalar
buffer in an entry-block slot instead of on the heap.

**Why the bytes move:** a one-byte variant index is inserted in the middle of every `NewArray`
expression a carried body holds, so a stale reader takes it for the first byte of the next field
(the node's trailing fields or the following sibling expression) and decodes the rest of the body
out of phase.

**What the mis-decode would have cost:** a generic stdlib body is carried with the scope-exit
release `drop_insertion` already decided against this verdict. A buffer decoded as `Escapes`
that was stamped `Confined` goes back to the heap with its release withheld — a leak per call;
the reverse, an `Escapes` buffer decoded as `Confined`, would put a buffer that outlives the frame
on the stack. `#[serde(default)]` does not save either: bincode is positional.

`Reason` gains `FrameConfinedBuffer`, appended after `AccessorReadOpened`: an append leaves every
index already written where it was, so only the tag space grows, and the naming here is its record.

**Why it is persisted.** Unlike `supersedes`, the stamp names no node id, and the release it
gates is carried in the same body, so the two must travel together or not at all.

**Snapshot:** unmoved — a one-byte enum is absorbed by the padding of the widest `HirExprKind`
variant, and the default `HirFunction` carries no `NewArray`, so the encoded length is the same.

## 74 — a `Trait` value owes a teardown selected at run time

**What changed:** a new `HirStmtKind::DropTraitObject { trait_id, ptr, nullable }`,
placed after `DropOwnedObject`; and a new `ArrayElementCleanup::TraitObject(TypeId)`,
appended after `WeakDec`. Together they let a binding or a local array whose element
type is a bare trait release the concrete object behind it: the statement and the
cleanup tag both carry the trait, and codegen dispatches on the object's
`__type_id` over `HirProgram::trait_impl_closure`.

**Why the bytes move:** bincode writes an enum **variant index**, and
`DropTraitObject` is *inserted* into `HirStmtKind`, so every variant declared after
`DropOwnedObject` moves one index. `ArrayElementCleanup::TraitObject` is appended, so
its arrival alone moves no existing tag — but a carried body that names a
`DropTraitObject` would still decode as whatever occupied that index under the
previous version.

**What the mis-decode would have cost:** a stdlib generic body decoded out of phase —
a `DropOwnedObject` read as `DropTraitObject` (or the reverse) would free an object
through the wrong sibling (a concrete destructor instead of a tag dispatch, or a
`TypeId` read as an expression), and a `FreeArray` cleanup read as a different
element release would dtor-and-free the wrong slot. `#[serde(default)]` does not save
it: bincode is positional and reports no missing variant.

**Snapshot:** unmoved — `DropTraitObject` carries the same `TypeId` + `HirExpr` +
`bool` shape as `DropOwnedObject`, and `TraitObject(TypeId)` fits the payload of the
widest `ArrayElementCleanup` variant.

## 75 — a `match` payload binder can own the scrutinee's payload

**What changed:** two serialized `HirLocal` fields,
`binder_owns_payload: bool` and `payload_moved_out: bool`, appended after
`refcount_pair_is_net_zero`. The first says a `match` binder took the
scrutinee's union field; the second says an enum local's payload left through
such a binder.

**Why the bytes move:** `HirLocal` is carried inside every body a generic
stdlib method exports wholesale, and bincode is positional: the appended bool
adds one byte to every local record and shifts every field after it. A stale
v74 blob read under this layout would take the next byte as the following
local's id.

**What the mis-decode would have cost:** a local's `LocalId.0` read one byte
off — bindings resolved to the wrong slot in a stdlib generic body. No
`#[serde(default)]` helps: bincode reports no missing field.

**Snapshot:** unmoved — the bool is absorbed by the struct's existing padding
(`HirLocal` stays 112 bytes), and a default `HirFunction` carries no locals, so
the encoded-length pins do not move either.

## 76 — an array allocation states what its slots hold

**What changed:** one serialized `HirNewArray` field, `init: ArrayInit`
(`Unspecified` or `Zeroed`), inserted after `elem`. `new T[n]` promises zeroed
slots; the stdlib's own `malloc<T>(n)` leaves scalar slots uninitialised.

**Why the bytes move:** `HirNewArray` is carried inside every body a generic
stdlib method exports, and bincode is positional: the new enum is written as a
variant index right after the element type, so every field after it reads one
byte off. A stale v75 blob read under this layout would take the old `count`
expression's first byte as the init tag.

**What the mis-decode would have cost:** a bounds count or a buffer strategy
decoded from the wrong bytes in a stdlib generic body (`ArrayList`, `HashMap`
growth) — a wrong allocation size, silently. No `#[serde(default)]` helps:
bincode reports no missing field.

## 77 — an array allocation states what its slots hold once, as an enum

**What changed:** two serialized `HirNewArray` fields move. `init: ArrayInit` is
gone: every array allocation is `new T[n]` now, so there is no second spelling
for the field to distinguish. And `zero_data: bool` becomes
`data_init: DataInit` (`Zeroed` or `Unzeroed`), at the same position after
`runtime_check`: the clearing decision is a proof `unzeroed_alloc` can now make
for a `new T[n]`, and a stdlib generic body carries the stamp it was given.

**Why the bytes move:** `HirNewArray` is carried inside every body a generic
stdlib method exports, and bincode is positional: dropping the tag after `elem`
shifts every later field one byte earlier, and an enum tag is not the width of
the `bool` it replaces. A stale v76 blob read under this layout would take the
first byte of the strategy as the start of `count`'s discriminant.

**What the mis-decode would have cost:** a bounds count or a buffer strategy
decoded from the wrong bytes in a stdlib generic body (`ArrayList`, `HashMap`
growth) — a wrong allocation size, silently, or a buffer whose zeroing was read
as its absence. No `#[serde(default)]` helps: bincode reports no missing field.

**Snapshot:** to be re-read from the pinned-shape test; the removed tag and the
widened stamp are bytes of a variant inside `HirExprKind`, which may or may not
move a `size_of` pin.

## 78 — a call states whether control comes back from it

**What changed:** the serialized `CallEffect` of every `HirCallExpr` gains a
`returns: CallReturn` field (`Returns` or `NeverReturns`), placed after
`buffer_bytes` and before the skipped `site`. Sema stamps it when the call is
lowered, from the callee's catalogue row, so `exit(..)` and `panicMsg(..)` end
the path they are written on.

**Why the bytes move:** `CallEffect` is carried inside every body a generic
stdlib method exports, and bincode is positional: the new variant tag is one
byte read where a stale v77 blob has the next call's first field, so every
later field of the call, and of the expression tree that follows, reads one
position out.

**What the mis-decode would have cost:** a stdlib generic body decoded one byte
off — a wrong call target or argument list in `ArrayList` / `HashMap` growth,
silently. No `#[serde(default)]` helps: bincode reports no missing field.

**Snapshot:** the encoded default `CallEffect` grows from three bytes to four
(`EXPECTED_ENCODED`); the `size_of` pins are expected to hold, since the one-byte tag fits the
padding the struct carries beside its pointer-sized `site`. `returns`
also carries `#[serde(default)]` like its sibling `buffer_bytes`, which keeps a
hand-written fixture decoding; it cannot rescue a positional blob of the old
version.

## 79 — a class export states whether it declares its own destructor

**What changed:** the serialized `HirClassExport` gains `has_destructor: bool`,
placed after `is_exception`. The stdlib build sets it for a non-generic class
whose `drop()` is compiled into `stdlib.bc`; the class's `methods` list no
longer names `Class::__dtor`.

**Why the bytes move:** an appended field of a struct carried in every module
export: bincode is positional, so a stale v78 blob has the next class export's
first field where the flag is read, and every later class of the module reads
one position out.

**What the mis-decode would have cost:** every stdlib class after the first
decoded one byte off: wrong field layouts and method tables, silently. No
`#[serde(default)]` helps: bincode reports no missing field.

**Snapshot:** `HirClassExport` grows by one `bool`; the `size_of` pin for the
carried types is expected to move with it.

## 80 — what a body does with its parameters crosses

**What changed:** `HirFunctionExport` gains `kept_params: Vec<BodyKeep>`, after
`returns_fresh_alloc`, and `HirClassExport` gains `ctor_kept_params: Vec<BodyKeep>`,
after `ctor_throws`. Each row is index-aligned with the parameter list beside it and
holds the rung the exporting build's `store_away` table derived from the body.

**Why the bytes move:** a length-prefixed sequence inserted in every function entry and
every class entry: bincode is positional, so a stale v79 blob has the next field where
the length is read, and everything after the first function of a module reads out of
place.

**What the mis-decode would have cost:** every export after the first decoded off its
position: wrong signatures and method tables, silently. No `#[serde(default)]` helps:
bincode reports no missing field.

**Why the field exists.** A consumer receives a stdlib method bodiless and read each
parameter off its declared convention. `ByteArrayInputStream`'s constructor declares
`data : i8[]` and stores it in a field: the caller kept the buffer on its own release
list, the stream's teardown released it too, and a program that wrapped a buffer and
let both go out of scope aborted on the second release. Consumed through
`HirParameter::set_body_keep`, which the stdlib synthesis calls for each parameter of
the declaration it builds; `store_away` seeds a body-less function's row from it.
Prediscovery writes an empty row, superseded by the lowered-HIR export.

**Snapshot:** `HirFunctionExport` and `HirClassExport` each grow by one `Vec`; the
`size_of` pins for the carried types are expected to move with them. `HirParameter`
is unchanged on the wire: `body_keep` is `#[serde(skip)]`.

## 81 — the declared convention of a parameter crosses

**What changed:** `HirFunctionExport` gains `param_ownership: Vec<OwnershipKind>` after
`kept_params`; `HirClassExport` gains `ctor_param_ownership` after `ctor_kept_params`;
`HirTraitMethodExport` gains `receiver: Option<OwnershipKind>` after `name` and
`param_ownership` after `params`.

**Why the bytes move:** sequences and an option inserted in every function, class and
trait-method entry: bincode is positional, so a stale v80 blob has the next field where
each is read.

**What the mis-decode would have cost:** every export after the first decoded off its
position, silently. No `#[serde(default)]` helps: bincode reports no missing field.

**Why the fields exist.** A consumer rebuilt every stdlib declaration with borrowed
parameters, whatever the source said. A caller could not be told that `readBytes(mut buf)`
writes its buffer or that a `mut self` method writes the object it is called on, a class
implementing a stdlib trait was compared against a contract stripped of its prefixes, and
a `mut` parameter handed on to a stdlib function read as never mutated. Consumed by
`stdlib_class` when it builds the parameters of a native function, of an external
constructor and of a trait contract.

**Snapshot:** `HirFunctionExport`, `HirClassExport` and `HirTraitMethodExport` each grow;
the `size_of` pins move with them.

## 82 — a `Trait` value is a release a launch can hand over

**What changed:** `HandedRelease` gains a `Trait(TypeId)` variant, after `Handle`.

**Why the bytes move:** a variant appended to an enum does not move the existing indices,
but a carried body can hold a `Thread` entry's result release; a blob written by a
compiler that knows no `Trait` variant and read by one that does is a different alphabet,
and the version is the only thing that says so.

**What the mis-decode would have cost:** none for a stale blob read by the new reader, but
a new blob read by the old one decodes an unknown variant index as a decode error in a
stdlib body the user never sees.

**Snapshot:** none; `HandedRelease` is not among the pinned `size_of` types.

## 83 — an allocation the frame owns but no frame slot can hold

**What changed:** `AllocEscape` gains an `OutlivesItsSlot` variant, after `Confined`.

**Why the bytes move:** an appended variant keeps the existing indices, but every
`HeapAlloc` and closure in a carried body carries the stamp; a blob written by a compiler
that knows the variant and read by one that does not decodes an index that names nothing.

**What the mis-decode would have cost:** none for a stale blob read by the new reader. A
new blob read by the old one fails to decode a stdlib body, rather than silently reading
the release as somebody else's.

**Snapshot:** none; `AllocEscape` is not among the pinned `size_of` types.

## 84 — an inclusive range loop says whether its last step stays in the counter type

**What changed:** `HirLoopMeta` gains `inclusive_step: InclusiveStep`, after `trip_count`,
and `IntrinsicLowering` gains `FloorF32` and `CeilF32`, after `Trunc`.

**Why the bytes move:** every loop statement in a carried body holds a `HirLoopMeta`, and
bincode is positional: a blob written without the field and read by a compiler that expects
it shifts every byte after the loop's metadata by one. The two appended variants keep the
existing indices, but a blob that names one and is read by a compiler that does not know it
decodes an index that names nothing.

**What the mis-decode would have cost:** a stdlib body decoded as garbage or refused, never a
silently wrong loop; the stamp defaults to the guarded latch.

**Snapshot:** none; `HirLoopMeta` is not among the pinned `size_of` types.

## 85 — a function's raise verdict is its mask alone, and a bounds verdict names its prover

**What changed:** `HirFunction` loses `may_throw: bool`, between `fp_mode` and
`returns_owned_string`; the fact is `escapes`, which is not serialised.
`HirIndexExpr::check` and `HirLValue::Index`'s `check` become
`Stamped<BoundsCheckPolicy>`. `PassId` gains `FaultLower` after `IntrinsicContract`,
and `Reason` gains `AuthorWaived` and `SynthesisedInBounds` after `AliasHeldBySource`.

**Why the bytes move:** a removed positional field moves every later field of every
carried function one position up. Every index access in a carried body gains two
variant indices after its policy. The appended variants keep the existing indices,
but a new blob names indices an old reader does not know.

**What the mis-decode would have cost:** read by the new compiler, a stale blob hands
the old `may_throw` byte to `returns_owned_string`, so a carried function that may
raise is read as returning a string its caller owns — a free of a borrowed buffer.
Every carried index would read its neighbour's bytes as its provenance.

**Snapshot:** `EXPECTED_ENCODED` `HirFunction` 75 → 74 (a bincode `bool` is one
byte). Every `size_of` entry is unchanged: the bool sat in padding, and the
`Stamped` provenance packs beside the one-byte policy.

## 86 — the two counted array allocations hold one count proof

**What changed:** `HirNewArray` loses `runtime_check: ArrayCountCheck`, between `strategy`
and the skipped `count_ceiling`; both are replaced by `count_proof: Box<ArrayCountProof>`,
not serialised, the shape `ArrayRepeat` now carries too (its `count_proof` is boxed, and
stays skipped). `ArrayRepeat` also holds `data_init: DataInit`, `#[serde(skip)]` like its
`count_proof`: it moves no byte, and a carried repeat arrives `Zeroed` and is re-stamped by
`alloc_routing`.

**Why the bytes move:** every `new T[n]` in a carried body wrote its sign-guard variant
index after its strategy; it writes nothing there now, so every later field of the node
and every node after it reads one position up.

**What the mis-decode would have cost:** read by the new compiler, a stale blob hands the
old guard byte to `data_init`, so a carried `new T[n]` could be read as `Unzeroed` and an
owning element's teardown would walk slots nobody cleared. A carried body now arrives with
both guards, and the consuming compile's `alloc_routing` and
`array_count_check_downgrade` re-stamp it, as they already did for the ceiling.

**Snapshot:** every `size_of` entry is unchanged: one box replaces another and a one-byte
field goes, so neither payload grows, and neither is the largest expression variant. Only
the version moves.

## 87 — a result that is one of its arguments crosses

**What changed:** `HirFunctionExport` gains `returned_argument: Option<usize>`, appended
after `wait`: the argument position a function's result is, whole — the
`ResultAlias::Input` the build solved for a body. A native's Rust body is unread, so a
native carries `None`.

**Why the bytes move:** an option appended to every function entry. Bincode is
positional, so every entry after the first in a stale v86 blob would be read one field
out of place.

**What the mis-decode would have cost:** every export after the first decoded off its
position, silently. No `#[serde(default)]` helps: bincode reports no missing field.

**Why the field exists.** A consumer receives a stdlib method bodiless, and a bodiless
result read as fresh. `ProcessBuilder::addArg` and `StringBuilder::append` are Axle
bodies ending in `return self`: read as fresh, `let c = b.addArg(x);` made `c` a second
owner and the builder's registry slot was released twice, and `return sb.append(x)` left
`sb` in the frame it escaped. Consumed by `stdlib_class::native_fn` and
`stdlib_class::free_function`, into `HirProgram::stdlib_returned_arguments`, which
`result_alias` states to the solve as that input.

**Snapshot:** `HirFunctionExport` grows by one `Option<usize>` (960 → 976). Every other
`size_of` entry, and `EXPECTED_ENCODED`, is unchanged: no carried HIR type moves.

## 88 — `ArrayElementCleanup` gains the inner-buffer release

**What changed:** `ArrayElementCleanup` gains `FreeBuffer`, appended after `ValueDtor`:
the per-slot release of a `T[][]` whose every live slot is a buffer of its own, named
only under the new `ElementOwnership::buffers` evidence (not serialised).

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append
leaves every index already written where it was, so a blob an 87 reader produced decodes
identically. `ArrayElementCleanup` rides `FreeArray` and `ReclaimSlot` in carried bodies,
and the append is what keeps that true.

**What the mis-decode would have cost:** nothing — the case 68 already named. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. A unit variant moves no `size_of`, so the snapshot is unchanged.

## 89 — an integer operation carries what its overflow means

**What changed:** `HirArithBinary::exactness` was never serialised; it is now an
`OverflowSafety` whose `meaning` (`ArithOverflow`: `Exact`, `Wrapping`, `Saturating`,
`Reported`) is written, and whose `fit` (the engine's `Stamped<ArithFit>`) stays
`#[serde(skip)]`. `PassId` gains `ArithFit` and `Reason` gains `OperandsFitTheWindow` and
`SynthesisedInRange`, all appended. The same `exactness: OverflowSafety` field is added to
the three payloads that now carry it, `HirUnaryExpr` (`-x`), `HirCompoundExpr`
(`+= -= *=`) and `HirIncDecExpr` (`++` / `--`).

The same version carries two more layout moves:

- `HirType::Bounded { base, window }` (an integer type with a declared window), inserted
  after `Range`, and the new `BoundedWindow { lo, hi }`: the positional discriminants of
  `Vec`, `User`, `TraitObject`, `TypeParam` and `Error` move by one;
- `CastKind` gains `FallibleIntNarrowing`, `SaturatingIntNarrowing`, `FallibleFloatToInt`
  and `FallibleCodepoint`, inserted before `IntToFloat`: every later cast kind moves by
  four.

**Why the bytes move:** the meaning is a new positional field on `HirArithBinary`, which
rides every `+ - *` of a carried body, so every field after it reads one position out in
an 88 blob. The meaning must travel: a stdlib body that wraps on purpose (`hashCombine`,
the string hash) would otherwise decode as an exact operation and trap on the first
overflow. The appended `PassId` / `Reason` variants move no index.

**What the mis-decode would have cost:** every arithmetic node of a carried body read one
position out: a wrong operator, a wrong type, and a hash that panics where it should wrap.

## 90 — a loop carries what it is for

`HirLoopMeta` gains `role: LoopRole` (`Ordinary`, `VectorMain`), appended after its last
field. `auto_vectorize` writes `VectorMain` on the loops it emits over whole vectors, and
the unroll analysis reads it to interleave them.

The same version appends to two more enumerations the blob tags by index. `PassId` gains
`AutoVectorize`, the pass that covers a scalar remainder access with the vector loop's
restated guard. `VectorOp` gains, after `StoreCompressed` (index 30), `Sqrt`, `Floor`,
`Ceil`, `Trunc` and `Round` (indices 31 to 35), then `Gather`, `GatherAddresses` and
`LoadInterleaved { stride, member }` (indices 36 to 38); the last is the only one that
carries a payload.

**Why the bytes move:** the field rides every loop of a carried body, so every field
after a loop reads one position out in an 89 blob. The appended variants move no index.

**What the mis-decode would have cost:** every body holding a loop decoded out of step
from that loop on: a wrong statement kind, or a blob refused part-way through.

## 91 — `Reason` gains the verdicts of three folds

**What changed:** `Reason` gains `CopyRepaysItsCall`, `CopyExecutesFusedMultiplyAdd`,
`CopyHoldsFloatLoops`, `CopyCalledWithAWideVector`, `CopyHoldsAvx512Vectors`,
`CopyCallsACopyInALoop` and `HotLoopLeftForACopy`, then `DividendInsideMersenneWindow`,
`GrowCopyFoldedIntoRealloc` and `CountBoundedAbove`, all appended after the last variant 90
carried. The first seven are the rules `simd_multiversion` files when a function earns a copy
for a wider CPU level or a hot loop moves into a function of its own; the last three are the
rules the journal hooks of `mersenne_modulo`, `realloc_idiom` and `array_count_check_downgrade`
file when a site is accepted.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 90 reader produced decodes
identically. `Reason` rides `Stamped<T>` on nodes a carried stdlib body holds.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 92 — `Reason` gains the verdicts of the effect and coldness analyses

**What changed:** `Reason` gains `BodyTouchesNoMemory`, `BodyReadsOnlyThroughParameters`,
`BodyReadsOtherMemory`, `NativeLibmHasNoMemoryEffect`, `NoPathFrees`, `EveryPathThrows`,
`ArmAlwaysLeavesByThrow` and `LeadingFaultGuardArm`, appended after the last variant 91
carried. They are the rules the journal hooks of `purity`, `nofree` and `cold_fn` file when a
function or an `if` arm is accepted.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 91 reader produced decodes
identically. `Reason` rides `Stamped<T>` on nodes a carried stdlib body holds.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 93 — `Reason` gains the verdicts of the call-shape, attribute and arena-scope analyses

**What changed:** `Reason` gains `ReturnedCallTakesOnlyScalars`, `ChoiceFollowsLoadedData`,
`OwnedPointerLoadIsNonNull`, `BindingProvenNonNull`, `EveryCallerIsADirectCall` and
`ArenaStorageConfinedToIteration`, appended after the last variant 92 carried. They are the
rules the journal hooks of `tail_call`, `unpredictable_branch`, `load_abi_attrs`,
`call_convention` and `loop_arena_scope` file when a site is accepted.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 92 reader produced decodes
identically. `Reason` rides `Stamped<T>` on nodes a carried stdlib body holds.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 94 — `InlineRequest` and `Reason` gain the compiler's own inlining request

**What changed:** `InlineRequest` gains `Demanded`, and `Reason` gains `DemandedInlineAlways`,
`DemandedInlineFoldRefused` and `FusionForbiddenForTheCopies`, each appended after the last variant
93 carried. `Demanded` is what `HirFunction::demand_inlining` stamps on a copy the compiler made,
so the journal tells the compiler's request from the source's `@inline(always)`.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 93 reader produced decodes
identically. `InlineRequest` rides `HirFunction` and `Reason` rides `Stamped<T>`, both of which a
carried stdlib body holds.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 95 — `Reason` gains the forwarded read-only argument

**What changed:** `Reason` gains `ArgumentForwardedWithoutCopy`, appended after the last variant 94
carried. It is the rule the journal files when a call hands on its function's own read-only struct
parameter as the storage that function was given, instead of copying it again.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 94 reader produced decodes
identically. `Reason` rides `Stamped<T>`, which a carried stdlib body holds. The call-site fact
itself (`CallSiteFacts::read_only_arg_sources`) is not serialised: it is proved against the callers
of one build.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 96 — `Reason` gains the tail call that takes nothing from its frame

**What changed:** `Reason` gains `ReturnedCallTakesNothingFromThisFrame`, appended after the last
variant 95 carried. It is the rule the journal files when a returned call may carry `tail` because
each argument is a by-value scalar or the function's own read-only parameter passed on as the storage
it was given.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 95 reader produced decodes
identically. `Reason` rides `Stamped<T>`, which a carried stdlib body holds.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 97 — `Reason` gains three appended variants

**What changed:** `Reason` gains `ParamGrantConstCount` (the `len_source` journal's
line for a parameter whose element count comes from the one call into a split-off
function, `HirFunction::entry_buffer_counts`), `RelationalUpperBound` (an `UpperOnly`
precheck discharged by the relational engine, where `RelationalUpperAndLower` used to
overclaim both halves) and `ReadOnlyAddressIsTheCallersCopy` (the `noalias` grant on a
`ByReadOnlyAddress` parameter). All three are appended after the last variant 96 carried.

**Why the bytes move:** they do not. bincode writes a variant *index*, and an append leaves
every index already written where it was, so a blob a 96 reader produced decodes
identically. `Reason` rides `Stamped<T>`, which a carried stdlib body holds.

**What the mis-decode would have cost:** nothing, and this entry keeps that true. The bump
is owed by the rule rather than by a byte: the tag space grew and nothing mechanical can
see it. `PINNED_SCHEMA_VERSION` moves with it.

## 98 — `ArrayRepeat.uninit_ok: bool` becomes `fill_elision: FillElision`

**What changed:** the `bool` field of `HirExprKind::ArrayRepeat` that said the fill was dropped
is now the two-variant `FillElision` enum (`Written`, `Elided`), at the same position in the
variant.

**Why the bytes move:** a `bool` is written as one byte, and an enum is written as a variant index,
which is wider, so every field that follows it in an `ArrayRepeat` shifts.

**What the mis-decode would have cost:** a blob a 97 reader produced would read the first byte of
`strategy` as the high bytes of the fill verdict and every later field one position out: a wrong
allocation tier, a wrong `headered` stamp and a wrong count proof on every generic array in a
carried stdlib body. `PINNED_SCHEMA_VERSION` moves with it.

## 99 — a lambda is always a function

**What changed:** the `Lambda` variant leaves `HirExprKind`, with the table of bodies it indexed.

**Why the bytes move:** every `HirExprKind` declared after `Lambda` takes the index one below.

**What the mis-decode would have cost:** a blob a 98 reader produced would decode a function value,
a closure and every later kind as its neighbour. `PINNED_SCHEMA_VERSION` moves with it.

## 100 — an exit says where it leaves a `try`

**What changed:** `HirStmtKind` gains `LeaveTry(HirBlock)`: the rest of an exit, run
as code of the construct around the `try` it leaves. A source `try … catch … finally` is one
`TryCatch` inside another, and none carries both a clause and a `finally`.

**Why the bytes move:** the index of every variant declared after `LeaveTry` moves up by one.

**What the mis-decode would have cost:** a blob a 99 reader produced would read a release as the
variant before it. `PINNED_SCHEMA_VERSION` moves with it.

## 101 — `SpawnRuntime` gains `Coroutine`, a coroutine says who keeps its borrowed arguments

**What changed:** `SpawnRuntime`, the backing a `HirSpawn` carries, gains `Coroutine` after
its last variant: a `spawn` whose body is a state machine that needs no stack.
`HirCoroCreate` gains `lent_arguments: LentArguments` after `args`, and `AsyncFrameDrop`
gains `claim: SlotClaim` after `kind`.

**Why the bytes move:** the variant is an append and moves nothing. Each of the two new
fields adds an enum index at the end of its struct, so everything written after a
`CoroCreate` or a frame drop shifts.

**What the mis-decode would have cost:** a carried body holding a coroutine would read the
index as the start of the next field, down to the wrong releases on its frame.
`PINNED_SCHEMA_VERSION` moves with it.

## 102 — a function type has no `async` flag, and no body holds an `async` block

**What changed:** `FunctionSig` and `HirTypeRef::Function` lose their `is_async: bool`, and the
`AsyncBlock` variant leaves `HirExprKind`. `HirFunction.is_async` is now `is_machine`, at the same
position.

**Why the bytes move:** each removed `bool` was one byte, so every field after it moves up, and
every `HirExprKind` declared after `AsyncBlock` takes the index one below.

**What the mis-decode would have cost:** a blob a 101 reader produced would read the removed flag as
`is_variadic` on every function type, and decode each later expression kind as its neighbour.
`PINNED_SCHEMA_VERSION` moves with it.

## 103 — one field says whether a function is a machine

**What changed:** `HirFunction` holds `machine: MachineForm` where it held `is_machine: bool`, and
its `machine_frame: Option<TypeId>` is gone: the frame is inside `MachineForm::Resume`.

**Why the bytes move:** a `bool` becomes an enum index, with a type id behind the `Resume` one, and
every field after the old `machine_frame` moves up by one `Option`.

**What the mis-decode would have cost:** a blob a 102 reader produced would read the missing
`machine_frame` out of `frame_drops` and shift every field behind it, releases included.
`PINNED_SCHEMA_VERSION` moves with it.

## 104 — a launch's result carries its one release

**What changed:** `SpawnResult::Handed` holds `unclaimed: Option<SlotDropKind>`, and
`SpawnResult::Discarded` holds an `Option<DiscardedRelease>` (`Slot` or `Walked`) where it held an
`Option<SlotDropKind>`. The unserialised `unclaimed_release` and `result_release` are gone.

**Why the bytes move:** a handed result is followed by an `Option`, and a discarded one by the index
of the release's shape.

**What the mis-decode would have cost:** a blob a 103 reader produced would read the byte after
`Handed` as the new `Option`, and misplace every node behind the launch. `PINNED_SCHEMA_VERSION`
moves with it.

## 105 — a wait with a deadline carries the instant, not the delay

**What changed:** `HandleIsDone` holds a `HirWaitOver` (the handle and an `Option` of a deadline)
where it held the handle alone. `HirAwaitTimeout::millis` is `deadline`, and holds the instant.

**Why the bytes move:** the handle of a `HandleIsDone` is followed by an `Option`.

**What the mis-decode would have cost:** a blob a 104 reader produced would read the byte after the
handle as that `Option`, and its `timeout` would take a delay for an instant long past.
`PINNED_SCHEMA_VERSION` moves with it.

## 106 — a release in place names its storage

**What changed:** `DropEnumPayload` and `DropClosureEnv` hold a `ReleasedStorage`, a local or a field
of a machine's frame, where they held a local.

**Why the bytes move:** the local is preceded by the index of the storage's variant.

**What the mis-decode would have cost:** a blob a 105 reader produced would read the local's id as
that index, and refuse the blob or name another local. `PINNED_SCHEMA_VERSION` moves with it.

## 107 — an allocation says it shares its slot with an object made elsewhere

**What changed:** `AllocEscape` gained `SharesAHeapSlot`, appended.

**Why the bytes move:** no existing index does, but an allocation of a carried body may now hold the
new one.

**What the mis-decode would have cost:** a 106 reader meeting that index would refuse the blob as
corrupt instead of naming the version. `PINNED_SCHEMA_VERSION` moves with it.

## 108 — an unconsumed value may be an array

**What changed:** `SpawnResult::Handed::unclaimed`, `HirFunction::machine_result_drop` and
`HirJoinCreate::elem_drop` hold an `Option<ValueRelease>` where they held an `Option<SlotDropKind>`.

**Why the bytes move:** each present release is preceded by the index of its variant, and an array
carries its type and the cleanup of its slots.

**What the mis-decode would have cost:** a blob a 107 reader produced would read the kind's index as
the variant, and misplace every node behind it. `PINNED_SCHEMA_VERSION` moves with it.

## 109 — a body says it put a parameter where nobody followed it

**What changed:** `BodyKeep` gained `Unfollowed`, between `Nothing` and `Retained`.

**Why the bytes move:** the index of `Retained` and of `Sole` goes up by one.

**What the mis-decode would have cost:** a 108 reader would take a retained argument for one the
callee owns alone, and refuse a program that reads it after the call. `PINNED_SCHEMA_VERSION` moves
with it.

## 110 — an enum tag is held wider than any backing type

**What changed:** `HirEnumVariant::discriminant`, the tag of `HirExprKind::EnumCtor` and of
`HirPattern::EnumVariant`, and the tags of `HirTypeExportKind::Enum` are `i128` where they were `i64`.

**Why the bytes move:** each tag takes the encoding of a wider integer.

**What the mis-decode would have cost:** a 109 reader would take the rest of a tag for the variants
or the payload behind it. `PINNED_SCHEMA_VERSION` moves with it.

## 111 — no statement destroys a mutex

**What changed:** `HirStmtKind` lost `MutexDestroy`, which stood between `StringFree` and
`CloseStdlibHandle`. No pass built one: the last unlock evicts a lock from the registry.

**Why the bytes move:** the index of every statement kind behind it goes down by one.

**What the mis-decode would have cost:** a 110 reader would take the closing of a handle for the
destruction of a mutex, and each later kind for its neighbour. `PINNED_SCHEMA_VERSION` moves with it.

## 112 — a function says what it leaves its caller, not only that it is fresh

**What changed:** `HirFunction::returned_storage: Stamped<ReturnedStorage>` takes the place of
`returns_fresh_alloc: Stamped<bool>`, and `Reason` gains `EveryReturnPathSoleOwner` after
`EveryReturnPathFreshAlloc`.

**Why the bytes move:** a variant index stands where a bool stood, and every later `Reason` goes up
by one.

**What the mis-decode would have cost:** a 111 reader would refuse the index of `FreshAlloc` as a
bool. `PINNED_SCHEMA_VERSION` moves with it.

## 113 — an array may give up the tasks its slots hold

**What changed:** `ArrayElementCleanup` gains `CancelTask`, for the slots of a `Future<T>[]`.

**Why the bytes move:** the variant index of a cleanup is written wherever a `FreeArray`, a
`ReclaimSlot` or an enum payload carries one, and a new index stands among them.

**What the mis-decode would have cost:** a 112 reader has no such index and would refuse the
blob. `PINNED_SCHEMA_VERSION` moves with it.
