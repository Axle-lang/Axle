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
