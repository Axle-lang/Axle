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

## Parametric factories

```rust
pub fn ll_field_gep(idx: u32) -> String;       // "field.gep.5"
pub fn ll_string_global(id: StringId) -> String; // ".str.42"
pub fn ll_tuple_field(idx: u32) -> String;       // "tuple.7"
```

## Why centralise

- **Safe refactor** — changing `"entry"` to `"function_entry"` happens in one place
- **Readability** — `LL_IF_MERGE` documents intent better than a magic string
- **Consistency** — impossible to have `"loop_header"` vs `"loop.header"` somewhere

`@reviewer` flags any string literal that looks like an LLVM label outside `labels.rs`.

## See also

- [`naming.md`](naming.md) — function / class naming
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — where labels are used
