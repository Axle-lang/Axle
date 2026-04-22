//! Memory safety analyser for Axle.
//!
//! The pipeline is HIR-based: `SafetyAnalyzer::analyze` consumes an
//! [`axle_hir::HirProgram`] and walks each function body looking for
//! pattern-based violations (use-after-free, double-free, null
//! dereference, bounds, data races).
//!
//! ## Status
//!
//! The seven analyses the 05-SAFETY spec calls out (auto-defer,
//! escape, UAF, double-free, null safety, bounds, data race) were
//! retired as a block in audit v5 follow-up when the HIR migration
//! landed. The old AST-based implementations were stubs — the
//! five "check" functions all returned `Vec::new()`, and the two
//! real walks (`auto_defer`, `escape`) produced best-effort results
//! that no downstream pass consumed. Rather than port ~1400 lines
//! of dead AST walker to HIR, the crate now exposes a small
//! HIR-ready scaffolding that future real analyses can build on.
//!
//! The public API (`SafetyAnalyzer`, `SafetyError`, `SafetyResult`)
//! stays stable so `axle_cli` keeps compiling unchanged — the
//! analyser returns `Ok(())` for every well-formed program until the
//! real HIR-based checks land (see
//! `.claude/roadmap/remaining.md` Priority 1).

pub mod error;

pub use error::{SafetyError, SafetyResult};

use axle_hir::HirProgram;

/// Memory safety analyser.
///
/// Holds only the accumulated `errors` buffer today; future real
/// analyses will populate shared state (pointer-state tables,
/// escape results, …) here.
pub struct SafetyAnalyzer {
    errors: Vec<SafetyError>,
}

impl SafetyAnalyzer {
    /// Create a new safety analyser.
    pub fn new() -> Self {
        Self { errors: Vec::new() }
    }

    /// Analyse a HIR program for safety violations.
    ///
    /// Returns `Ok(())` if no violation was found, or a non-empty
    /// `Err(Vec<SafetyError>)` otherwise.
    ///
    /// **Current behaviour**: returns `Ok(())` for every program.
    /// Real analyses will land alongside the HIR walker rewrite
    /// (roadmap Priority 1). Signature is future-proof: callers
    /// already pass the HIR so there's no breaking change when real
    /// checks fire.
    pub fn analyze(&mut self, program: &HirProgram) -> SafetyResult<()> {
        let _ = program;
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors.drain(..).collect())
        }
    }
}

impl Default for SafetyAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirProgram;

    #[test]
    fn empty_program_analyses_clean() {
        let program = HirProgram::new();
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn default_matches_new() {
        let mut a = SafetyAnalyzer::default();
        let mut b = SafetyAnalyzer::new();
        let program = HirProgram::new();
        assert!(a.analyze(&program).is_ok());
        assert!(b.analyze(&program).is_ok());
    }
}
