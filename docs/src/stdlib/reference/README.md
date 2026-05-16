# API reference

This chapter is **auto-generated** by the `axle_doc` crate from
the `.axle` sources under `crates/axle_stdlib/axle/`. Each module
page follows a Javadoc-inspired layout: a package index, summary
tables (Constructor / Method / Field), then detail cards with
each declaration's full signature and parsed `@param` /
`@return` / `@throws` tags.

Regenerate locally to populate the full module list (the same
run also patches `docs/src/SUMMARY.md` so mdBook renders one
HTML page per module):

```bash
cargo run --release -p axle_doc
mdbook build book
```

The GitLab `pages` CI job runs the same two commands on every
push to the default branch so the published site is always in
sync with the canonical source.

> **Note** — if you're reading this exact text in the rendered
> book, `axle_doc` hasn't run yet on this checkout. After
> regeneration this page lists every module file
> (`std/collections`, `std/numeric/random`, …) instead of this
> placeholder.

The narrative [overview](../overview.md) covers the **how** and
**why** of each module; this reference is the **what** — every
public symbol, its signature, and its source doc comment.

## What shows up here

- **Free functions** in a Function Summary table at the top with
  one-line descriptions, then a Function Detail section with
  each function's full signature and `///` doc block.
- **Classes / interfaces** — name, generics, `extends` /
  `implements` clause, then per-class Summary + Detail tables
  for constructors, methods, and fields.
- **Public fields only.** Stdlib classes are mostly opaque
  handles around native Rust state — their `handle : i64` cookie
  has no place in user-facing documentation. The parser defaults
  field visibility to **private**, so a stdlib author opts a
  field in with `public name : T,` explicitly.
- **Javadoc tags** parsed from `///` doc bodies:
  `@param`, `@return`, `@throws`, `@see`, `@since`, `@deprecated`.
  Rendered as a dedicated definition list under each member.
- **Module path collapsing.** A package entry point named after
  its parent directory (`text/text.axle`, `collections/collections.axle`)
  shows as `std/text`, `std/collections` — no duplicated segment.
  Submodule files (`text/json.axle`) keep their leaf name.
