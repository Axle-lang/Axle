//! Interprocedural parameter non-negativity — seed a function's integer
//! parameters with the join of their proven call-site intervals, then re-run the
//! `range` interpretation on its body, so an internal `/` / `%` whose operands are
//! non-negative *only because the parameter is* lowers unsigned (`udiv` / `urem`).
//!
//! The fact lives at the call site, one frame up: intraprocedurally a parameter has
//! no producer, so it stays ⊤ and the division keeps its signed lowering and its
//! two guards. This pass carries the fact down: `SeedingPlan::param_seeds` joins,
//! over the call sites of a function whose every caller is enumerated, the proven
//! intervals of the integer arguments feeding each parameter, and applies a seed
//! only on proof.
//!
//! It **extends** [`HirProgram::nonneg_values`] — through that field's own write
//! door, [`HirProgram::extend_nonneg_values`] — with the `HirNodeId → Interval`
//! marks `range` alone cannot prove. Codegen's `ops::arith` reads the one table
//! either way, so a division reached here is read exactly like an
//! intraprocedural one.
//!
//! Repetition is monotone-safe: a parameter is provable only once its caller's is,
//! so one tour reaches one call **hop**; a later tour adds seeds but never
//! invalidates an earlier one. `tours::MAX_SEED_TOURS` bounds the work, never the
//! correctness — a cap exhausted without convergence stopped one hop short, every
//! applied seed still proven, the divisions not reached keeping their signed
//! lowering and guards.
//!
//! The same re-interpretation refreshes [`HirProgram::loop_guard_ranges`]
//! through [`HirProgram::extend_loop_guard_ranges`]: a `while` bounded by a
//! seeded parameter has its guard operands tightened there, which is what
//! `short_trip` reads.
//!
//! A tour also re-interprets the bodies that **call** a function whose return
//! summary moved: a summary is consumed at the call site, and the caller — `main`,
//! home of a driver loop threading `s = mix(s)` — need not have a seed of its own.
//!
//! # What a tour recomputes
//!
//! Only what the tours themselves grow. The shape of the program — which function
//! each call site enters, which arguments it passes, which functions a body names —
//! is read once into a `plan::SeedingPlan`; a tour evaluates it against the
//! intervals proven so far. A body is interpreted again only when its seeds or a
//! summary it reads moved since its last visit, `range`'s own included, and a return
//! summary (`return_summary::ReturnSummaries`) is derived again on the same terms.
//!
//! Entry: a whole [`HirProgram`] after [`crate::hir_analyses::range`] filled
//! `nonneg_values` and [`crate::hir_analyses::address_taken`] filled
//! [`HirProgram::address_taken`]. Exit: additional entries unioned into
//! `nonneg_values` for the internal division operands of every stamped function.
//!
//! Conservative edges: a non-binary / stdlib-blob compilation is a no-op, and only
//! a function or method whose every caller is enumerated is seeded — one whose
//! address is taken, that an override or a trait slot may stand for, or whose
//! callers cannot be listed keeps every parameter at ⊤.

mod call_sites;
mod plan;
mod tours;

#[cfg(test)]
mod tests;

pub(crate) use tours::run;
