//! Names shared by the `#[cfg(test)]` harnesses that build IR through the kernel.

// Used by `#[cfg(test)]` modules that build LLVM IR through the kernel to
// pin invariants on small carrier helpers (`slot`, `ctx`, …). Centralised
// so the test harnesses share one spelling rather than each test file
// inventing its own `"f"` / `"x"` / `"entry"` literals.
pub const LL_TEST_FN: &str = "f";
pub const LL_TEST_MODULE: &str = "t";
pub const LL_TEST_LOCAL: &str = "x";
