//! Memory safety analyzer for Axle language.
//!
//! Detects unsafe patterns like use-after-free, null dereferences, data races, and bounds violations.
//! All analysis is compile-time (no runtime overhead).
//!
//! Pipeline:
//! 1. Build Control Flow Graph (CFG) from typed AST
//! 2. Run auto-defer analysis (insert defer free() for non-escaping allocations)
//! 3. Run escape analysis (determine pointer scope)
//! 4. Run use-after-free detection (pointer state tracking)
//! 5. Run double-free detection (prevent redundant frees)
//! 6. Run null safety analysis (flow-sensitive narrowing)
//! 7. Run bounds checking (static array index validation)
//! 8. Run data race detection (shared variable access)

pub mod analysis;
pub mod cfg;
pub mod error;

pub use cfg::{BasicBlock, BlockId, CfgBuilder, CFG};
pub use error::{SafetyError, SafetyResult};

use axle_ast::{FunctionDecl, Program};

/// Memory safety analyzer.
pub struct SafetyAnalyzer {
    errors: Vec<SafetyError>,
}

impl SafetyAnalyzer {
    /// Create a new safety analyzer.
    pub fn new() -> Self {
        Self { errors: Vec::new() }
    }

    /// Analyze a program for safety violations.
    ///
    /// Audit v5 Phase M: takes `&Program` directly — the legacy
    /// `TypedProgram` wrapper only ever re-exposed `typed.program`,
    /// and every CFG pass below consumes AST nodes (not HIR).
    /// Returns `Ok(())` if all safety checks pass, or
    /// `Err(Vec<SafetyError>)` if violations are found.
    pub fn analyze(&mut self, program: &Program) -> SafetyResult<()> {
        for decl in &program.declarations {
            if let axle_ast::DeclarationKind::Function(func) = &decl.kind {
                self.analyze_function(func);
            }
        }

        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors.drain(..).collect())
        }
    }

    fn analyze_function(&mut self, func: &FunctionDecl) {
        let cfg = CfgBuilder::build_from_function(func);
        self.run_analyses(&cfg, func);
    }

    fn run_analyses(&mut self, cfg: &CFG, func: &FunctionDecl) {
        // Auto-defer analysis (insert defer free() for non-escaping allocations)
        let _defers = analysis::auto_defer::analyze(cfg, func);
        // (Defers will be inserted into AST in code generation phase)

        // Escape analysis (determine if pointers escape scope)
        let escape_results = analysis::escape::analyze(cfg, func);

        // Use-after-free detection
        let uaf_errors = analysis::use_after_free::check(cfg, func, &escape_results);
        self.errors.extend(uaf_errors);

        // Double-free detection
        let df_errors = analysis::double_free::check(cfg, func);
        self.errors.extend(df_errors);

        // Null safety flow analysis
        let null_errors = analysis::null_safety::check(cfg, func);
        self.errors.extend(null_errors);

        // Bounds checking
        let bounds_errors = analysis::bounds_checking::check(cfg, func);
        self.errors.extend(bounds_errors);

        // Data race detection
        let race_errors = analysis::data_race::check(cfg, func);
        self.errors.extend(race_errors);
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

    #[test]
    fn test_analyzer_creation() {
        let _analyzer = SafetyAnalyzer::new();
    }

    #[test]
    fn test_analyzer_is_default() {
        let _analyzer = SafetyAnalyzer::default();
    }
}
