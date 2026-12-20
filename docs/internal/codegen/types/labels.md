# LLVM labels — `labels/`

**What.** The one table of every name codegen gives an LLVM basic block, global, or intrinsic.

**Why.** LLVM reads a label only as a string, so a typo produces a valid but misleading IR. Holding codegen's labels in one module keeps the naming scheme consistent and makes a rename a one-line change.

**How.** Lowerers import `LL_*` constants or call an `ll_*` factory. A literal in argument position is a lint finding.

`crates/3-codegen/axle_codegen_lowering/src/labels/` carries the LLVM label strings
codegen uses. Its `mod.rs` only declares the family files and re-exports them
flat, so every name is spelled `labels::LL_*` whichever file holds it. The
kernel (`axle_codegen_llvm_kernel`) cannot reach this module, so it names its own
labels with file-local `const`s; the `inline-symbol-literal` rule accepts that
form and rejects a literal spelled inline at the call.

## The family files

A file is named for the construct whose lowering emits its names, mirroring the
folders of `axle_codegen_lowering/src/`.

| File | What it names |
|---|---|
| `access.rs` | indexing, locks, field and receiver reads and writes |
| `aggregates.rs` | tuple, enum, range, array and struct construction and teardown |
| `allocation.rs` | heap, arena and frame allocation, array-size and bounds guards |
| `builtins.rs` | builtin call sites, FFI string cleanup, RTTI checks |
| `concurrency.rs` | spawn, await, join, coroutines, atomics |
| `control_flow.rs` | branches, loops, null-coalescing, printing, lvalue temporaries |
| `conversions.rs` | `T::from`, `T::clamp` and `char::from`: the bound compares, the clamp selects, the float window test |
| `exceptions.rs` | throw, the post-call unwind probe, failure transport, try/catch dispatch |
| `factories.rs` | the indexed `ll_*` factories, one spelling per numbered name |
| `functions.rs` | constructors, the entry block, profiler probes, function values, closures |
| `guards.rs` | runtime division and remainder guards, one family per operand kind |
| `intrinsics.rs` | `llvm.*` symbols, fixed-name and width- or lane-parametric |
| `matching.rs` | `match`, trait dispatch, safe-field access |
| `object_format.rs` | ELF section names and the producer identification |
| `operators.rs` | arithmetic, comparison, bitwise, unary and cast instructions |
| `ownership.rs` | reference counting and the `own` / `Shared` / `Weak` / `HeapOwned` transitions |
| `simd.rs` | vector builtins and operators |
| `strings.rs` | string concatenation and the inlined string clone |

Two more files exist for tests only: `testing.rs` (names shared by the
`#[cfg(test)]` harnesses that build IR through the LLVM kernel) and `tests.rs` (the
exact spelling of the factories and the cross-family uniqueness guards).

## Adding a label

1. Pick the family file of the construct that emits it; a name that fits none is
   a sign the construct wants its own file, not a catch-all.
2. Declare `pub const LL_<CONTEXT>: &str` with a documented dotted value
   (`"if.then"`), or an `ll_*` factory in `factories.rs` when the name carries an
   index or an id.
3. Give it a spelling no other label shares: LLVM renames the second of two equal
   names, which turns an IR-shape guard that asserts on the dump into a
   false negative.
4. A factory gets an exact-spelling test in `tests.rs`, plus a distinctness test
   against its near twins.
5. No `mod.rs` edit is needed for a new constant; a new family file is declared
   and re-exported there.

## Constants

The block below shows the spelling convention on a few names; the family files
listed above are the complete list.

```rust
pub const LL_ENTRY_BB: &str = "entry";
pub const LL_IF_THEN: &str = "if.then";
pub const LL_IF_ELSE: &str = "if.else";
pub const LL_IF_MERGE: &str = "if.merge";
pub const LL_WHILE_HEADER: &str = "while.header";
pub const LL_WHILE_BODY: &str = "while.body";
pub const LL_WHILE_EXIT: &str = "while.exit";
// ... several hundred LL_* constants, grouped by construct
```

The `LL_*` constants are grouped by the language construct that emits
them:

