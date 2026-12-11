//! The regression the gate must catch: the analysis exists but no row runs
//! it, so the flag keeps its unset default and the seed store is never
//! emitted.

pub(super) fn analyses_schedule() {
    let _ = "range";
}
