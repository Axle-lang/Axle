//! Call-shape dispatch : function / method / constructor / builtin
//! / lambda / import call lowerings, plus the spawn / await
//! concurrency expression heads. Grouped under `dispatch/` per
//! the S-05 audit (the audit's own label was `calls/`, but
//! `dispatch/` reads better next to the existing `dispatch_expr`
//! / `dispatch_stmt` codegen module names).

pub mod calls;
pub mod concurrency;

#[cfg(test)]
mod calls_tests;
