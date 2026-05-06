//! Call-shape dispatch : function / method / constructor / builtin
//! / lambda / import call lowerings, plus the spawn / await
//! concurrency expression heads.

pub mod calls;
pub mod concurrency;

#[cfg(test)]
mod calls_tests;
