# LLVM labels — `labels.rs`

`crates/axle_codegen/src/labels.rs` carries **all** LLVM label strings used by codegen. No labelled string literal outside this file.

## Constants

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

- **Allocation** — `LL_HEAP_ALLOC`, `LL_STACK_ALLOC`, `LL_ARENA_ALLOC`,
  `LL_SHARED_ALLOC`, plus the inlined arena fast-path basic blocks
  (`LL_ARENA_FAST_BB` / `LL_ARENA_SLOW_BB` / `LL_ARENA_DONE_BB`, …).
- **Control flow** — `LL_IF_*` / `LL_IFX_*` (`if`-expr), `LL_WHILE_*`,
  `LL_FOR_*`, `LL_DO_*`, `LL_LOOP_*`, `LL_LOGIC_*` (short-circuit).
- **Match / trait dispatch** — `LL_MATCH_*`, `LL_TRAIT_*` (the
  RTTI `switch` on the receiver's `__type_id`: `LL_TRAIT_TAG_LOAD`,
  `LL_TRAIT_DISPATCH_{SLOT,MERGE,DEFAULT,VAL}`, the per-implementor
  `ll_trait_case(i)` factory, and `LL_TRAIT_DISPATCH_ABORT` for the
  vtable-drift trap on the default arm).
- **Exceptions** — `LL_TRY_*` (try/catch dispatch), `LL_POST_CALL_*`
  (post-call unwind check), `LL_THROW_*`.
- **Safe-field `?.`** — `LL_SAFE_*` (null-guard diamond).
- **Refcount / ownership** — `LL_REFCOUNT_*`, `LL_SHARE_WRAP_FREE`,
  `LL_TRY_UNWRAP_*`, `LL_DOWNGRADE` / `LL_UPGRADE` / `LL_WEAK_DEC`,
  `LL_DROP_OWNED_*`, `LL_DROP_ENUM_*`, `LL_RECLAIM_*` (the
  `ReclaimSlot` null-check / cleanup / continuation blocks).
- **Aggregates** — `LL_TUPLE_*`, `LL_ENUM_*`, `LL_ARR_*` (array layout,
  fill loop, element cleanup), `LL_STRUCT_*`.
- **Arithmetic / casts** — `LL_ADD` … `LL_FREM`, `LL_ICMP` / `LL_FCMP`,
  `LL_AND` … `LL_ASHR`, `LL_SEXT` … `LL_BITCAST`.

Guard-label families fold the per-step block names — the scalar div
guards (`LL_SDIV_GUARD_*` / `LL_FDIV_GUARD_*`) and the vector div/mod
guard (`LL_VDIV_GUARD_*`: `rzero` / `rneg1` / `lmin` / `ovf` / `bad` /
`any` / `panic` / `ok` / `abort` — the per-lane bad-divisor mask
steps), the array-size overflow guard (`LL_ARR_SIZE_*`), and the index
bounds guard (`LL_IDX_BOUNDS_*`). The hash-seed key globals
(`LL_HASH_SEED_LO` / `LL_HASH_SEED_HI`) and the `HeapOwned<T>` payload
load (`LL_HEAP_PTR_LOAD`) live here too.

## Parametric factories

```rust
pub fn ll_field_gep(i: u32) -> String;        // GEP field name
pub fn ll_string_global(id: u32) -> String;    // string-literal global
pub fn ll_tuple_field(i: usize) -> String;     // tuple-field name
pub fn ll_user_struct_name(name: &str) -> String;  // user struct (`T.MyClass`)
pub fn ll_match_arm(i: usize) -> String;       // match arm BB
pub fn ll_try_handler(i: usize) -> String;     // catch handler BB
```

LLVM intrinsic *names* are factories too — `ll_fma_intrinsic(lanes,
scalar)`, the horizontal reductions
(`ll_reduce_fadd_intrinsic(lanes, scalar)` → `llvm.vector.reduce.fadd.v8f32`;
`ll_reduce_or_i1_intrinsic(lanes)` → `llvm.vector.reduce.or.v4i1`, used
by the vector div guard to fold the per-lane mask to one `i1`), the bit
intrinsics (`ll_cttz_intrinsic` / `ll_ctlz_intrinsic` /
`ll_ctpop_intrinsic` / `ll_abs_intrinsic`), and the saturating
float→int (`ll_fptosi_sat_intrinsic`) — so an intrinsic spelling is
never assembled ad hoc at a lowering site.

## Why centralise

- **Safe refactor** — changing `"entry"` to `"function_entry"` happens in one place
- **Readability** — `LL_IF_MERGE` documents intent better than a magic string
- **Consistency** — impossible to have `"loop_header"` vs `"loop.header"` somewhere

`@reviewer` flags any string literal that looks like an LLVM label outside `labels.rs`.

## See also

- [`naming.md`](naming.md) — function / class naming
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — where labels are used
