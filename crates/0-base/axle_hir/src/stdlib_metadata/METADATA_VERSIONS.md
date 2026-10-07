# `stdlib_meta.bin` — the schema version log

One entry per bump of `CURRENT_SCHEMA_VERSION`
(`crates/0-base/axle_hir/src/stdlib_metadata/types.rs`), newest last.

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
stamped by `index_signedness` and read by the three passes that used to
rebuild it. Like `accessor` (v21) it is `#[serde(skip)]`, so the *wire*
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
