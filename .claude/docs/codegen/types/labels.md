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
// ... 60+ total
```

Guard-label families follow the `<op>.guard.<step>` scheme — e.g. the
scalar div guards (`LL_SDIV_GUARD_*` / `LL_FDIV_GUARD_*`) and the
vector div/mod guard (`LL_VDIV_GUARD_*`: `rzero` / `rneg1` / `lmin` /
`ovf` / `bad` / `any` / `panic` / `ok` / `abort` — the per-lane
bad-divisor mask steps).

## Parametric factories

```rust
pub fn ll_field_gep(i: u32) -> String;       // "f.5"
pub fn ll_string_global(id: u32) -> String;   // ".str.42"
pub fn ll_tuple_field(i: usize) -> String;    // "t.7"
```

LLVM intrinsic *names* are factories too — `ll_reduce_fadd_intrinsic(lanes, scalar)`
(`llvm.vector.reduce.fadd.v8f32`), `ll_reduce_or_i1_intrinsic(lanes)`
(`llvm.vector.reduce.or.v4i1`, used by the vector div guard to fold the
per-lane mask to one `i1`), and friends — so an intrinsic spelling is
never assembled ad hoc at a lowering site.

## Why centralise

- **Safe refactor** — changing `"entry"` to `"function_entry"` happens in one place
- **Readability** — `LL_IF_MERGE` documents intent better than a magic string
- **Consistency** — impossible to have `"loop_header"` vs `"loop.header"` somewhere

`@reviewer` flags any string literal that looks like an LLVM label outside `labels.rs`.

## See also

- [`naming.md`](naming.md) — function / class naming
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — where labels are used
