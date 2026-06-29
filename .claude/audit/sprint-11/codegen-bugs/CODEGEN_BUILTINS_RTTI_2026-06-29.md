# Codegen bugs — Builtins & RTTI

**Date:** 2026-06-29

**Lens:** Deep bug hunt in the builtins lowering (`print`/`format`,
`hash` seed usage, `bits` clz/ctz/popcount edge at 0, `string`
len/byte primitives) and in RTTI / trait dispatch codegen (tag
load offset, `is`/`as` downcast, vtable slot resolution, `super`
call). Hunting: compiler panics (`into_*_value()` asserts), buffer /
format-string safety, wrong vtable slot, OOB rtti walk, lost
exceptions. Scope: `hir_codegen/builtins/{mod,bits,hash,print,strings}.rs`,
`expr/{rtti,trait_dispatch,super_call}.rs`, `rtti_tag.rs`. Read-only
consolidation lens — no code edited, no test contract touched. Two
sema-side invariants (`trait_vtables` subclass rows, `Nullable` inner
types, `super`-call unwind poll) were confirmed against
`crates/axle_sema/` to settle severities; those are cited inline.

---

## Résumé

The bit-intrinsic, hash, and string-primitive lowerings are sound on
their edge cases: `cttz`/`ctlz` pin `is_zero_poison = false` so
`count(0)` returns the bit width (`bits.rs:42/56/69/83`, documented in
the module `//!`), `popcnt`/`bitreverse`/`bswap` need no poison flag,
the funnel-shift rotate reproduces `n mod 64` including the `n=0`/`n=64`
edges (`bits.rs:169-176`), and the SplitMix64 inline mix is double-keyed
so the seed is non-recoverable from an output (`hash.rs:162-213`).
Print format strings are **fixed** `PrintfSpec`s pulled from
`axle_common::abi::printf_spec` (`print.rs:120-122`) with the trailing
`\n` appended in-process — there is **no** user-controlled format
string, so no format-string injection surface. The `string_byte_len`
strlen loop and PHI are correct (`strings.rs:114-133`). Trait dispatch
covers subclasses correctly — `trait_vtables` materialises a row per
class **including** inherited impls via `program.base_chain` (confirmed
`crates/axle_sema/src/hir_analyses/trait_vtables.rs:51-64`, test
`test_trait_vtables_inherited_impl_populates_subclass`), so a subclass
instance's `__type_id` matches its own switch case rather than aborting.

Three real defects survive, one of them a compiler-crashing panic on
ordinary user code:

- **B1 (S1)** — `print(x)` where `x : i32?` (any scalar-nullable)
  panics the compiler: `coerce_print_arg` routes every `Nullable(_)`
  through `ptr_to_i64`, whose `into_pointer_value()` asserts on the
  `{ i1, T }` struct that scalar-nullables lower to.
- **B2 (S2)** — `super(args)` to a throwing base constructor never
  polls the unwind flag; the exception is silently dropped and the
  derived constructor proceeds over a partially-built object.
- **B3 (S2, à confirmer)** — `x is T` where `x` is an **upcast**
  throwable (exception) class reads the runtime tag at the *static*
  class's trailing offset, which diverges from the *derived* class's
  stamp offset → wrong RTTI answer (silent miscompile), unless sema
  routes exception type-tests by name before reaching `type_check`.

Plus a systemic CONV-023 exposure (**B4**): several builtin lowerings
use the panicking `into_pointer_value()` / `into_int_value()` downcasts
instead of the project's own non-panicking `expect_pointer(site)`
helper. `trait_dispatch.rs:58-64` is the reference good pattern.

VERDICT: **BLOCKED** — 1×S1 (compiler panic on valid code) + 2×S2.

---

## Findings

### B1 — `print(scalar_nullable)` panics the compiler (S1, CONFIRMED)

`crates/axle_codegen/src/hir_codegen/builtins/print.rs:136-140`

```rust
HirType::HeapOwned(_)
| HirType::HeapShared(_)
| HirType::HeapWeak(_)
| HirType::Borrow(_)
| HirType::Nullable(_) => Ok((&PRINTF_LD_SPEC, ptr_to_i64(cg, value)?)),
```

`ptr_to_i64` (`print.rs:217-227`) does
`value.into_pointer_value()` — an inkwell assertion that **panics** when
the value is not a `PointerValue`.

`HirType::Nullable` admits **any** inner type, not just references:
- `crates/axle_hir/src/ty/mod.rs:126-127` — `Nullable(Box<HirType>)`,
  no restriction.
