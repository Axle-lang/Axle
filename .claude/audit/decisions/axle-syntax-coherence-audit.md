# Axle — syntactic coherence: the two decisions that remain

> Original audit: thirteen incoherences found across the lexer, the parser, sema,
> codegen, the stdlib and the corpus. **Verified on 9 August 2026: the workstream is
> delivered** (C1→C15), and the detail of the fifteen steps lives in `git log`. Only
> the two decisions that must not be reopened survive here, because they were taken
> *against* the initial proposal — and a reader who found the proposal without the
> decision would redo the work backwards.
>
> Last review: 2026-11-29

## 1. Instantiation stays `new MyClass()`

The original proposal aligned instantiation on static access:
`MyClass::new()`, with `constructor` replaced. It was **tried, then abandoned**
before commit, and decided the other way: `new X()` and the keyword `constructor`
stay. Only static *method* access goes through `::`.

The distinction that justifies it: `::` names a path (module, enum variant, static
method); `new` is an allocation operator, not a path. Merging them would have made
`MyClass::new()` read as one static call among others, where the site allocates and
constructs.

## 2. The nullable stays `T | null`

The original proposal adopted the `T?` suffix. The decision taken is to **keep
`T | null`**, and the spec was aligned in that direction (`language.md`,
`sema/typing/{nullable-narrowing,assignability}.md`). A possible `Optional<T>` is a
separate subject, not a rewrite of the nullable surface.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| The field separator between class fields is still not tightened: `parse_field_separator` (`axle_parser/src/declarations/structs/mod.rs`) accepts a comma, a semicolon or nothing. Only the corpus was normalised to `;`, the grammar was not. | Not started | the field-separator rule of `axle_parser` | PROP-029 (`features.md` §15.5) |
