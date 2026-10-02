//! Call-shape dispatch : function / method / constructor / builtin
//! / lambda / import call lowerings, plus the spawn / await
//! concurrency expression heads.

pub mod calls;
pub mod concurrency;

// `calls_tests.rs` is included by `calls/mod.rs` via
// `#[cfg(test)] #[path = "calls_tests.rs"] mod tests;` — declaring
// it again here would load the file twice (clippy::duplicate_mod).
