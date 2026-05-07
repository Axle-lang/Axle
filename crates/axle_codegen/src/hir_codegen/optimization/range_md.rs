//! `!range` metadata on integer / bool / enum-tag loads.
//!
//! Filled in P2.4 from audit item 3.1.3. Boolean loads get
//! `[0, 2)`, enum tags get `[0, n_variants)`, integer ranges fed by
//! `axle_sema::bounds::infer`. Coupled with `@llvm.expect.i1` (3.1.13).
