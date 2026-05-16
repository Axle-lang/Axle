# API reference

This chapter is **auto-generated** by the `axle_doc` crate from
the `.axle` sources under `crates/axle_stdlib/axle/`. Regenerate
locally to browse the full module list (the same run also
patches `docs/src/SUMMARY.md` so mdBook renders one HTML page
per module):

```bash
cargo run --release -p axle_doc
mdbook build book
```

The GitLab `pages` CI job runs the same two commands on every
push to the default branch so the published site is always in
sync with the canonical source.

> **Note** — if you're reading this exact text in the rendered
> book, `axle_doc` hasn't run yet on this checkout. After
> regeneration this page will list every module file
> (`std/collections/collections`, `std/numeric/random`, …) instead
> of this placeholder.

The narrative [overview](../overview.md) covers the **how** and
**why** of each module; this reference is the **what** — every
public symbol, its signature, and its source doc comment.

## What shows up here

- **Free functions** with their full signatures + any `///`
  doc-comment block above the declaration.
- **Classes / interfaces** — name, generics, methods.
- **Public fields only.** Stdlib classes are mostly opaque
  handles around native Rust state — their `handle : i64` cookie
  has no place in user-facing documentation. The parser already
  defaults field visibility to **private**, so a stdlib author
  opts a field into this reference by writing `public name : T,`
  explicitly.
