# Perf codegen — Call/ABI overhead

**Date:** 2026-06-29
**Lens:** perf

> Consolidation only. No feature, no code edit, no behaviour change.
> Every optimisation proposed below preserves ABI correctness; where a
> change would require coordinating the declaration **and** every call
> site (a CC mismatch is UB), that constraint is called out explicitly.
> Claims I could not mechanically confirm from the read files are
> tagged **(à confirmer)** with the verification command.

---

## Résumé

The call/ABI surface is **pointer-heavy and attribute-light**. Reference
types (`class` / `trait`) already travel by opaque pointer
(`types.rs:80-88, 332-333`); static arrays decay to a pointer
(`types.rs:314-321`); enum/`Range`/tuple/nullable values travel by-value
as first-class LLVM aggregates. The function table already carries a
strong attribute set (`nounwind`, `memory(...)`, `willreturn`,
`mustprogress`, `cold`, param `noalias`/`nonnull`/`noundef`) and the
declaration honours `inlinehint`/`alwaysinline` + Internal linkage.

The remaining overhead is concentrated in four places:

| Prio | Item | One-liner |
|---|---|---|
| **P1-hot** | Refcount inc/dec emitted as opaque runtime `call`s | a single `add`/`lock add` pays a full call ABI per ref op; not inlinable (separate `.a`) |
| **P2** | No `fastcc` on internal, non-address-taken fns | C ccc pins regalloc on functions that never cross a TU boundary |
| **P2** | Post-call unwind poll lacks a cold branch-weight **(à confirmer)** | the not-thrown (hot) path may be laid out as 50/50 after every throwing call |
| **P2** | No return-value `noalias`/`nonnull` on ctors/allocators | downstream null-checks + alias pessimism on fresh heap pointers |
| **P2** | Records/tuples passed & returned by-value as first-class aggregates, no `byval`/`sret` | IR bloat (insert/extractvalue + per-call copy) on large value structs |
| **P3** | `effective_return_type` clones whole `HirFunction` (fixture path only) | negligible in production; noted under named scope |
| **P3** | `array_arg_pointer` re-spills a non-lvalue static array per call | redundant entry alloca + store when the temp feeds several calls |
| **P3** | enum-boundary coercion lifts every enum arg to the wrapper struct | a fieldless/tag-only enum could pass the bare tag |

ABI-attribute inventory (confirmed): **zero** `sret`, `byval`,
`set_call_conventions`, `fastcc`, `inreg` anywhere in `axle_codegen`.
Calling convention is LLVM-default (C, ccc=0) on every function and every
call site.

---

## Findings

### [P1-hot] — **runtime/call_builder.rs:1-4** (refcount inc/dec via `RuntimeCall`)

**Surcoût.** The module doc names `misc::{refcount_inc, refcount_dec,
lower_free, lower_throw, lower_synchronized}` as the `RuntimeCall`
consumers, i.e. a refcount bump is lowered to a `call @__axle_rc_inc(ptr)`
/ `call @__axle_rc_dec(ptr)` runtime call (same machinery as
`mutex_call` in `synchronized.rs:63-72`). A refcount adjustment is, at the
instruction level, a single `add` on the count field (and a `lock add`
for the shared/atomic tier). Emitting it as an **external** runtime call
means:

- the runtime body lives in `libaxle_runtime.a` — with the default build
  (no cross-language LTO) LLVM cannot inline the `add`, so every inc/dec
  is an opaque `call` that spills caller-saved registers and acts as an
  optimisation barrier (no reorder/CSE across it unless the runtime decl's
  `memory(...)` attrs permit it — and a refcount mutation is *not*
  `memory(none)`);
- on a hot loop that touches a shared object once per iteration this is
  the dominant per-iteration cost: the `add` is dwarfed by the call
  prologue/epilogue.

This is the single largest call-overhead item for any ref-counted
workload (`shared<T>` in a loop, collection traversal that retains).