- **Allocation** — `LL_STACK_ALLOC`, `LL_SHARED_ALLOC`, plus the inlined
  arena fast-path basic blocks (`LL_ARENA_FAST_BB` / `LL_ARENA_SLOW_BB` /
  `LL_ARENA_DONE_BB`, …). The ABI-size operands of the bulk memory ops and the
  runtime frames each carry their own name — `LL_ELEM_SIZE`,
  `LL_AWAIT_BOX_SIZE`, `LL_SPAWN_RET_BOX_SIZE`, `LL_CORO_FRAME_SIZE`,
  `LL_JOIN_FRAME_SIZE`, `LL_SPAWN_ARGS_SIZE` — so a `size_of` in the IR says
  which allocation it sized.
- **Control flow** — `LL_IF_*` / `LL_IFX_*` (`if`-expr), `LL_WHILE_*`,
  `LL_FOR_*`, `LL_DO_*`, `LL_LOOP_*`, `LL_LOGIC_*` (short-circuit).
- **Match / trait dispatch** — `LL_MATCH_*` (`LL_MATCH_MERGE` /
  `_SLOT` / `_EQ` / `_VAL` / `_BIND` / `_NONEXHAUSTIVE_ABORT`, plus the
  guard-combinator blocks `LL_MATCH_AND` / `LL_MATCH_OR_{HIT,MISS,JOIN,PHI}` /
  `LL_MATCH_IS_NULL` / `LL_MATCH_COERCE` for arm-guard AND/OR chains,
  null tests, and value coercion), `LL_TRAIT_*` (the
  RTTI `switch` on the receiver's `__type_id`: `LL_TRAIT_TAG_LOAD`,
  `LL_TRAIT_DISPATCH_{SLOT,MERGE,DEFAULT,VAL}`, the per-implementor
  case base `LL_TRAIT_CASE` — the LLVM kernel's `TagSwitch` appends each arm's
  index, so the blocks read `trait.case.0`, `trait.case.1`, … — and
  `LL_TRAIT_DISPATCH_ABORT` for the vtable-drift trap on the default arm).
- **Counted loops** — a `CountedLoop` takes its names as a `CountedLoopLabels`
  set (header, body, latch and exit, plus the induction-variable, compare and
  next names). The latch names `LL_ARR_FILL_LATCH`, `LL_ARR_FREE_LATCH`,
  `LL_CONCAT_LATCH` and `LL_JOIN_RESUME_LATCH` belong to the array fill, array
  free, concatenation and join-resume walks.
- **Concurrency results** — `LL_SPAWN_RET_ABI64` / `LL_AWAIT_ABI64` name the
  value crossing into and back out of the runtime's uniform `i64` slot. One
  name per direction rather than one per encoding: the LLVM kernel's
  `widen_to_abi64` names its own intermediate steps.
- **Join header** — `LL_JOIN_LEN_GEP` and `LL_JOIN_LEN_LOAD` name the header
  GEP and the length load it feeds. Two instructions, two names: sharing one
  leaves LLVM renaming the load, and a dump guard asserting on the GEP then
  reads the wrong instruction.
- **Nullable** — `LL_NULLABLE_*` (`_PRESENT` / `_VALUE` / `_IS_NULL`
  for the present/null diamond; `_BOTH_PRESENT` / `_NEITHER` / `_SELECT`
  for two-operand nullable combines; `_STREQ` / `_STREQ_MERGE` for
  nullable-string equality).
- **Exceptions** — `LL_TRY_*` (try/catch dispatch), `LL_POST_CALL_*`
  (post-call unwind check), `LL_THROW_*`. The three exception-poll
  call-result names sit with the post-call probe:
  `LL_HAS_EXCEPTION_CALL` (`axle_has_exception()` i1, also the spawn thunk's
  poll — one emission, `post_call_check::poll_raised`),
  `LL_CLASS_ID_LOAD_CALL` (`axle_current_exception_class_id()`,
  non-clearing), `LL_TAKE_EXCEPTION_CALL` (`axle_take_exception()`,
  clears both runtime slots).
