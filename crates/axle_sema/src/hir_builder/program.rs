//! `SemaProgram` — the long-lived state container for the AST → HIR
//! pipeline.
//!
//! Audit Wave 2.1 introduces this struct as the future home of the
//! "phase-spanning" parts of [`super::LowerCtx`]: the in-construction
//! [`HirProgram`], the accumulated diagnostics, the
//! [`super::tables::IdTable`] / [`super::tables::SignatureTable`] sub-tables, and the
//! [`StdlibMetadata`] blob. Per-function lowering state (scope,
//! locals, id counters, `current_class`, …) does **not** live here
//! — that is what `LowerCtx<'p>` (W2.3) will own.
//!
//! For now `SemaProgram` is a stage-keeping façade: it constructs a
//! `LowerCtx` internally and exposes the same `build_hir_with_opts`
//! pipeline through typed phase methods (`run_pre_passes`,
//! `run_lower_pass`, `run_hir_checks`). Once `LowerCtx<'p>` lands
//! (W2.3) and the call-site migration (W2.4/W2.5) is done,
//! `LowerCtx` retires and `SemaProgram` will own its fields directly.

use super::ctx::LowerCtx;
use super::tables::{IdTable, NamingCache, SignatureTable};
use crate::SemanticError;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;

/// Long-lived program-state container for the sema pipeline.
///
/// Conceptually carries: `program`, `errors`, `ids`, `sigs`,
/// `stdlib_meta`, `is_stdlib_module`. Today it wraps the legacy
/// [`LowerCtx`] internally so we can introduce the type without
/// migrating ~200 call sites in a single commit.
pub struct SemaProgram {
    ctx: LowerCtx,
}

impl SemaProgram {
    /// Empty program with no stdlib metadata.
    pub fn new() -> Self {
        Self {
            ctx: LowerCtx::new(),
        }
    }

    /// Program seeded with the caller-supplied stdlib metadata
    /// (production path: deserialised `stdlib_meta.bin`).
    pub fn with_stdlib(meta: StdlibMetadata) -> Self {
        Self {
            ctx: LowerCtx::with_stdlib_metadata(meta),
        }
    }

    /// Program for compiling a stdlib `.axle` source itself —
    /// suppresses `E0014` for exception types like `IOException`
    /// that are referenced in `throws` clauses but not declared as
    /// classes in the same file.
    pub fn for_stdlib_module() -> Self {
        let mut sp = Self::new();
        sp.ctx.is_stdlib_module = true;
        sp
    }

    /// Toggle the flow-sensitive ownership tracker. Off by default
    /// (audit Wave 1.2).
    pub fn set_check_flow_ownership(&mut self, enabled: bool) {
        self.ctx.check_flow_ownership = enabled;
    }

    // ── Pipeline phases ─────────────────────────────────────────

    /// Phase 1+2: walk the AST to populate
    /// [`IdTable`] / [`SignatureTable`] (placeholder pushes for
    /// every top-level decl) and synthesise stdlib imports. Mutates
    /// `ids` and `sigs`; downstream phases treat them as frozen.
    ///
    /// Audit W2.6: `IdTable` is `freeze()`-d at the end so any
    /// later attempt to insert a new name → id binding via the
    /// typed helpers (`insert_function` / `insert_type` / …)
    /// trips a `debug_assert!`.
    pub fn run_pre_passes(&mut self, ast: &axle_ast::Program) {
        super::synthesize_imports(&mut self.ctx, ast);
        super::passes::preregister_ids(&mut self.ctx, ast);
        super::passes::preregister_signatures(&mut self.ctx, ast);
        self.ctx.naming.ids.freeze();
    }

    /// Phase 3: walk the AST again and lower each declaration to
    /// HIR. Reads frozen `ids` / `sigs` and mutates `program`.
    pub fn run_lower_pass(&mut self, ast: &axle_ast::Program) {
        super::passes::lower_declarations(&mut self.ctx, ast);
    }

    // ── Accessors (read-only) ───────────────────────────────────

    pub fn program(&self) -> &HirProgram {
        &self.ctx.program
    }

    pub fn errors(&self) -> &[SemanticError] {
        &self.ctx.errors
    }

