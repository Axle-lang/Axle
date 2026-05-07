//! Fast-math flags driven by `HirFunction.fp_mode`.
//!
//! Filled in P1.3 from audit item 3.1.14. Will define
//! `FpMode { Strict, Contract, Fast, Custom }` and stamp the matching
//! flag bundle (`fast`, `nnan`, `ninf`, `arcp`, `contract`, `afn`,
//! `reassoc`, `nsz`) on every `build_float_*` site.