- `crates/axle_sema/src/assignability/rules.rs:216-232` — `let x : i32? = null;`
  and `let x : i32? = 42;` both typecheck; nullable scalars are a
  language feature.
- `crates/axle_codegen/src/hir_codegen/nullable.rs:3-5` — a
  `T | null` over a non-pointer scalar (`i32`, `f64`, …) lowers to a
  **tagged `{ i1 present, T value }` struct**, *not* a pointer (no
  spare sentinel in the scalar's value space).

So `print(x)` / `println(x)` with `x : i32?` (or `f64?`, `bool?`, …)
lowers the argument to a `{ i1, i32 }` struct value, hands it to
`ptr_to_i64`, and `into_pointer_value()` asserts → compiler panic. This
is reachable from trivial, well-typed user code, violating CONV-021 /
CONV-023 (no panic family; failures must be typed `Internal` data).

The `match` is otherwise exhaustive and deliberately enumerated
(CONV-003 comment at `print.rs:142-158`), but it conflates
pointer-nullable with scalar-nullable under one arm.

FIX: split `Nullable(inner)` by `inner`: pointer/class inner →
`ptr_to_i64` as today; scalar inner → load the `value` field from the
tagged struct (mirroring `nullable.rs`) and route to the inner type's
`PrintfSpec`, or surface a typed `internal_err` if printing a nullable
is intentionally unsupported. Do **not** leave `into_pointer_value()`
on a path reachable from user types.

---

### B2 — `super(...)` to a throwing base ctor drops the exception (S2, CONFIRMED)

`crates/axle_codegen/src/hir_codegen/expr/super_call.rs:59-63`

```rust
let lowered = args::lower_args_prepended(cg, self_val, &sc.args)?;
cg.mcg
    .builder
    .build_call(base_ctor, &lowered, labels::LL_SUPER_CTOR)?;
Ok(())                       // ← no emit_post_call_unwind_check
```

The statement dispatcher (`stmt/dispatcher.rs:138`,
`HirStmtKind::SuperCall(sc) => super_call::lower_super_call(cg, sc)`)
adds no wrapping poll either. Constructors can be throwing (`! E`, per
the error-model design), so a base constructor that throws leaves the
exception pending and the **derived** constructor keeps running over a
half-initialised object — the exception is observed late or lost.

Contrast the regular call path, which always polls unless the callee is
proven non-throwing:

`crates/axle_codegen/src/hir_codegen/expr/calls.rs:148-154`

```rust
let skip_check = match callee_id {
    Some(id) => !cg.callee_may_throw(id),
    None => false,
};
if !skip_check {
    exceptions::emit_post_call_unwind_check(cg, Some(expr_id))?;
}
```

`super_call.rs` bypasses this entirely — the only call-emitting site
that forgets the unwind poll.

FIX: after the `build_call`, emit
`exceptions::emit_post_call_unwind_check(cg, …)` gated on
`cg.callee_may_throw(ctor_fid)` (the `HirSuperCall` would need to carry
a node id for the check, or reuse the enclosing statement span). This
restores parity with `calls.rs`.

---

### B3 — `is` on an upcast throwable reads the tag at the wrong offset (S2, à confirmer)

`crates/axle_codegen/src/hir_codegen/expr/rtti.rs:30-58` +
`rtti_tag.rs:55-96`

`type_check` resolves the tag pointer through
`tag_slot_ptr(receiver_st, recv_ptr, recv_class)` where `recv_class` is
the receiver's **static** type. `tag_slot_index` (`rtti_tag.rs:58-64`)
returns `0` for a normal (header) class but `class_field_count(ty)` —
the **trailing** slot — for a throwable class.

For normal classes this is correct under upcast: the tag is at offset 0
regardless of how derived the runtime object is. For **throwable**
classes it is not: the stamp is written at the *most-derived* class's
field-count offset (`stamp_tag`, `rtti_tag.rs:100-112`, "stamp the
most-derived TypeId.0"), but the read here uses the *static base*'s
field count. If a derived exception adds fields, `class_field_count(base)
!= class_field_count(derived)`, so the load lands on a **user field**,
not the tag → `x is SomeException` returns a garbage answer (silent
miscompile).

`type_check` does not exclude throwables: its guard only requires
`HirTypeDef::Class { .. }` (`rtti.rs:39-41`), which throwable classes
satisfy. The `rtti_tag` module `//!` (lines 12-17) states throwables are
"dispatched by name + `subclass_closure`, never by reading the object's
tag" — which suggests sema *may* lower exception type-tests by name
before they reach `type_check`. Whether `x is E` on an upcast exception
receiver can actually reach this tag-read path is the open question
(**à confirmer**): if it can, this is a live miscompile; if sema always
routes exception `is` by name, this is dead-but-fragile code that should
assert non-throwable like `trait_dispatch` does.

FIX (if reachable): route exception type-tests through the name /
`subclass_closure` mechanism (consistent with `catch`), or give throwable
classes a tag at a position independent of field count so base and
derived agree. At minimum, guard `type_check` to reject throwable
receivers with a typed `internal_err` so a drift is loud, not silent.

---

### B4 — panicking inkwell downcasts bypass the `expect_pointer` safe helper (S2/S3, systemic)

The project ships a non-panicking downcast precisely to avoid this:
`crates/axle_codegen/src/hir_codegen/ctx/llvm_helpers.rs:24-34`
(`BasicValueExt::expect_pointer(site) -> Result<…>`, returns a typed
`internal_err` instead of asserting), and `as_ptr_or_spill`
(`spill.rs:23-32`) for the value→pointer case. `trait_dispatch.rs:58-64`
is the reference good citizen — it explicitly matches the receiver and
returns `TRAIT_DISPATCH_RECEIVER_NOT_PTR` "instead of letting inkwell's
`into_pointer_value` panic on a mismatch".

The builtin / hash / string lowerings instead use the raw, panicking
forms on values whose category rests on a sema↔codegen invariant:

- `print.rs:224` — `value.into_pointer_value()` in `ptr_to_i64` (the
  live B1 instance; also covers Heap*/Borrow arms).
- `hash.rs:98` — `lowered.into_pointer_value()` for `User(_)`.
- `hash.rs:176` — `v.into_int_value()` in `inline_mix_i64`;
  `hash.rs:254` — `v.into_int_value()` in `widen_int_to_i64`;
  `hash.rs:174-175` — `k0/k1.into_int_value()`.
- `strings.rs:38-39` — `s_val.into_pointer_value()` /
  `cg.lower_expr(&args[1])?.into_int_value()`.
- `strings.rs:89` — `s_val.into_pointer_value()`.
- `bits.rs:189,203,244` — `…into_int_value()` on the lowered operand.

Each is "safe by sema invariant", but the same was true of B1 until a
scalar-nullable slipped through. These are undocumented panics (no
`// SAFETY`, not an `.expect("<invariant>")`), so a future sema change
turns any of them into a compiler crash with no diagnostic.

FIX: replace with `expect_pointer(site)` / a matching
`expect_int(site)` (or `as_ptr_or_spill` where a spill is acceptable) so
a category mismatch surfaces as a typed `Internal` error naming the
site, per CONV-023. Priority order: `print.rs:224` (live), then `hash`
(`User`/int), then `strings`/`bits`.

---

### Notes / non-defects

- **N1 (low, à confirmer)** — `rtti.rs:105-117` `reaches()` bounds the
  base walk by `axle_common::limits::MAX_INHERITANCE_DEPTH` with a
  pre-increment (`depth += 1` before the lookup). A chain exactly
  `MAX_INHERITANCE_DEPTH` deep is covered; confirm sema's enforced
  maximum is the same constant so a borderline-deep `is` is never
  mis-classified as `false`. No crash either way (bounded loop), only a
  potential false-negative on a pathologically deep hierarchy.
- **Positive** — no format-string injection: every printf spec is a
  fixed `PrintfSpec` (`print.rs:120-133`), `\n` appended in-process;
  `Bool` zero-extends (never `sext i1 1 → -1`, `print.rs:125`).
- **Positive** — `bits` zero edges are correct and documented
  (`is_zero_poison=false` ⇒ `cttz(0)/ctlz(0)=width`).
- **Verified SAFE** — trait dispatch subclass coverage
  (`trait_vtables.rs:41-64`, base-chain walk + per-class row); the
  default `axle_panic_msg` arm (`trait_dispatch.rs:135-140`) is reached
  only on a genuine table/class drift, not on legitimate subclasses.

---

## Responsabilités mal placées

1. **Unwind-poll responsibility is split across call-emitting sites.**
   `calls.rs` polls after every possibly-throwing call; `super_call.rs`
   forgets (B2). The "poll after a call that `may_throw`" decision should
   live in one shared emit helper that every call site (user call,
   method, trait dispatch, super) funnels through, so no site can omit
   it. As-is, each new call-emitting lowerer must remember the poll by
   convention — exactly the kind of silent omission CONV-003's
   exhaustiveness philosophy exists to prevent.

2. **Tag-offset knowledge is consulted two ways.** `rtti_tag.rs` is
   declared the "single owner of where the slot lives"
   (`rtti_tag.rs:18-23`), and `rtti.rs:50` honours it via
   `tag_slot_ptr`. But `trait_dispatch.rs:71-76` re-asserts the offset
   independently (`build_load` directly at offset 0). The trait path
   proves non-throwable, so offset 0 is valid — but it duplicates the
   layout decision the module claims to own. Route it through
   `tag_slot_ptr` (or a thin `header_tag_ptr` wrapper) so the offset has
   one source of truth (see Doublons).

3. **Descendant-closure derivation lives in codegen.** `rtti.rs:85-117`
   (`collect_descendants` / `reaches`) walks `cg.indices.class_bases` at
   codegen to compute the subtype closure of `T` for `x is T`. This is a
   *fact* (the set of subtypes) computed by graph-walking in codegen —
   the same class of fact CONV-001 keeps in sema. Sema already computes a
   `subclass_closure` for exceptions; a per-`TypeId` descendant set
   stamped once in sema would let `is` checks read a field instead of
   re-walking the hierarchy (and would unify the two subtype mechanisms —
   `is` walks descendants, trait dispatch reads sema-stamped
   `trait_vtables` rows; today these are maintained independently).
   Borderline (it reads a codegen index, not the HIR, so it does not trip
   `check_no_hir_walker_in_codegen.sh`), but it is the spirit of the
   drift CONV-001 guards against.

---

## Doublons

1. **Two readers of the `__type_id` tag.** `rtti.rs:50` (offset-aware,
   via `tag_slot_ptr`) vs `trait_dispatch.rs:71-76` (hardcoded direct
   load at offset 0). Both depend on "normal class ⇒ tag at offset 0".
   If the header layout ever changes (e.g. a second header word),
   `rtti.rs` updates through `rtti_tag.rs` while `trait_dispatch.rs`
   silently keeps reading offset 0. Consolidate by having
   `trait_dispatch` call `tag_slot_ptr` (it already proves the receiver
   is a non-throwable class, so the offset is 0 and the call is free).

2. **Parallel int-widening helpers.** `hash.rs:250-264`
   (`widen_int_to_i64`, zext to i64) and `print.rs:165-195`
   (`sext_to_i32` / `zext_to_i32`). Same shape (conditional extend by
   current bit-width), different targets/signedness. Not an exact
   duplicate, but both re-implement "extend a sub-width int to a fixed
   width" with their own `get_bit_width()` guard; a shared
   `extend_int_to(cg, v, target_ty, signed)` helper would remove the
   repetition and the per-site sign/zero choice that B-class width bugs
   hide in.

3. **Descendant set vs trait_vtables rows** (see Responsabilités #3) —
   two independently-maintained encodings of "the concrete classes that
   satisfy a supertype". Not literal code duplication, but a conceptual
   one: a single sema-stamped subtype index could back both.

---

## Synthèse priorisée

| # | Sév | Fichier:ligne | Défaut | Statut |
|---|-----|---------------|--------|--------|
| B1 | 🔴 S1 | `builtins/print.rs:140` (+`:224`) | `print(i32?)` → `into_pointer_value()` panic sur le struct `{i1,T}` du scalar-nullable | CONFIRMÉ |
| B2 | 🟠 S2 | `expr/super_call.rs:59-63` | `super(...)` vers un ctor base throwing ne poll pas l'unwind → exception perdue | CONFIRMÉ |
| B3 | 🟠 S2 | `expr/rtti.rs:50` + `rtti_tag.rs:58-64` | `x is E` sur exception upcast lit le tag à l'offset de la classe statique (≠ stamp dérivé) | à confirmer (atteignabilité) |
| B4 | 🟠 S2 / 🟡 S3 | `hash.rs:98/176/254`, `print.rs:224`, `strings.rs:38-39/89`, `bits.rs:189/203/244` | downcasts `into_*_value()` panic-ants au lieu de `expect_pointer(site)` | systémique |
| N1 | 🟡 note | `expr/rtti.rs:105-117` | borne de profondeur d'héritage — vérifier l'égalité avec le max sema | à confirmer |

Ordre de correction recommandé : **B1** (panic compilateur sur code
utilisateur valide, bloquant) → **B2** (exception silencieusement
perdue, sémantique d'erreur cassée) → **B4** au site `print.rs:224`
(corrige B1 par construction si on passe par `expect_pointer`) → **B3**
(lever d'abord l'ambiguïté d'atteignabilité côté sema, puis fixer ou
garder). Aucun changement de contrat de test requis ; tous les correctifs
sont locaux et remplacent un panic implicite par un `internal_err` typé
ou un poll d'unwind manquant.
