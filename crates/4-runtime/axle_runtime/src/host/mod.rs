//! Properties of the machine *running* the program, answered at run time.
//!
//! # Pipeline role
//!
//! Codegen emits calls into this folder for the facts that belong to the host
//! rather than to the build. A compile-time constant would be the development
//! box written into the language, and that is wrong for anything the hardware
//! varies by an order of magnitude across parts sharing one instruction set —
//! cache sizes being the case this folder exists for.
//!
//! # Entry / exit invariants
//!
//! Entry: nothing. Every query here is callable at any point, from any thread,
//! before or after `main`'s prologue — there is no init to sequence, which is
//! what distinguishes these from [`crate::simd_dispatch`]'s tables.
//!
//! Exit: every query is **total**. It answers with a value or with its own
//! documented "unknown" sentinel, and never fails the program. Each answer is
//! computed once per process and cached, so a query inside a hot loop costs a
//! load past the first call.

pub mod llc;

mod cache_query;
pub(crate) mod cpu_count;
#[cfg(any(target_arch = "x86_64", target_os = "linux", windows))]
mod largest_cache;