    pub fn ids(&self) -> &IdTable {
        &self.ctx.naming.ids
    }

    pub fn sigs(&self) -> &SignatureTable {
        &self.ctx.naming.sigs
    }

    pub fn naming(&self) -> &NamingCache {
        &self.ctx.naming
    }

    pub fn stdlib_meta(&self) -> &StdlibMetadata {
        &self.ctx.stdlib_meta
    }

    pub fn is_stdlib_module(&self) -> bool {
        self.ctx.is_stdlib_module
    }

    // ── Bridge to existing pipeline ─────────────────────────────

    /// Consume the program-state and surface the inner [`LowerCtx`]
    /// to feed legacy phases (HIR checks, escape analysis, etc.)
    /// that have not yet been migrated to `SemaProgram` accessors.
    pub fn into_ctx(self) -> LowerCtx {
        self.ctx
    }

    /// Inspect the inner [`LowerCtx`] without consuming. Used to
    /// drive existing pipeline functions that take `&mut LowerCtx`.
    pub fn ctx_mut(&mut self) -> &mut LowerCtx {
        &mut self.ctx
    }
}

impl Default for SemaProgram {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Program;
    use axle_diagnostics::Span;

    /// W2.1 sanity: a fresh `SemaProgram` exposes empty sub-tables
    /// and an empty `HirProgram`, matching `LowerCtx::new()`.
    #[test]
    fn fresh_program_state_is_empty() {
        let sp = SemaProgram::new();
        assert_eq!(sp.program().functions.len(), 0);
        assert_eq!(sp.program().types.len(), 0);
        assert!(sp.errors().is_empty());
        assert!(sp.ids().types_by_name.is_empty());
        assert!(sp.ids().functions_by_name.is_empty());
        assert!(sp.sigs().field_layouts.is_empty());
        assert!(!sp.is_stdlib_module());
    }

    /// W2.1 invariant: pre-passes on an empty AST never touch the
    /// HIR program slot. Catches a regression where a future
    /// `synthesize_imports` would inject something unconditionally.
    #[test]
    fn pre_passes_on_empty_ast_keep_program_empty() {
        let mut sp = SemaProgram::new();
        let empty: Program = Program::new(Vec::new(), Span::dummy());
        sp.run_pre_passes(&empty);
        assert_eq!(
            sp.program().functions.len(),
            0,
            "pre-passes on an empty AST must not push functions; got {}",
            sp.program().functions.len()
        );
        assert!(sp.errors().is_empty());
    }

    /// W2.1 — `for_stdlib_module` sets the suppression flag so
    /// stdlib `.axle` files don't fail E0014 on implicit
    /// exception types.
    #[test]
    fn for_stdlib_module_sets_is_stdlib_module() {
        let sp = SemaProgram::for_stdlib_module();
        assert!(sp.is_stdlib_module());
    }

    /// W2.6: after `run_pre_passes`, the `IdTable` reports as
    /// frozen. The legacy `build_hir` path that bypasses
    /// `SemaProgram` keeps its old behaviour (no freeze) so
    /// stdlib synthesis remains untouched.
    #[test]
    fn pre_passes_freeze_id_table() {
        let mut sp = SemaProgram::new();
        let empty: Program = Program::new(Vec::new(), Span::dummy());
        assert!(!sp.ids().is_frozen());
        sp.run_pre_passes(&empty);
        assert!(
            sp.ids().is_frozen(),
            "IdTable must be frozen at the end of run_pre_passes"
        );
    }

    /// W2.6: post-freeze insertion through the typed helper trips
    /// the `debug_assert!`. Use the standalone `IdTable` API since
    /// `SemaProgram` doesn't expose mut access to the table.
    ///
    /// Only meaningful in dev / test builds — release strips the
    /// assertion. Gated on `debug_assertions` so release CI runs
    /// don't silently skip.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "IdTable mutated after freeze")]
    fn typed_insert_after_freeze_panics() {
        use super::super::tables::IdTable;
        use axle_hir::FunctionId;
        let mut t = IdTable::default();
        t.freeze();
        t.insert_function("late".into(), FunctionId::new(0));
    }
}
