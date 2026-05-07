//! `!align` metadata on loads / stores with statically-known alignment.
//!
//! Filled in P2.7 from audit items 3.1.18, 3.1.33. Uses the LLVM
//! target's data layout to pick the right alignment per primitive.