- **Safe-field `?.`** — `LL_SAFE_*` (null-guard diamond).
- **Refcount / ownership** — `LL_REFCOUNT_*`, `LL_SHARE_WRAP_FREE`,
  `LL_TRY_UNWRAP_*`, `LL_DOWNGRADE` / `LL_UPGRADE` / `LL_WEAK_DEC`,
  `LL_DROP_OWNED_*`, `LL_DROP_ENUM_*`, `LL_RECLAIM_*` (the
  `ReclaimSlot` null-check / cleanup / continuation blocks).
- **Aggregates** — `LL_TUPLE_*`, `LL_ENUM_*`, `LL_ARR_*` (array layout,
  fill loop, element cleanup), `LL_STRUCT_*`, and
  `LL_ARRAY_ARG_PTR_LOAD` (the backing-pointer load for a static-array
  argument passed by pointer).
- **Arithmetic / casts** — `LL_ADD` … `LL_FREM`, `LL_ICMP` / `LL_FCMP`,
  `LL_AND` … `LL_ASHR`, `LL_SEXT` … `LL_BITCAST`.

Guard-label families fold the per-step block names — the scalar integer div
guards (`LL_SDIV_GUARD_*` / `LL_UDIV_GUARD_*`) and the vector div/mod
guard (`LL_VDIV_GUARD_*`: `rzero` / `rneg1` / `lmin` / `ovf` / `bad` /
`any` / `panic` / `ok` / `abort` — the per-lane bad-divisor mask
steps), the array-size overflow guard (`LL_ARR_SIZE_*`), and the index
bounds guard (`LL_IDX_BOUNDS_*`). The hash-seed key globals
(`LL_HASH_SEED_LO` / `LL_HASH_SEED_HI`) are module globals rather than block
names, written from `main`'s prologue by `builtins::hash::emit_hash_seed_init`;
the `HeapOwned<T>` payload load (`LL_HEAP_PTR_LOAD`) lives here too.

## Parametric factories

```rust
pub fn ll_field_gep(i: u32) -> String;        // GEP field name
pub fn ll_string_global(id: u32) -> String;    // string-literal global
pub fn ll_const_array_global(id: u32) -> String;  // all-constant array-literal global
pub fn ll_tuple_field(i: usize) -> String;     // tuple-field name
pub fn ll_user_struct_name(name: &str) -> String;  // user struct (`T.MyClass`)
pub fn ll_match_arm(i: usize) -> String;       // match arm BB
pub fn ll_try_handler(i: usize) -> String;     // catch handler BB
```

`ll_tbaa_struct_node(name)` is keyed on the type's declared name and takes a
`&str`, never a `TypeId`: the stdlib compiles each module separately and LLVM
unifies TBAA type nodes by name when the blobs are merged, so an id-keyed label
would name one class in one module and another in a different module.

Other factories follow the same pattern (`ll_closure_env_gep`,
`ll_try_dispatch_next`, `ll_match_guard`, `ll_load_local`, `ll_spawn_arg_ptr`,
`ll_text_section`, …). The index type is not uniform: `ll_field_gep` and
`ll_string_global` take a `u32`, `ll_match_arm` and `ll_try_handler` a `usize`.

LLVM intrinsic *names* come in four forms, and none is assembled ad hoc at a
lowering site:

- **Fixed names** — `LL_INTR_*` constants: `LL_INTR_ASSUME` (`llvm.assume`),
  `LL_INTR_PREFETCH`, `LL_INTR_LIFETIME_START` / `LL_INTR_LIFETIME_END`
  (`llvm.lifetime.{start,end}.p0`), `LL_INTR_MEMCPY_INLINE_I64` /
  `LL_INTR_MEMSET_INLINE_I64`. The optimisation-intrinsic emitters
  (`optimization::intrinsics::*`) forward to these.
- **Integer-overloaded stems** — `LL_INTR_CTTZ` / `CTLZ` / `CTPOP` / `ABS` /
  `BITREVERSE` / `BSWAP` / `FSHL` / `FSHR` hold the name **without** a width
  (`llvm.cttz`). The width belongs to the call site, and LLVM's mangling
  joins the two in one kernel function,
  `axle_codegen_llvm_kernel::module::int_intrinsic_symbol(stem, bits)` (defined in
  `crates/3-codegen/axle_codegen_llvm_kernel/src/module/intrinsics.rs`) →
  `llvm.cttz.i32`, so a symbol cannot be built at one width while its
  signature is built at another. `labels::tests` pins that no stem carries a
  width suffix and that the near-twins (`cttz`/`ctlz`, `fshl`/`fshr`) stay
  distinct.
