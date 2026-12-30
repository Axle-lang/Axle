//! Function-level labels: constructors, the entry block, profiler probes, function values and closures.

use std::fmt::Display;

// ── Constructor / destructor ─────────────────────────────────────────────────
pub const LL_CTOR_CALL: &str = "ctor";

// ── Function / entry ─────────────────────────────────────────────────────────
pub const LL_ENTRY_BB: &str = "entry";

/// The profiler's entry-block slot holding the shadow-stack depth a function
/// must unwind to, and the two calls that write and read it.
pub const LL_PROF_DEPTH_SLOT: &str = "prof.depth";
pub const LL_PROF_ENTER: &str = "prof.enter";
pub const LL_PROF_EXIT: &str = "prof.exit";
pub const LL_PROF_CATCH: &str = "prof.catch";
pub const LL_CALL: &str = "call";

// ── Function values (fat pointer `{ ptr code, ptr env }`) ────────────────────
// A first-class function value lowers to a two-pointer struct; the
// `FnValue` site builds it and the indirect-call site tears it apart.
/// The `code` half extracted from a fat function value before an
/// indirect call (`extractvalue %fnval, 0`).
pub const LL_FNVAL_CODE: &str = "fnval.code";
/// The `env` half extracted from a fat function value — passed as the
/// leading argument of the env-leading indirect call
/// (`extractvalue %fnval, 1`).
pub const LL_FNVAL_ENV: &str = "fnval.env";
/// A capturing closure's assembled fat value (`{ code, env }`).
pub const LL_CLOSURE_VALUE: &str = "closure";
/// The freshly-allocated closure environment pointer (stack alloca or
/// heap malloc) before the captures are stored into it.
pub const LL_CLOSURE_ENV: &str = "closure.env";
/// GEP to the `i`-th field of a closure environment struct.
pub fn ll_closure_env_gep(i: impl Display) -> String {
    format!("closure.env.gep.{i}")
}
/// Load of the `i`-th capture out of the current function's environment.
pub fn ll_closure_env_load(i: impl Display) -> String {
    format!("closure.env.load.{i}")
}