**Fix.** Emit the count bump **inline** as IR, routed by the tier sema
already stamps (`HirLocal::slot_class` / `HeapShared` vs `HeapOwned`,
state-carriers.md:89): the owned-unique tier often needs no bump at all
(the perf doctrine's "lowest tier wins"), and the shared tier becomes an
inline `atomicrmw add`. The decision is a *sema fact* (tier / escape), so
codegen only reads it (CONV-001) and lowers the arithmetic directly
instead of a `RuntimeCall`. Keep the runtime symbol for the cold/`weak`
and cross-FFI paths; inline the hot mono-morphic case.

**Gain attendu.** Large on refcount-bound loops (the call→`add`
collapse removes a full call ABI per ref op); negligible on
allocation-bound code. Re-bench a `shared<T>`-in-loop micro after the
change; expect the inc/dec to disappear from the flamegraph.

**(à confirmer)** that inc/dec are still `RuntimeCall`s and not already
inlined: `axle build hot.axle --emit=llvm -O3` and grep for
`call @__axle_rc_`. Ref: `runtime/call_builder.rs:1-4`,
`runtime/synchronized.rs:63-72`, state-carriers.md:89.

---

### [P2] — **functions/declare.rs:28-46** + **expr/calls.rs:113** (no `fastcc` on internal fns)

**Surcoût.** `declare.rs:28-35` gives every non-native, non-`main`
function `Internal` linkage when `internal_linkage_default` is on (the CLI
sets it `true` for end-user binaries — confirmed `compiler/mod.rs:135-138`,
default `false`). But `add_function` (line 46) leaves the calling
convention at LLVM's default **C (ccc)**, and the call site
(`calls.rs:113`) sets none either. The C convention pins the
caller/callee-saved split and the argument-register assignment to the
platform ABI — a contract that only matters across a translation-unit
boundary. An `Internal` function that is **not address-taken** is private
to this module; LLVM is free to give it `fastcc` (CallConv::Fast = 8),
which lets the register allocator pass more arguments in registers and
shrink the save/restore set, improving regalloc on call-dense code.

**Fix.** Sema stamps an `is_address_taken` fact (a function referenced by
a vtable slot for `TraitMethod` dispatch, by a `Function`-typed value, or
by a spawn thunk is address-taken and must stay `ccc` — the indirect call
site can't know the CC). For every `Internal` + non-address-taken
function: `llvm_fn.set_call_conventions(8)` in `declare.rs` **and** mirror
`site.set_call_conventions(8)` at the matching direct call sites
(`calls.rs:113`, plus `super_call.rs`, the static-`Method` path). Codegen
reads the stamped eligibility (CONV-001); it does not derive
address-takenness from HIR shape.

**ABI note.** A CC set on the declaration but not on a call site (or vice
versa) is UB — the change is only sound when applied atomically to the
declaration and **all** direct callers, and only to functions proven
not-address-taken. Trait-dispatched methods (vtable entries) must remain
`ccc`.

**Gain attendu.** Small but broad (single-digit %) on call-heavy code;
largest on small leaf helpers that survive inlining. Verify the call
sites and bodies agree: `--emit=llvm` should show `fastcc` on both the
`define` and the matching `call`. Ref: `functions/declare.rs:28-46`,
`expr/calls.rs:103-156`, `compiler/mod.rs:135-138`.

---

### [P2] — **expr/calls.rs:148-154** (post-call unwind poll branch-weight)

**Surcoût.** For every callee not proven non-throwing
(`!cg.callee_may_throw(id)`), `lower_llvm_call` emits
`exceptions::emit_post_call_unwind_check` after the call site — a load of
the thread-local exception slot + a conditional branch (the polling
model). The `may_throw` gate (calls.rs:148-151) already elides this
entirely for proven-clean callees, which is the big win. What remains: the
poll that *is* emitted should declare the **not-thrown** edge as the hot
one. Without a branch-weight, LLVM lays the throw-dispatch block out as
equally likely and may keep it inline with the hot path — exactly the
I-cache/branch-prediction poisoning that `emit_guard_with` was written to
avoid for runtime guards (`call_builder.rs:262-268`,
`BranchProfile::RuntimeErrorGuard`).

**Fix.** Have `emit_post_call_unwind_check` attach a cold/unlikely
branch-weight (the not-thrown edge ≫ the dispatch edge) via the same
`branch_weights::attach` path the guard helper already uses, and ideally
`@llvm.assume`-free (the exception *can* occur, so no assume — just the
weight). The throw value is a sema fact already (`may_throw`); the weight
is a fixed cold profile.

**Gain attendu.** Moderate on call-dense throwing code (keeps the
post-call dispatch off the hot path); zero where `may_throw` already
elided the poll.

**(à confirmer)** whether `emit_post_call_unwind_check` already attaches a
branch profile — read `hir_codegen/expr/exceptions.rs` /
`exceptions/post_call_check`; if it does, this finding is void. Ref:
`expr/calls.rs:134-154`, `runtime/call_builder.rs:246-283`.

---

### [P2] — **functions/declare.rs:64-65** (no return-value `noalias`/`nonnull` on ctors/allocators)

**Surcoût.** `declare.rs` stamps **parameter**-position attributes only:
`annotated::apply` (param `noalias`) and `nullness::apply` (param
`nonnull`/`noundef`), both reading `abi_attrs` off the params
(lines 64-65). The attribute *names* exist for the return position
(`attr::names` exposes a return `noalias`, per the inventory) but no pass
wires them onto a function's return slot. A constructor / heap-allocating
helper returns a **fresh, non-null, unaliased** pointer; without `noalias`
+ `nonnull` on the return:

- every downstream `if obj == null` guard (and the implicit ones the
  runtime/codegen insert) stays live instead of folding to `false`;
- alias analysis can't prove the fresh object doesn't alias existing
  pointers, blocking store-forwarding of a field written right after
  construction and reloaded.

**Fix.** A sema analysis (`*_abi_attrs` / a `returns_fresh_alloc` fact on
`HirCallTarget::Constructor` and on allocator-shaped natives) stamps the
return-slot `noalias nonnull`; `declare.rs` reads it and calls the
existing return-attr API alongside `nullness::apply`. Pure projection of
sema's stamp — codegen derives no nullness/aliasing fact from the HIR type
(CONV-001).

**Gain attendu.** Small-to-moderate on construction-heavy code (drops the
post-alloc null check + unlocks field store-forwarding). Confirm with
`--emit=llvm`: the `define` of a ctor should carry `noalias nonnull` on
its result and the caller should drop the null branch.

**(à confirmer)** that `nullness::apply` / `annotated::apply` are
param-only and no return-attr is emitted — read
`hir_codegen/optimization/param_attrs/{annotated,nullness}.rs`. Ref:
`functions/declare.rs:56-65`.

---

### [P2] — **types.rs:79-88, 236-245, 270-276, 353-356** (records/tuples/Range by-value, no `byval`/`sret`)

**Surcoût.** `param_abi_type` routes `class`/`trait` to opaque pointers
(lines 332-333) and static arrays to pointers (314-321), but **records**
(`HirTypeDef::Struct`, absent from `class_value_type_ids` per the doc at
lines 29-31, 79), tuples (236-245), `Range<T>` (270-276) and tagged
nullables (179-184) are mapped to **first-class LLVM aggregate values**
and passed/returned by value (`function_type` line 355: `self.map(other)?
.fn_type(...)`). For a *small* value struct (≤ 2 registers, e.g.
`Range<i32>` `{i32,i32,i1}`) this is optimal — it travels in registers.
For a *large* record it forces the IR to build/destructure the aggregate
through `insertvalue`/`extractvalue` chains and a per-call copy; the
C-ABI-efficient shape is `ptr byval(%T)` for the parameter and an `sret`
out-pointer for the return above the register threshold.

**Fix.** A size-driven ABI classifier (threshold in
`axle_common::limits`, CONV-007 — *not* a local literal): records whose
LLVM size exceeds the register-pair threshold pass as `ptr byval(%T)` and
return via a hidden `sret` out-pointer; small records keep the by-value
register shape. The classification is a sema/type fact; codegen reads it
and attaches `byval`/`sret` on both the declaration and the call site
(must match — a `byval`/non-`byval` disagreement is UB). Records are
internal-only (they never cross to C today), so by-value is *sound* as-is;
this is purely a codegen-quality change.

**Gain attendu.** Realistically **bounded** — LLVM's SelectionDAG already
applies the target ABI to first-class aggregate args/returns at `-O2`
(memory-class structs get an implicit sret/stack-copy lowering), so the
backend mitigates most of it. Expect a measurable win only on large value
structs passed/returned in tight loops, and chiefly as IR-size / compile
shrinkage. Confirm before investing: `--emit=llvm` on a large-record
program and look for `insertvalue`/`extractvalue` storms + `memcpy` at
call boundaries.

**(à confirmer)** the per-program prevalence of large by-value records —
if records are overwhelmingly small, this is a non-issue. Ref:
`types.rs:79-88, 236-245, 270-276, 344-357`.

---

### [P3] — **functions/return_policy.rs:30-32** (`HirFunction` clone in fallback)

**Surcoût.** `effective_return_type` clones the entire `HirFunction`
(`let mut tmp = f.clone();`) to call `promote_main_signature()` when
`effective_return_type` was left at its `Unit` default. The in-code
comment states this branch is **fixture-only** — production HIR has the
field pre-stamped by `main_signature::run` and hits the `Cow::Borrowed`
path (line 34), avoiding the clone. So this is **not** a runtime hot-path
cost; it's noted only because `return_policy.rs` is in the named scope.

**Fix.** None warranted (the production path is already clone-free). If
ever made unconditional, clone just the two fields
`promote_main_signature` reads rather than the whole function.

**Gain attendu.** None in production (fixture path only). Ref:
`functions/return_policy.rs:23-35`.

---

### [P3] — **expr/args.rs:113-118** (static-array temp re-spilled per call)

**Surcoût.** `array_arg_pointer`'s fallback arm lowers a non-lvalue
static-array argument and spills it to a **fresh entry alloca** + store
(`entry_alloca_init`) so the callee receives a pointer. This is necessary
when the callee needs an address, but if the *same* temporary array
expression feeds several call sites it is re-lowered and re-spilled each
time — a redundant alloca + full-array store per call. (`Local`/`Param`
args already short-circuit to their existing slot address, lines 92-112,
so this only bites synthesised array temporaries.)

**Fix.** CSE the spill: cache the `(expr_id → spilled ptr)` in the
existing per-function value caches (`gep_value_cache` /
`local_load_cache`, state-carriers.md:118-141) keyed by the HIR node id,
so a repeated temp reuses the first alloca. Low priority — non-lvalue
static-array temporaries passed to multiple calls are rare.

**Gain attendu.** Small, narrow. Ref: `expr/args.rs:88-119`.

---

### [P3] — **expr/args.rs:80** (enum arg always lifted to wrapper struct)

**Surcoût.** `coerce_enum_boundary` lifts every enum-typed argument to the
`%T.<Enum>` wrapper struct (a no-op when already loaded). For a payload
enum this is required (the parameter declares the wrapper). For a
**fieldless / tag-only** enum the wrapper is a single-field struct
`{ iN tag }`, and passing it by value as a struct rather than the bare
`iN` tag is a (usually-folded) extra layer the by-value aggregate ABI must
unwrap.

**Fix.** When sema knows the enum has no payload (a tag-only enum), lower
its argument as the bare tag scalar and declare the parameter the same
way — skipping the wrapper. The "is this a tag-only enum?" decision is a
sema fact; codegen reads it (CONV-001). Likely already folded by LLVM at
`-O2`, so confirm via IR before acting.

**Gain attendu.** Negligible once LLVM SROA runs; mostly an IR-cleanliness
item. Ref: `expr/args.rs:54-81`.

---

### [info] — **expr/calls.rs:120-122** (`tail` marker, not `musttail`)

`set_tail_call(true)` stamps the **permissive** LLVM `tail` qualifier on
sema-eligible tail-position calls — it *permits* but does not *force* TCO,
and the in-code comment already records that the strict `musttail` form is
deferred to a later pass that can verify the ABI match. Not a defect;
noted so it isn't re-flagged. Deep self-recursion is the job of the
`self_tail_call` HIR pass (catalogue), which converts to a loop before
codegen — confirm that pass fires on the hot recursion rather than relying
on the `tail` hint. Ref: `expr/calls.rs:103-156`.

---

## Synthèse priorisée

1. **[P1-hot] Inline refcount inc/dec** (`runtime/call_builder.rs:1-4`).
   The one change with order-of-magnitude potential on ref-counted hot
   loops: collapse `call @__axle_rc_inc/dec` into an inline `add` /
   `atomicrmw`, routed by the sema-stamped tier (owned → often elidable,
   shared → atomic). Biggest bang, biggest blast radius — measure first
   (`--emit=llvm`, flamegraph) and re-bench a `shared<T>`-in-loop micro.

2. **[P2] `fastcc` on internal non-address-taken fns**
   (`declare.rs:28-46` + `calls.rs:113`). Broad small win on call-dense
   code. Requires a sema `is_address_taken` stamp and a coordinated
   declaration+call-site CC set (mismatch = UB; vtable methods stay
   `ccc`).

3. **[P2] Cold branch-weight on the post-call unwind poll**
   (`calls.rs:148-154`). Cheap, sound, keeps throw-dispatch off the hot
   path — *if* not already attached (à confirmer in `exceptions.rs`).

4. **[P2] Return-slot `noalias`/`nonnull` on ctors/allocators**
   (`declare.rs:64-65`). Drops post-alloc null checks + unlocks
   field store-forwarding; pure sema-stamp projection.

5. **[P2] `byval`/`sret` for large value records**
   (`types.rs:344-357`). Honest expectation: bounded — LLVM's backend
   already ABI-lowers first-class aggregates at `-O2`. Confirm IR bloat on
   a large-record program before investing; threshold in
   `axle_common::limits`.

6. **[P3] / info** — `return_policy.rs` clone is fixture-only (no
   production cost); `args.rs` temp re-spill + enum-wrapper lift are
   narrow, likely LLVM-folded; the `tail` (vs `musttail`) marker is
   intentional.

**Cross-cutting note.** None of the above is a codegen "shape decision"
invented at the emission site — every proposed gain is a **fact sema must
stamp** (tier, address-takenness, fresh-alloc, struct-size class,
tag-only-enum) that codegen then reads (CONV-001). The ABI stays correct
because each attribute/CC change is applied symmetrically to the
declaration and every call site, or not at all.