- **Vector-overloaded stems** — `ll_fma_intrinsic(lanes, scalar)` and the
  integer horizontal reductions (`ll_reduce_iadd_intrinsic(lanes, scalar)` →
  `llvm.vector.reduce.add.v4i32`; `ll_reduce_or_i1_intrinsic(lanes)` →
  `llvm.vector.reduce.or.v4i1`, used by the vector div guard to fold the
  per-lane mask to one `i1`). A float reduction has no intrinsic: it is the
  halving tree `FnBuilder::fold_lanes` emits. The lane tag belongs to the call site, and the
  `.v<lanes><lane>` mangling lives once, in
  `axle_codegen_llvm_kernel::module::vector_intrinsic_symbol(stem, lanes, lane)`,
  which each factory delegates to — the vector twin of the integer rule above.
- **Fixed-type and dual-type factories** — `ll_float_unary_intrinsic(stem, width)`
  names a unary float math intrinsic, `llvm.<stem>.f<width>`, with `stem` one of
  `sqrt`, `fabs`, `floor`, `ceil` or `trunc` on `f64`, plus the `f32` pair
  `floor` / `ceil` (`.f32`). The saturating float→int pair
  (`ll_fptosi_sat_intrinsic` / `ll_fptoui_sat_intrinsic`) mangles two types into
  one name (`llvm.fptosi.sat.i32.f64`), a shape no other intrinsic shares, so
  each keeps its own body.

So one file answers "what LLVM intrinsics does codegen declare".

## Adjacent string SSOTs (not LLVM labels)

Two other string families codegen emits are centralised in their own
homes rather than inline, on the same anti-drift principle:

- **`!llvm.loop` metadata strings** — the property names and the
  self-reference placeholder live in `axle_common::abi::loop_hints`
  (`KIND_LLVM_LOOP`, `VECTORIZE_ENABLE`, … and `LOOP_ID_PLACEHOLDER`,
  the string that fills slot 0 of a fresh loop MDTuple before it is patched
  into a `distinct` self-reference). Kept ABI-side so the
  strings codegen emits match the ones LLVM's loop passes look for.
- **Runtime-abort message strings** baked into the binary via
  `axle_panic_msg`:
  - The division divisor-guard messages (scalar + vector, zero-divisor
    and `INT_MIN / -1` overflow) live in
    `axle_codegen_lowering::ops::guard_msg` — the scalar (`arith.rs`) and
    lane-wise (`vector_div_guard.rs`) guards phrase the identical
    failure through the one module.
  - The array-alloc guard messages (`ARRAY_ALLOC_SIZE_OVERFLOW_MSG`,
    `ARRAY_ALLOC_COUNT_NEGATIVE_MSG`, `ARRAY_ALLOC_OUT_OF_MEMORY_MSG`) live in
    `axle_common::abi`, the single source for the `size overflow` /
    `count must not be negative` / `out of memory` abort strings.

## Why centralise

- **Safe refactor** — changing `"entry"` to `"function_entry"` happens in one place
- **Readability** — `LL_IF_MERGE` documents intent better than a magic string
- **Consistency** — impossible to have `"loop_header"` vs `"loop.header"` somewhere

`axle_internal_lint`'s `inline-symbol-literal` rejects a literal in argument position that should come from here.

## See also

- [`naming.md`](naming.md) — function / class naming
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — where labels are used

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Labels named by file-local `const`s inside `axle_codegen_llvm_kernel` sit outside `labels/` | Accepted by the lint, not centralised | A kernel-side label table that `labels/` re-exports, in `axle_codegen_llvm_kernel/src/` |
| The index type of the `ll_*` factories is `u32` for some and `usize` for others | Not unified | One index newtype shared by `ll_field_gep`, `ll_match_arm` and `ll_try_handler` in `labels/` |
| Runtime-abort strings have two homes: the division messages in `axle_codegen_lowering::ops::guard_msg`, the array messages in `axle_common::abi` | Two SSOTs for one kind of string | A move of `guard_msg`'s strings into `axle_common::abi`, next to the array messages |
